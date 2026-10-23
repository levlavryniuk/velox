//! The plugins this binary can load: the first-party ones compiled in, and the directory the
//! third-party ones are installed in.

use velox_core::{Config, HostDirs, Registry};

/// A first-party plugin that contributes providers, as the setup wizard offers it.
pub(crate) struct ProviderPlugin {
    /// The id of its `[[plugin]]` entry.
    pub(crate) id: &'static str,
    /// What the user reads in the list.
    pub(crate) label: &'static str,
}

/// The extras that are providers, which the setup wizard offers to choose among.
pub(crate) const PROVIDER_PLUGINS: [ProviderPlugin; 3] = [
    ProviderPlugin {
        id: velox_plugin_anthropic::ID,
        label: "Anthropic (Claude)",
    },
    ProviderPlugin {
        id: velox_plugin_openai::ID,
        label: "OpenAI (API key or ChatGPT subscription)",
    },
    ProviderPlugin {
        id: velox_plugin_openai_compat::ID,
        label: "OpenAI-compatible endpoint (Ollama, OpenRouter, ...)",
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
