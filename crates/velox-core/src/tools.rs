//! The tools the loaded plugins contribute, looked up by name when the model calls them.

use std::sync::Arc;

use jsonschema::Validator;
use velox_plugin::Plugin;
use velox_protocol::{
    DisplayLines, DisplayRequest, ExecutionMode, PluginError, ToolCall, ToolDeclaration, ToolResult,
};

use crate::core::collision_warning;

/// A tool and what the Core needs to call it.
pub(crate) struct RegisteredTool {
    pub(crate) plugin: Arc<dyn Plugin>,
    declaration: ToolDeclaration,
    arguments: Validator,
}

impl RegisteredTool {
    pub(crate) fn mode(&self) -> ExecutionMode {
        self.declaration.mode
    }

    /// The header of `call`, as the tool renders it.
    pub(crate) async fn display_call(&self, call: &ToolCall) -> DisplayLines {
        self.display(DisplayRequest::Call {
            tool: call.name.clone(),
            args: call.args.clone(),
        })
        .await
    }

    /// The body of `result` of `call`, as the tool renders it; `partial` while it still runs.
    pub(crate) async fn display_result(
        &self,
        call: &ToolCall,
        result: &ToolResult,
        partial: bool,
    ) -> DisplayLines {
        self.display(DisplayRequest::Result {
            tool: call.name.clone(),
            args: call.args.clone(),
            result: result.clone(),
            partial,
        })
        .await
    }

    async fn display(&self, request: DisplayRequest) -> DisplayLines {
        self.plugin
            .display(vec![request])
            .await
            .into_iter()
            .next()
            .flatten()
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
    /// Registers `declaration` as contributed by plugin `owner`.
    ///
    /// Returns a warning instead when an earlier plugin already offers the name.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError`] when the declared argument schema is not a valid JSON Schema.
    pub(crate) fn register(
        &mut self,
        owner: &str,
        plugin: &Arc<dyn Plugin>,
        declaration: ToolDeclaration,
    ) -> Result<Option<String>, PluginError> {
        if let Some((first, _)) = self
            .tools
            .iter()
            .find(|(_, tool)| tool.declaration.name == declaration.name)
        {
            return Ok(Some(collision_warning(
                owner,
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
            owner.to_owned(),
            RegisteredTool {
                plugin: Arc::clone(plugin),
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

    /// The declarations to offer the model.
    pub(crate) fn declarations(&self) -> Vec<ToolDeclaration> {
        self.tools
            .iter()
            .map(|(_, tool)| tool.declaration.clone())
            .collect()
    }
}
