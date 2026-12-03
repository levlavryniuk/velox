//! A plugin running as a subprocess, spoken to over JSON-RPC on its stdio: the second adapter of
//! the wire [`Plugin`] trait (ADR 0001).
//!
//! The process starts with the session and stays alive for all of it. If it exits, or stops
//! speaking the protocol, it is disabled for the rest of the session: its calls in flight and
//! every later call fail, saying why. There is no restart; a reload starts a fresh process.

mod connection;

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdout, Command};
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::JoinHandle;
use velox_plugin::stdio::{FrameReader, write_frames};
use velox_plugin::{
    BoxFuture, CommandCx, CoreHandle, EventSink, HookCx, LoginCx, Plugin, ProviderCx, ToolCx,
};
use velox_protocol::{
    AmendParams, AuthMethod, CallToolParams, CompleteParams, Completion, ContextParams, Credential,
    DisplayLines, DisplayParams, DisplayRequest, InitializeParams, Input, InputAction, LoginParams,
    Manifest, Message, Model, ModelsParams, PROTOCOL_VERSION, PluginError, PluginEvent,
    PromptSection, ProviderError, RefreshParams, Request, RunCommandParams, StreamParams, ToolCall,
    ToolCallAction, ToolResult, ToolResultParams, is_compatible, method,
};

use self::connection::{CallError, Connection, Listener};

/// How many of the plugin's last lines on stderr a crash report carries.
const STDERR_TAIL_LINES: usize = 5;
/// How long a plugin that has exited gets to finish its stderr; a background process it left
/// behind may hold the pipe open much longer.
const STDERR_GRACE: Duration = Duration::from_millis(200);

/// What to run to start a plugin: a program and the arguments it is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    program: PathBuf,
    args: Vec<String>,
}

impl Launch {
    /// A launch of `program` with no arguments.
    #[must_use]
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }

    /// The same launch, with `args` given to the program.
    #[must_use]
    pub fn with_args(mut self, args: impl IntoIterator<Item = String>) -> Self {
        self.args.extend(args);
        self
    }

    /// The program that is run.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// What the plugin is called until it says otherwise: the file name of its program.
    pub(crate) fn name(&self) -> String {
        self.program
            .file_name()
            .map_or_else(|| "plugin".into(), |name| name.to_string_lossy())
            .into_owned()
    }
}

/// A plugin run as a child process, in a process group of its own. Dropping it kills the process.
pub struct SubprocessPlugin {
    connection: Arc<Connection>,
    supervisor: JoinHandle<()>,
}

impl Drop for SubprocessPlugin {
    fn drop(&mut self) {
        // The supervisor owns the child, which is killed when it is dropped.
        self.supervisor.abort();
    }
}

impl SubprocessPlugin {
    /// Starts `launch` as the plugin called `name`. Call [`initialize`](Plugin::initialize)
    /// next, as for any plugin. Must be called inside a tokio runtime.
    ///
    /// # Errors
    ///
    /// Returns the error from starting the process.
    pub fn spawn(name: &str, launch: &Launch) -> io::Result<Self> {
        let mut child = Command::new(&launch.program)
            .args(&launch.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // A group of its own, out of reach of the terminal's Ctrl+C: that is for the Core to
            // answer by aborting the run, which gives the plugin the chance to stop what it
            // started. Killed by the terminal, it would leave its own children running.
            .process_group(0)
            .kill_on_drop(true)
            .spawn()?;
        let stdin = take_pipe(child.stdin.take())?;
        let stdout = take_pipe(child.stdout.take())?;
        let stderr = take_pipe(child.stderr.take())?;

        let (outgoing, queue) = unbounded_channel();
        tokio::spawn(write_frames(stdin, queue));
        let connection = Arc::new(Connection::new(name, outgoing));
        let supervisor = tokio::spawn(supervise(Arc::clone(&connection), child, stdout, stderr));
        Ok(Self {
            connection,
            supervisor,
        })
    }

    fn refuse_protocol(&self, manifest: &Manifest) -> PluginError {
        PluginError::new(format!(
            "plugin `{}` speaks protocol {}, but this velox speaks {PROTOCOL_VERSION}; the major \
             versions must match, so update the plugin (`vx plugin update`) or velox",
            self.connection.name(),
            manifest.protocol
        ))
    }
}

impl SubprocessPlugin {
    /// Asks the plugin to run the hook `name` on `params`; `cx` tells it to stop when the Core
    /// stops waiting.
    async fn call_hook<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        params: impl serde::Serialize,
        cx: &HookCx,
    ) -> Result<T, PluginError> {
        self.connection
            .call(name, &params, Listener::Silent, Some(cx.cancel()))
            .await
            .map_err(CallError::into_plugin_error)
    }
}

