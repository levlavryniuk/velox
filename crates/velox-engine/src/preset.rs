//! The providers velox offers to set up, which the setup wizard, `vx login` and `/login` all
//! put in front of the user, so they offer the same choices and write the same config.

use serde_json::{Value, json};
use velox_protocol::{Answer, Dialog};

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
    /// Whether the plugin config section `section` has this provider.
    fn is_in(&self, section: &Value) -> bool {
        section
            .get("providers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|provider| provider.get("id").and_then(Value::as_str) == Some(self.id))
    }

    /// The plugin config `section`, which is empty when there is none, with this provider added
    /// to what it has; `None` when it has it already or is not a section to add to.
    #[must_use]
    pub fn added_to(&self, section: Option<Value>) -> Option<Value> {
        let mut section = section.unwrap_or_else(|| json!({}));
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

/// An endpoint the user named when a [`PresetKind::Custom`] was chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedEndpoint {
    id: String,
    base_url: String,
}

impl NamedEndpoint {
    /// The endpoint it names. Most hosted endpoints want a key, and the few that do not are
    /// presets of their own, so a named one is taken to want one.
    #[must_use]
    pub fn endpoint(&self) -> Endpoint<'_> {
        Endpoint {
            id: &self.id,
            base_url: &self.base_url,
            requires_api_key: true,
        }
    }
}

/// Asks the user, through `ask`, for the name and base URL of the endpoint to add. `None` when
/// they give up.
///
/// # Errors
///
/// Returns whatever `ask` fails with.
pub async fn name_endpoint<E>(
    mut ask: impl AsyncFnMut(Dialog) -> Result<Option<Answer>, E>,
) -> Result<Option<NamedEndpoint>, E> {
    let questions = [
        Dialog::Input {
            title: "Name of the provider".to_owned(),
            placeholder: Some("my-endpoint".to_owned()),
        },
        Dialog::Input {
            title: "Base URL of its OpenAI-compatible API".to_owned(),
            placeholder: Some("http://localhost:8000/v1".to_owned()),
        },
    ];
    let mut typed = Vec::new();
    for question in questions {
        let Some(Answer::Input { text }) = ask(question).await? else {
            return Ok(None);
        };
        typed.push(text.trim().to_owned());
    }
    Ok(<[String; 2]>::try_from(typed)
        .ok()
        .map(|[id, base_url]| NamedEndpoint { id, base_url }))
}

impl PresetKind {
    /// Whether the user names the endpoint, which is then asked for with [`name_endpoint`].
    #[must_use]
    pub fn is_custom(&self) -> bool {
        *self == Self::Custom
    }
}

impl Preset {
    /// The name the user gives on the command line to mean this preset: the id of its plugin,
    /// or of its endpoint. A custom endpoint has none, since the user names it.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        match &self.kind {
            PresetKind::Plugin => Some(self.plugin),
            PresetKind::Endpoint(endpoint) => Some(endpoint.id),
            PresetKind::Custom => None,
        }
    }

    /// The endpoint this preset sets up: its own, or the one the user `named` for a custom one.
    #[must_use]
    pub fn endpoint<'a>(&'a self, named: Option<&'a NamedEndpoint>) -> Option<Endpoint<'a>> {
        match (&self.kind, named) {
            (PresetKind::Endpoint(endpoint), _) => Some(*endpoint),
            (PresetKind::Custom, Some(named)) => Some(named.endpoint()),
            (PresetKind::Plugin | PresetKind::Custom, _) => None,
        }
    }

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
        !self.kind.is_custom()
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

        let added = OPENROUTER.added_to(Some(section)).unwrap();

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
        let section = OPENROUTER.added_to(None).unwrap();

        assert_eq!(OPENROUTER.added_to(Some(section)), None);
    }

    #[tokio::test]
    async fn a_named_endpoint_is_what_the_user_typed_and_wants_a_key() {
        let mut typed = ["  mine ", "http://x/v1"].into_iter();

        let named = name_endpoint(async |_| {
            Ok::<_, std::convert::Infallible>(typed.next().map(|text| Answer::Input {
                text: text.to_owned(),
            }))
        })
        .await
        .unwrap()
        .unwrap();

        let endpoint = named.endpoint();
        assert_eq!((endpoint.id, endpoint.base_url), ("mine", "http://x/v1"));
        assert!(endpoint.requires_api_key);
    }

    #[tokio::test]
    async fn a_user_who_gives_up_names_nothing() {
        let named = name_endpoint(async |_| Ok::<_, std::convert::Infallible>(None))
            .await
            .unwrap();

        assert_eq!(named, None);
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
