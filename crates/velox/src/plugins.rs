//! The plugins this binary can load: the first-party ones compiled in, and the directory the
//! third-party ones are installed in.

use velox_core::{Config, HostDirs, Registry};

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
