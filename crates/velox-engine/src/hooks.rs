//! Hooks: the points where plugins intercept a run, called as chains in config order.
//!
//! Each plugin sees what the one before it returned. A hook that fails or takes longer than its
//! timeout is skipped and the user is told; for `tool_call` it blocks the call instead, so a guard
//! that cannot answer never waves a call through. Time a plugin spends is its own: the Core waits
//! for one plugin at a time. Time the user spends in the plugin's dialogs is not the plugin's, so
//! it does not count towards the timeout.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use velox_plugin::{BoxFuture, HookCx, Plugin};
use velox_protocol::{
    AmendParams, Hook, Input, InputAction, InputSource, Message, PluginError, PromptSection,
    TextWithImages, ToolCall, ToolCallAction, ToolResult,
};

use crate::event::Emitter;
use crate::session::Discarded;
use crate::ui::OpenDialogs;

/// A plugin subscribed to a hook, and how long its calls get.
struct Subscriber {
    owner: String,
    plugin: Arc<dyn Plugin>,
    timeout: Duration,
    /// The dialogs the plugin has open, during which its calls are not timed.
    dialogs: OpenDialogs,
}

/// Why a hook did not answer.
enum Failure {
    Failed(PluginError),
    TimedOut(Duration),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(error) => error.fmt(f),
            Self::TimedOut(limit) => {
                write!(f, "no answer within {}", humantime::format_duration(*limit))
            }
        }
    }
}

impl Subscriber {
    /// Calls the hook `call` makes on this plugin. Once the timeout passes, not counting the time
    /// the plugin waits on the user, the call is dropped, which for a subprocess tells the plugin
    /// to stop, and the hook's context is cancelled.
    async fn call<T>(
        &self,
        call: impl for<'a> FnOnce(&'a dyn Plugin, &'a HookCx) -> BoxFuture<'a, Result<T, PluginError>>,
    ) -> Result<T, Failure> {
        let cx = HookCx::default();
        let Some(outcome) = self
            .dialogs
            .within(self.timeout, call(&*self.plugin, &cx))
            .await
        else {
            cx.cancel().cancel();
            return Err(Failure::TimedOut(self.timeout));
        };
        outcome.map_err(Failure::Failed)
    }

    /// Tells the user that `hook` failed, and what that means for the run.
    fn warn(&self, hook: &str, consequence: &str, failure: &Failure, emit: &Emitter) {
        emit.warn(format!(
            "plugin `{}`: {hook} hook failed, {consequence}: {failure}",
            self.owner
        ));
    }
}

/// The plugins subscribed to each hook, in config order.
#[derive(Default)]
pub(crate) struct Hooks {
    system_prompt: Vec<Subscriber>,
    input: Vec<Subscriber>,
    context: Vec<Subscriber>,
    tool_call: Vec<Subscriber>,
    tool_result: Vec<Subscriber>,
    amend: Vec<Subscriber>,
}

impl Hooks {
    /// Subscribes `plugin`, called `owner` in the config, to `hooks`. Its calls get `timeout`,
    /// which does not run while `dialogs` has one open.
    pub(crate) fn subscribe(
        &mut self,
        owner: &str,
        plugin: &Arc<dyn Plugin>,
        hooks: &[Hook],
        timeout: Duration,
        dialogs: &OpenDialogs,
    ) {
        for hook in hooks {
            let chain = match hook {
                Hook::SystemPrompt => &mut self.system_prompt,
                Hook::Input => &mut self.input,
                Hook::Context => &mut self.context,
                Hook::ToolCall => &mut self.tool_call,
                Hook::ToolResult => &mut self.tool_result,
                Hook::Amend => &mut self.amend,
            };
            chain.push(Subscriber {
                owner: owner.to_owned(),
                plugin: Arc::clone(plugin),
                timeout,
                dialogs: dialogs.clone(),
            });
        }
    }

