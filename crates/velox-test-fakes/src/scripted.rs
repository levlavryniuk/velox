//! The fake provider plugin for the subprocess transport: scripted, because a process cannot be
//! driven from the test. It also offers tools that report progress, wait for cancellation, and
//! crash, for the protocol suite.

use std::collections::VecDeque;
use std::future::Future;
use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};

use schemars::JsonSchema;
use serde::Deserialize;
use velox_sdk::{
    AuthMethod, Credential, EventSink, Model, PluginBuilder, PluginError, Provider, ProviderCx,
    ProviderError, ProviderErrorKind, ProviderEvent, Request, StopReason,
};

use crate::commands::{Echo as EchoCommand, Fail, Hang};
use crate::provider::{ID, RENEWED_API_KEY, api_key_method, fake_model};
use crate::tools::{CallId, Chatty, Crash, Echo, Panic, ToolLog, Wait};

/// The plugin's `[plugin.config]`: what each successive request to the provider does.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Script {
    #[serde(default)]
    turns: Vec<Turn>,
    /// Whether the provider needs an API key.
    #[serde(default)]
    needs_key: bool,
}

/// What the provider does with one request.
#[derive(Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Turn {
    /// Streams these events and finishes.
    Events(Vec<ProviderEvent>),
    /// Fails with this error.
    Error(ProviderError),
    /// Streams nothing until the request is cancelled.
    Hang,
    /// Streams the API key of the credential it was sent, or `none`, and finishes.
    EchoKey,
    /// Streams the names of the tools it was offered, sorted and joined with `,`, and finishes.
    EchoTools,
}

struct Scripted {
    turns: Mutex<VecDeque<Turn>>,
    needs_key: bool,
}

impl Scripted {
    fn next_turn(&self) -> Option<Turn> {
        self.turns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }
}

impl Provider for Scripted {
    fn id(&self) -> &str {
        ID
    }

    fn auth(&self) -> Vec<AuthMethod> {
        if self.needs_key {
            vec![api_key_method()]
        } else {
            Vec::new()
        }
    }

    fn refresh(
        &self,
        _credential: Credential,
    ) -> impl Future<Output = Result<Credential, ProviderError>> + Send {
        std::future::ready(Ok(Credential::api_key(RENEWED_API_KEY)))
    }

    fn models(
        &self,
        cx: &ProviderCx,
    ) -> impl Future<Output = Result<Vec<Model>, ProviderError>> + Send {
        // The catalog says which credential it was listed with, so a test can see it arrive.
        let mut model = fake_model();
        let key = cx.credential().and_then(Credential::as_api_key);
        key.unwrap_or("none").clone_into(&mut model.name);
        std::future::ready(Ok(vec![model]))
    }

    async fn stream(
        &self,
        request: Request,
        cx: &ProviderCx,
        sink: EventSink,
    ) -> Result<(), ProviderError> {
        match self.next_turn() {
            Some(Turn::Events(events)) => {
                for event in events {
                    sink.push(event);
                }
                Ok(())
            }
            Some(Turn::Error(error)) => Err(error),
            Some(Turn::EchoKey) => {
                let key = cx.credential().and_then(Credential::as_api_key);
                answer(&sink, key.unwrap_or("none").to_owned());
                Ok(())
            }
            Some(Turn::EchoTools) => {
                let mut names: Vec<_> = request.tools.into_iter().map(|tool| tool.name).collect();
                names.sort();
                answer(&sink, names.join(","));
                Ok(())
            }
            Some(Turn::Hang) => {
                cx.cancel().cancelled().await;
                Err(ProviderError::new(
                    ProviderErrorKind::Cancelled,
                    "cancelled",
                ))
            }
            None => Err(ProviderError::new(
                ProviderErrorKind::Other,
                "the script has no more turns",
            )),
        }
    }
}

/// Streams `text` as the whole answer.
fn answer(sink: &EventSink, text: String) {
    sink.push(ProviderEvent::TextDelta { text });
    sink.push(ProviderEvent::Done {
        stop_reason: StopReason::Stop,
    });
}

/// The body of the fake plugin binary: plugin `fake` with provider `fake` playing the `turns` of
/// its config, the tools `echo`, `chatty`, `wait`, `crash` and `panic`, the commands of
/// [`commands_plugin`](crate::commands_plugin) and a prompt section.
#[must_use = "return the exit code from `main`"]
pub fn run_fake_plugin() -> ExitCode {
    velox_sdk::run(
        PluginBuilder::<Script>::with_config(ID)
            .providers(|script| {
                Ok::<_, PluginError>(vec![Scripted {
                    turns: Mutex::new(script.turns.iter().cloned().collect()),
                    needs_key: script.needs_key,
                }])
            })
            .tool(Echo)
            .tool(CallId)
            .tool(Chatty)
            .tool(Wait)
            .tool(Crash)
            .tool(Panic)
            .command(EchoCommand {
                owner: ID.to_owned(),
                log: ToolLog::default(),
            })
            .command(Fail)
            .command(Hang {
                owner: ID.to_owned(),
                log: ToolLog::default(),
            })
            .prompt_section(ID, "The fake plugin speaks over a pipe."),
    )
}
