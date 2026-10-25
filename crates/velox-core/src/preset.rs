//! The providers velox offers to set up, which the setup wizard, `velox login` and `/login` all
//! put in front of the user, so they offer the same choices and write the same config.

use serde_json::{Value, json};
use velox_protocol::Dialog;

use crate::config::{Config, PluginEntry};

/// A first-party plugin that contributes providers, as it is offered to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    /// The id of its `[[plugin]]` entry.
    pub plugin: &'static str,
    /// What the user reads in the list.
    pub label: &'static str,
    /// What choosing it asks of the user.
    pub kind: PresetKind,
}

/// What a [`Preset`] stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresetKind {
    /// The plugin as it is: it starts without config, or asks for what it needs.
    Plugin,
    /// One well-known endpoint of a plugin that serves many. The user is spared its config.
    Endpoint(Endpoint<'static>),
    /// An endpoint of the same plugin that the user names: its id and its base URL.
    Custom,
}

/// A provider of the `openai-compat` plugin: where it is and whether it wants an API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint<'a> {
    /// The provider id, which the user logs in to and addresses models by.
    pub id: &'a str,
    /// The URL the plugin calls.
    pub base_url: &'a str,
    /// Whether the endpoint wants an API key.
    pub requires_api_key: bool,
}

impl Endpoint<'_> {
    /// An endpoint the user named. Most hosted endpoints want a key, and the few that do not
    /// are presets of their own, so a named one is taken to want one.
    #[must_use]
    pub fn named<'a>(id: &'a str, base_url: &'a str) -> Endpoint<'a> {
        Endpoint {
            id,
            base_url,
            requires_api_key: true,
        }
    }

    /// Whether the plugin config section `section` has this provider.
    fn is_in(&self, section: &Value) -> bool {
        section
            .get("providers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|provider| provider.get("id").and_then(Value::as_str) == Some(self.id))
    }

    /// `section` with this provider added to what it has, or `None` when it has it already or is
    /// not a section to add to.
    #[must_use]
    pub fn added_to(&self, mut section: Value) -> Option<Value> {
        if self.is_in(&section) {
            return None;
        }
        let providers = section
            .as_object_mut()?
            .entry("providers")
            .or_insert_with(|| json!([]))
            .as_array_mut()?;
        providers.push(json!({
            "id": self.id,
            "base_url": self.base_url,
            "requires_api_key": self.requires_api_key,
        }));
        Some(section)
    }
}

/// What a [`PresetKind::Custom`] asks the user: the name of the provider, then the base URL of
/// its API, to be answered with text.
#[must_use]
pub fn endpoint_questions() -> [Dialog; 2] {
    [
        Dialog::Input {
            title: "Name of the provider".to_owned(),
            placeholder: Some("my-endpoint".to_owned()),
        },
        Dialog::Input {
            title: "Base URL of its OpenAI-compatible API".to_owned(),
            placeholder: Some("http://localhost:8000/v1".to_owned()),
        },
    ]
}

impl Preset {
    /// Whether the config `entry` is what this choice sets up.
    #[must_use]
    pub fn serves(&self, entry: &PluginEntry) -> bool {
        entry.id == self.plugin
            && match &self.kind {
                PresetKind::Plugin | PresetKind::Custom => true,
                PresetKind::Endpoint(endpoint) => endpoint.is_in(&entry.config),
            }
    }

    /// Whether `config` has this provider enabled already. A custom endpoint never is: there can
    /// always be another.
    #[must_use]
    pub fn is_set_up_in(&self, config: &Config) -> bool {
        self.kind != PresetKind::Custom
            && config
                .plugins
                .iter()
                .any(|entry| entry.enabled && self.serves(entry))
    }

    /// The config section of this preset's plugin that `config` has, when it has one with
    /// something in it.
    #[must_use]
    pub fn written_section(&self, config: &Config) -> Option<Value> {
        config
            .plugins
            .iter()
            .find(|entry| entry.id == self.plugin)
            .map(|entry| entry.config.clone())
            .filter(|section| section.as_object().is_some_and(|fields| !fields.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPENROUTER: Endpoint<'_> = Endpoint {
        id: "openrouter",
        base_url: "https://openrouter.ai/api/v1",
        requires_api_key: true,
    };

    fn config(toml: &str) -> Config {
        Config::parse(toml, std::path::Path::new("config.toml")).unwrap()
    }

    #[test]
    fn an_endpoint_joins_the_providers_a_section_has() {
        let section = json!({"providers": [{"id": "mine", "base_url": "http://x/v1"}]});

        let added = OPENROUTER.added_to(section).unwrap();

        let ids: Vec<_> = added["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|provider| provider["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["mine", "openrouter"]);
    }

    #[test]
    fn an_endpoint_a_section_has_already_is_not_added_again() {
        let section = OPENROUTER.added_to(json!({})).unwrap();

        assert_eq!(OPENROUTER.added_to(section), None);
    }

    #[test]
    fn a_named_endpoint_wants_a_key() {
        assert!(Endpoint::named("mine", "http://x/v1").requires_api_key);
    }

    #[test]
    fn a_preset_is_set_up_when_an_enabled_entry_serves_it() {
        let openrouter = Preset {
            plugin: "openai-compat",
            label: "OpenRouter",
            kind: PresetKind::Endpoint(OPENROUTER),
        };
        let custom = Preset {
            plugin: "openai-compat",
            label: "Other",
            kind: PresetKind::Custom,
        };
        let with_it = config(
            "[[plugin]]\nid = \"openai-compat\"\n\
             [[plugin.config.providers]]\nid = \"openrouter\"\nbase_url = \"x\"\n",
        );
        let without_it = config("[[plugin]]\nid = \"openai-compat\"\n");
        let turned_off = config(
            "[[plugin]]\nid = \"openai-compat\"\nenabled = false\n\
             [[plugin.config.providers]]\nid = \"openrouter\"\nbase_url = \"x\"\n",
        );

        assert!(openrouter.is_set_up_in(&with_it));
        assert!(!openrouter.is_set_up_in(&without_it));
        assert!(!openrouter.is_set_up_in(&turned_off));
        assert!(!custom.is_set_up_in(&with_it), "there can be another");
    }
}