    /// The sections every subscribed plugin adds to the system prompt, in config order.
    pub(crate) async fn system_prompt(&self, emit: &Emitter) -> Vec<PromptSection> {
        let mut sections = Vec::new();
        for subscriber in &self.system_prompt {
            match subscriber.call(|plugin, _| plugin.system_prompt()).await {
                Ok(more) => sections.extend(more),
                Err(failure) => subscriber.warn(
                    "system_prompt",
                    "its sections are left out of this run",
                    &failure,
                    emit,
                ),
            }
        }
        sections
    }

    /// What `message` becomes, or `None` when a plugin consumed it. The plugins see its text
    /// only; its images stay with it, and go with the tokens the text keeps.
    pub(crate) async fn input(
        &self,
        mut message: TextWithImages,
        source: InputSource,
        emit: &Emitter,
    ) -> Option<TextWithImages> {
        for subscriber in &self.input {
            let input = Input {
                text: message.text.clone(),
                source,
            };
            match subscriber.call(|plugin, cx| plugin.input(input, cx)).await {
                Ok(InputAction::Continue { text }) => message.text = text,
                Ok(InputAction::Consume) => return None,
                Err(failure) => {
                    subscriber.warn("input", "it is skipped for this input", &failure, emit);
                }
            }
        }
        Some(message)
    }

    /// The messages to send with one request.
    pub(crate) async fn context(&self, mut messages: Vec<Message>, emit: &Emitter) -> Vec<Message> {
        for subscriber in &self.context {
            let sent = messages.clone();
            match subscriber.call(|plugin, cx| plugin.context(sent, cx)).await {
                Ok(rewritten) => messages = rewritten,
                Err(failure) => {
                    subscriber.warn("context", "it is skipped for this request", &failure, emit);
                }
            }
        }
        messages
    }

    /// `call` as the plugins let it run, or the reason the model is given for a call that was
    /// blocked.
    pub(crate) async fn tool_call(
        &self,
        mut call: ToolCall,
        emit: &Emitter,
    ) -> Result<ToolCall, String> {
        for subscriber in &self.tool_call {
            let asked = call.clone();
            match subscriber
                .call(|plugin, cx| plugin.tool_call(asked, cx))
                .await
            {
                Ok(ToolCallAction::Continue { args }) => call.args = args,
                Ok(ToolCallAction::Block { reason }) => return Err(reason),
                Err(failure) => {
                    subscriber.warn("tool_call", "the call is blocked", &failure, emit);
                    return Err(format!(
                        "blocked: the `{}` plugin guards tool calls and could not answer ({failure})",
                        subscriber.owner
                    ));
                }
            }
        }
        Ok(call)
    }

    /// The result the model gets for `call`, given what the tool returned.
    pub(crate) async fn tool_result(
        &self,
        call: &ToolCall,
        mut result: ToolResult,
        emit: &Emitter,
    ) -> ToolResult {
        for subscriber in &self.tool_result {
            let (asked, returned) = (call.clone(), result.clone());
            let answer = subscriber
                .call(|plugin, cx| plugin.tool_result(asked, returned, cx))
                .await;
            match answer {
                Ok(replacement) => result = replacement,
                Err(failure) => {
                    subscriber.warn(
                        "tool_result",
                        "it is skipped for this result",
                        &failure,
                        emit,
                    );
                }
            }
        }
        result
    }

    /// Tells every subscribed plugin what an amend discarded, each only its own entries. A plugin
    /// that fails is skipped and the user is told; the amend goes ahead either way.
    pub(crate) async fn amend(&self, discarded: &Discarded, emit: &Emitter) {
        for subscriber in &self.amend {
            let params = AmendParams {
                discarded_messages: discarded.messages.clone(),
                discarded_entries: discarded.entries_of(&subscriber.owner),
            };
            let answer = subscriber.call(|plugin, cx| plugin.amend(params, cx)).await;
            if let Err(failure) = answer {
                subscriber.warn(
                    "amend",
                    "what it changed in the discarded turns was not reverted",
                    &failure,
                    emit,
                );
            }
        }
    }
}
