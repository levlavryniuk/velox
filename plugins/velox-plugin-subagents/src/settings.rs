//! What the user chose for each agent, `[plugin.config.<agent>]`, and the copy in force.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use velox_sdk::{AvailableModel, PluginError, ThinkingLevel};

use crate::agents::AGENTS;

/// The plugin's config: by agent name, what that agent runs with. An agent without an entry runs
/// with the session's model and level.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub(crate) struct Settings(BTreeMap<String, Choice>);

/// What one agent runs with; what is unset is the session's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Choice {
    /// The model, as `provider/model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    /// The thinking level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thinking: Option<ThinkingLevel>,
}

impl Settings {
    /// Refuses an entry for an agent there is none of, which is a typo.
    pub(crate) fn check(&self) -> Result<(), PluginError> {
        match self
            .0
            .keys()
            .find(|name| AGENTS.iter().all(|agent| agent.name != *name))
        {
            Some(name) => {
                let agents: Vec<&str> = AGENTS.iter().map(|agent| agent.name).collect();
                Err(PluginError::new(format!(
                    "there is no agent `{name}`; the agents are {}",
                    agents.join(" and ")
                )))
            }
            None => Ok(()),
        }
    }

    /// What `agent` runs with.
    pub(crate) fn of(&self, agent: &str) -> Choice {
        self.0.get(agent).cloned().unwrap_or_default()
    }

    /// These settings with `agent` running with `choice`. An agent left wholly to the session
    /// has no entry.
    pub(crate) fn with(mut self, agent: &str, choice: Choice) -> Self {
        if choice == Choice::default() {
            self.0.remove(agent);
        } else {
            self.0.insert(agent.to_owned(), choice);
        }
        self
    }
}

impl fmt::Display for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let model = self.model.as_deref().unwrap_or("the session's model");
        match (&self.model, self.thinking) {
            (None, None) => f.write_str("the session's model and level"),
            (_, None) => write!(f, "{model}, the session's level"),
            (_, Some(level)) => write!(f, "{model}, thinking {}", level.name()),
        }
    }
}

/// The settings in force, shared by the tool and the command: the config the plugin was
/// initialized with, until `/subagents` saves others.
#[derive(Clone, Default)]
pub(crate) struct Chosen(Arc<RwLock<Settings>>);

impl Chosen {
    pub(crate) fn get(&self) -> Settings {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn set(&self, settings: Settings) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = settings;
    }
}

/// `offered` as `provider/model`, the way [`Choice::model`] and `--model` name it.
pub(crate) fn reference(offered: &AvailableModel) -> String {
    format!("{}/{}", offered.provider, offered.model.id)
}
