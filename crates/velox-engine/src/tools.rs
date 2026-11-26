//! The tools the loaded plugins contribute, looked up by name when the model calls them.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use jsonschema::Validator;
use velox_plugin::Plugin;
use velox_protocol::{
    DisplayLines, DisplayRequest, ExecutionMode, PluginError, ToolCall, ToolDeclaration, ToolResult,
};

use crate::event::Emitter;
use crate::load::collision_warning;
use crate::ui::Answerer;

/// The plugin that owns some tools: where their calls go, and how long it gets to render them.
///
/// Rendering is cosmetic, so a plugin that does not answer `display` within its time is not
/// waited for again: its tools are drawn the default way from then on and the user is told once.
/// The plugin stays enabled and keeps running its tools.
pub(crate) struct ToolOwner {
    id: String,
    pub(crate) plugin: Arc<dyn Plugin>,
    display_timeout: Duration,
    went_silent: AtomicBool,
}

/// What a plugin rendered, as the Core asks for it.
pub(crate) struct Rendered {
    /// One answer per request, in order.
    pub(crate) lines: Vec<DisplayLines>,
    /// What to tell the user, when the plugin has just been given up on.
    pub(crate) warning: Option<String>,
}

impl ToolOwner {
    /// The owner called `id` in the config, whose `display` gets `display_timeout` to answer.
    pub(crate) fn new(id: &str, plugin: &Arc<dyn Plugin>, display_timeout: Duration) -> Self {
        Self {
            id: id.to_owned(),
            plugin: Arc::clone(plugin),
            display_timeout,
            went_silent: AtomicBool::new(false),
        }
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// Asks the plugin to render `requests`.
    pub(crate) async fn display(&self, requests: Vec<DisplayRequest>) -> Rendered {
        let defaults = vec![None; requests.len()];
        if self.went_silent.load(Ordering::Relaxed) {
            return Rendered {
                lines: defaults,
                warning: None,
            };
        }
        let asked = self.plugin.display(requests);
        match tokio::time::timeout(self.display_timeout, asked).await {
            Ok(lines) => Rendered {
                lines,
                warning: None,
            },
            Err(_) => Rendered {
                lines: defaults,
                warning: self.give_up(),
            },
        }
    }

    /// Stops asking the plugin to render. The warning is for whoever is first to give up.
    fn give_up(&self) -> Option<String> {
        let first = !self.went_silent.swap(true, Ordering::Relaxed);
        first.then(|| {
            format!(
                "plugin `{}`: display did not answer within {}, its tool calls are drawn the \
                 default way from now on",
                self.id,
                humantime::format_duration(self.display_timeout)
            )
        })
    }
}

/// A tool and what the Core needs to call it.
pub(crate) struct RegisteredTool {
    pub(crate) owner: Arc<ToolOwner>,
    declaration: ToolDeclaration,
    arguments: Validator,
}

impl RegisteredTool {
    pub(crate) fn mode(&self) -> ExecutionMode {
        self.declaration.mode
    }

    /// The header of `call`, as the tool renders it.
    pub(crate) async fn display_call(&self, call: &ToolCall, events: &Emitter) -> DisplayLines {
        self.display(
            DisplayRequest::Call {
                tool: call.name.clone(),
                args: call.args.clone(),
            },
            events,
        )
        .await
    }

    /// The body of `result` of `call`, as the tool renders it; `partial` while it still runs.
    pub(crate) async fn display_result(
        &self,
        call: &ToolCall,
        result: &ToolResult,
        partial: bool,
        events: &Emitter,
    ) -> DisplayLines {
        self.display(
            DisplayRequest::Result {
                tool: call.name.clone(),
                args: call.args.clone(),
                result: result.clone(),
                partial,
            },
            events,
        )
        .await
    }

    async fn display(&self, request: DisplayRequest, events: &Emitter) -> DisplayLines {
        let rendered = self.owner.display(vec![request]).await;
        if let Some(warning) = rendered.warning {
            events.warn(warning);
        }
        rendered.lines.into_iter().next().flatten()
    }

    /// Checks `args` against the schema the tool declared; the error lists every violation.
    pub(crate) fn validate(&self, args: &serde_json::Value) -> Result<(), String> {
        let violations: Vec<String> = self
            .arguments
            .iter_errors(args)
            .map(|error| {
                let path = error.instance_path().to_string();
                if path.is_empty() {
                    error.to_string()
                } else {
                    format!("{path}: {error}")
                }
            })
            .collect();
        if violations.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "invalid arguments for `{}`: {}",
                self.declaration.name,
                violations.join("; ")
            ))
        }
    }
}

/// The tools contributed so far, in config order; the first plugin to offer a name keeps it.
#[derive(Default)]
pub(crate) struct ToolRegistry {
    tools: Vec<(String, RegisteredTool)>,
}

impl ToolRegistry {
    /// Registers `declaration` as contributed by `owner`.
    ///
    /// Returns a warning instead when an earlier plugin already offers the name.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the declared argument schema is not a valid JSON Schema.
    pub(crate) fn register(
        &mut self,
        owner: &Arc<ToolOwner>,
        declaration: ToolDeclaration,
    ) -> Result<Option<String>, PluginError> {
        if let Some((first, _)) = self
            .tools
            .iter()
            .find(|(_, tool)| tool.declaration.name == declaration.name)
        {
            return Ok(Some(collision_warning(
                owner.id(),
                "tool",
                &declaration.name,
                first,
            )));
        }
        let arguments = jsonschema::validator_for(&declaration.parameters).map_err(|error| {
            PluginError::new(format!(
                "tool `{}`: invalid argument schema: {error}",
                declaration.name
            ))
        })?;
        self.tools.push((
            owner.id().to_owned(),
            RegisteredTool {
                owner: Arc::clone(owner),
                declaration,
                arguments,
            },
        ));
        Ok(None)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&RegisteredTool> {
        self.tools
            .iter()
            .map(|(_, tool)| tool)
            .find(|tool| tool.declaration.name == name)
    }

    /// The declarations to offer the model: those of the tools whose dialogs `answerer` draws,
    /// so that the model never calls a tool to ask what nobody will see.
    pub(crate) fn declarations(&self, answerer: &Answerer) -> Vec<ToolDeclaration> {
        self.tools
            .iter()
            .map(|(_, tool)| &tool.declaration)
            .filter(|declaration| declaration.asks.iter().all(|kind| answerer.draws(*kind)))
            .cloned()
            .collect()
    }
}
