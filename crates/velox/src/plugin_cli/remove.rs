//! `velox plugin remove`: delete a third-party plugin, or turn off a first-party one.

use velox_core::PluginSource;

use super::Context;
use super::installs::remove_tree;
use crate::ask::Stop;
use crate::print;

/// Removes the plugin `name`: its entry from the config, then its install directory. A
/// first-party plugin is compiled into velox, so all that can be done to it is to turn it off.
pub(super) fn remove(cx: &Context, name: &str) -> Result<(), Stop> {
    let Some(entry) = cx.entry(name) else {
        return Err(Stop::failed(format!("no plugin `{name}` in the config")));
    };
    let mut file = cx.config_file()?;
    let Some(source) = &entry.source else {
        file.disable_plugin(name);
        file.save().map_err(Stop::failed)?;
        print::out(&format!(
            "`{name}` comes with velox and cannot be removed, so it is turned off instead: \
             `enabled = false` in the config."
        ));
        return Ok(());
    };
    file.remove_plugin(name);
    file.save().map_err(Stop::failed)?;
    // A linked plugin's source is the user's own, and it was never copied anywhere: only an
    // installed plugin has a directory of velox's to delete.
    if let PluginSource::Cargo(_) = source {
        delete_install(cx, name)?;
    }
    print::out(&format!("Removed plugin `{name}`."));
    Ok(())
}

/// Deletes the install directory of `name`. The config no longer names the plugin, so a
/// directory that will not go is only clutter, and a warning is all it gets.
fn delete_install(cx: &Context, name: &str) -> Result<(), Stop> {
    let root = cx.installs.root_of(name)?;
    if let Err(error) = remove_tree(&root) {
        print::warn(&format!(
            "velox: removed `{name}` from the config, but could not delete {}: {error}",
            root.display()
        ));
    }
    Ok(())
}