fn take_pipe<T>(pipe: Option<T>) -> io::Result<T> {
    pipe.ok_or_else(|| io::Error::other("the process has no stdio pipe"))
}

impl Plugin for SubprocessPlugin {
    fn connect(&self, core: CoreHandle) {
        self.connection.connect(core);
    }

    fn initialize(&self, params: InitializeParams) -> BoxFuture<'_, Result<Manifest, PluginError>> {
        Box::pin(async move {
            let manifest: Manifest = self
                .connection
                .call(method::INITIALIZE, &params, Listener::Silent, None)
                .await
                .map_err(CallError::into_plugin_error)?;
            if is_compatible(&manifest.protocol) {
                Ok(manifest)
            } else {
                Err(self.refuse_protocol(&manifest))
            }
        })
    }

    fn models<'a>(
        &'a self,
        provider: &'a str,
        cx: &'a ProviderCx,
    ) -> BoxFuture<'a, Result<Vec<Model>, ProviderError>> {
        Box::pin(async move {
            let params = ModelsParams {
                provider: provider.to_owned(),
                credential: cx.credential().cloned(),
            };
            self.connection
                .call(method::MODELS, &params, Listener::Silent, Some(cx.cancel()))
                .await
                .map_err(CallError::into_provider_error)
        })
    }

    fn login<'a>(
        &'a self,
        provider: &'a str,
        auth: &'a AuthMethod,
        cx: &'a LoginCx,
    ) -> BoxFuture<'a, Result<Credential, ProviderError>> {
        Box::pin(async move {
            let params = LoginParams {
                provider: provider.to_owned(),
                method: auth.clone(),
            };
            self.connection
                .call(method::LOGIN, &params, Listener::Silent, Some(cx.cancel()))
                .await
                .map_err(CallError::into_provider_error)
        })
    }

    fn refresh<'a>(
        &'a self,
        provider: &'a str,
        credential: Credential,
    ) -> BoxFuture<'a, Result<Credential, ProviderError>> {
        Box::pin(async move {
            let params = RefreshParams {
                provider: provider.to_owned(),
                credential,
            };
            self.connection
                .call(method::REFRESH, &params, Listener::Silent, None)
                .await
                .map_err(CallError::into_provider_error)
        })
    }

    fn stream<'a>(
        &'a self,
        provider: &'a str,
        request: Request,
        cx: &'a ProviderCx,
        sink: EventSink,
    ) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async move {
            let params = StreamParams {
                provider: provider.to_owned(),
                request,
                credential: cx.credential().cloned(),
            };
            self.connection
                .call(
                    method::STREAM,
                    &params,
                    Listener::Events(sink),
                    Some(cx.cancel()),
                )
                .await
                .map_err(CallError::into_provider_error)
        })
    }

    fn call_tool<'a>(
        &'a self,
        tool: &'a str,
        args: serde_json::Value,
        cx: &'a ToolCx,
    ) -> BoxFuture<'a, ToolResult> {
        Box::pin(async move {
            let params = CallToolParams {
                tool: tool.to_owned(),
                args,
                call_id: cx.call_id().to_owned(),
            };
            self.connection
                .call(
                    method::CALL_TOOL,
                    &params,
                    Listener::Progress(cx.clone()),
                    Some(cx.cancel()),
                )
                .await
                .unwrap_or_else(|error| ToolResult::error(error.to_string()))
        })
    }

    fn display(&self, requests: Vec<DisplayRequest>) -> BoxFuture<'_, Vec<DisplayLines>> {
        Box::pin(async move {
            let count = requests.len();
            let answers: Result<Vec<DisplayLines>, CallError> = self
                .connection
                .call(
                    method::DISPLAY,
                    &DisplayParams { requests },
                    Listener::Silent,
                    None,
                )
                .await;
            // Rendering is cosmetic: a plugin that cannot answer leaves the default rendering,
            // and a lying one is not trusted with the count.
            match answers {
                Ok(answers) if answers.len() == count => answers,
                Ok(_) | Err(_) => vec![None; count],
            }
        })
    }

    fn run_command<'a>(
        &'a self,
        command: &'a str,
        args: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        Box::pin(async move {
            let params = RunCommandParams {
                command: command.to_owned(),
                args: args.to_owned(),
            };
            self.connection
                .call::<serde_json::Value>(
                    method::RUN_COMMAND,
                    &params,
                    Listener::Silent,
                    Some(cx.cancel()),
                )
                .await
                .map(drop)
                .map_err(CallError::into_plugin_error)
        })
    }

    fn complete<'a>(
        &'a self,
        command: &'a str,
        prefix: &'a str,
        cx: &'a CommandCx,
    ) -> BoxFuture<'a, Vec<Completion>> {
        Box::pin(async move {
            let params = CompleteParams {
                command: command.to_owned(),
                prefix: prefix.to_owned(),
            };
            // Completion is a convenience: a plugin that cannot answer offers nothing.
            self.connection
                .call(
                    method::COMPLETE,
                    &params,
                    Listener::Silent,
                    Some(cx.cancel()),
                )
                .await
                .unwrap_or_default()
        })
    }

    fn system_prompt(&self) -> BoxFuture<'_, Result<Vec<PromptSection>, PluginError>> {
        Box::pin(async move {
            self.connection
                .call(method::SYSTEM_PROMPT, &(), Listener::Silent, None)
                .await
                .map_err(CallError::into_plugin_error)
        })
    }

    fn input<'a>(
        &'a self,
        input: Input,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<InputAction, PluginError>> {
        Box::pin(self.call_hook(method::INPUT, input, cx))
    }

    fn context<'a>(
        &'a self,
        messages: Vec<Message>,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<Vec<Message>, PluginError>> {
        Box::pin(self.call_hook(method::CONTEXT, ContextParams { messages }, cx))
    }

    fn tool_call<'a>(
        &'a self,
        call: ToolCall,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolCallAction, PluginError>> {
        Box::pin(self.call_hook(method::TOOL_CALL, call, cx))
    }

    fn tool_result<'a>(
        &'a self,
        call: ToolCall,
        result: ToolResult,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<ToolResult, PluginError>> {
        Box::pin(self.call_hook(method::TOOL_RESULT, ToolResultParams { call, result }, cx))
    }

    fn amend<'a>(
        &'a self,
        params: AmendParams,
        cx: &'a HookCx,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        Box::pin(self.call_hook(method::AMEND, params, cx))
    }

    fn event(&self, event: PluginEvent) -> BoxFuture<'_, ()> {
        self.connection.notify(method::EVENT, &event);
        Box::pin(std::future::ready(()))
    }
}

