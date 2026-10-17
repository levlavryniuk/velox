//! The tools the loaded plugins contribute, looked up by name when the model calls them.

use std::sync::Arc;

use jsonschema::Validator;
use velox_plugin::Plugin;
use velox_protocol::{ExecutionMode, PluginError, ToolDecl};

/// A tool and what the Core needs to call it.
pub(crate) struct RegisteredTool {
    pub(crate) plugin: Arc<dyn Plugin>,
    decl: ToolDecl,
    arguments: Validator,
}

impl RegisteredTool {
    pub(crate) fn mode(&self) -> ExecutionMode {
        self.decl.mode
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
                self.decl.name,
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
    /// Registers `decl` as contributed by plugin `owner`.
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
        decl: ToolDecl,
    ) -> Result<Option<String>, PluginError> {
        if let Some((first, _)) = self
            .tools
            .iter()
            .find(|(_, tool)| tool.decl.name == decl.name)
        {
            return Ok(Some(format!(
                "plugin `{owner}`: tool `{}` dropped, plugin `{first}` already contributes it",
                decl.name
            )));
        }
        let arguments = jsonschema::validator_for(&decl.parameters).map_err(|error| {
            PluginError::new(format!(
                "tool `{}`: invalid argument schema: {error}",
                decl.name
            ))
        })?;
        self.tools.push((
            owner.to_owned(),
            RegisteredTool {
                plugin: Arc::clone(plugin),
                decl,
                arguments,
            },
        ));
        Ok(None)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&RegisteredTool> {
        self.tools
            .iter()
            .map(|(_, tool)| tool)
            .find(|tool| tool.decl.name == name)
    }

    /// The declarations to offer the model.
    pub(crate) fn decls(&self) -> Vec<ToolDecl> {
        self.tools
            .iter()
            .map(|(_, tool)| tool.decl.clone())
            .collect()
    }
}
