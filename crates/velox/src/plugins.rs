//! The plugins this binary can load: the first-party ones compiled in, and the directory the
//! third-party ones are installed in.

use serde_json::{Value, json};
use velox_core::{Config, HostDirs, PluginEntry, Registry};

/// A first-party plugin that contributes providers, as the setup wizard offers it.
pub(crate) struct ProviderPlugin {
    /// The id of its `[[plugin]]` entry.
    pub(crate) id: &'static str,
    /// What the user reads in the list.
    pub(crate) label: &'static str,
    /// The endpoint the choice stands for, when the plugin serves many and this names one. The
    /// user is spared its config; without it, the plugin is asked for what it needs.
    pub(crate) endpoint: Option<Endpoint>,
}

impl ProviderPlugin {
    /// Whether the config `entry` is what this choice sets up.
    pub(crate) fn serves(&self, entry: &PluginEntry) -> bool {
        entry.id == self.id
            && self
                .endpoint
                .as_ref()
                .is_none_or(|endpoint| endpoint.is_in(&entry.config))
    }
}

/// A provider of the `openai-compat` plugin that is well known enough to be a choice of its own.
pub(crate) struct Endpoint {
    /// The provider id, which the user logs in to and addresses models by.
    pub(crate) id: &'static str,
    pub(crate) base_url: &'static str,
    pub(crate) requires_api_key: bool,
}

impl Endpoint {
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
    pub(crate) fn added_to(&self, mut section: Value) -> Option<Value> {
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

/// The extras that are providers, which the setup wizard offers to choose among.
pub(crate) const PROVIDER_PLUGINS: [ProviderPlugin; 5] = [
    ProviderPlugin {
        id: velox_plugin_anthropic::ID,
        label: "Anthropic (Claude)",
        endpoint: None,
    },
    ProviderPlugin {
        id: velox_plugin_openai::ID,
        label: "OpenAI (API key or ChatGPT subscription)",
        endpoint: None,
    },
    ProviderPlugin {
        id: velox_plugin_openai_compat::ID,
        label: "OpenRouter (API key)",
        endpoint: Some(Endpoint {
            id: "openrouter",
            base_url: "https://openrouter.ai/api/v1",
            requires_api_key: true,
        }),
    },
    ProviderPlugin {
        id: velox_plugin_openai_compat::ID,
        label: "Ollama (local)",
        endpoint: Some(Endpoint {
            id: "ollama",
            base_url: "http://localhost:11434/v1",
            requires_api_key: false,
        }),
    },
    ProviderPlugin {
        id: velox_plugin_openai_compat::ID,
        label: "Other OpenAI-compatible endpoint (vLLM, LM Studio, ...)",
        endpoint: None,
    },
];

/// The base plugins, which the setup wizard enables without asking.
pub(crate) const BASE_PLUGINS: [&str; 2] = [velox_plugin_files::ID, velox_plugin_shell::ID];

/// Every first-party plugin, by the id its `[[plugin]]` entry uses, and where `config` and the
/// host say third-party plugins are installed.
pub(crate) fn registry(config: &Config) -> Registry {
    let registry = Registry::new()
        .with(velox_plugin_files::ID, velox_plugin_files::plugin())
        .with(velox_plugin_shell::ID, velox_plugin_shell::plugin())
        .with(velox_plugin_anthropic::ID, velox_plugin_anthropic::plugin())
        .with(velox_plugin_openai::ID, velox_plugin_openai::plugin())
        .with(
            velox_plugin_openai_compat::ID,
            velox_plugin_openai_compat::plugin(),
        );
    match config.plugins_dir(&HostDirs::from_process()) {
        Some(dir) => registry.installed_in(dir),
        None => registry,
    }
}