/// Owns the child: reads what it says until it stops, then disables the plugin and says how it
/// ended.
async fn supervise(
    connection: Arc<Connection>,
    mut child: Child,
    stdout: ChildStdout,
    stderr: ChildStderr,
) {
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    let mut stderr_reader = tokio::spawn(collect_tail(stderr, Arc::clone(&tail)));
    let violation = connection.read_until_closed(FrameReader::new(stdout)).await;
    // A plugin that closed stdout can no longer answer, whether or not it is still running.
    child.start_kill().ok();
    let status = child.wait().await;
    if tokio::time::timeout(STDERR_GRACE, &mut stderr_reader)
        .await
        .is_err()
    {
        stderr_reader.abort();
    }

    let ending = match (violation, status) {
        (Some(violation), _) => format!("it sent something that is not a message: {violation}"),
        (None, Ok(status)) => format!("it exited ({status})"),
        (None, Err(error)) => format!("it could not be waited for: {error}"),
    };
    let lines = tail.lock().unwrap_or_else(PoisonError::into_inner);
    let reason = if lines.is_empty() {
        ending
    } else {
        let kept: Vec<&str> = lines.iter().map(String::as_str).collect();
        format!("{ending}; its last stderr: {}", kept.join(" | "))
    };
    connection.close(&reason);
}

async fn collect_tail(stderr: ChildStderr, tail: Arc<Mutex<VecDeque<String>>>) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
        if tail.len() == STDERR_TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(line);
    }
}
