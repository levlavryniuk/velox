//! The first-party plugins compiled into this binary.

use velox_core::Registry;

/// Every first-party plugin, by the id its `[[plugin]]` entry uses.
pub(crate) fn first_party() -> Registry {
    Registry::new()
        .with(velox_plugin_files::ID, velox_plugin_files::plugin())
        .with(velox_plugin_shell::ID, velox_plugin_shell::plugin())
        .with(
            velox_plugin_openai_compat::ID,
            velox_plugin_openai_compat::plugin(),
        )
}
