//! `vx plugin enable | disable`: turn a plugin on or off without going through `vx setup`.

use super::Context;
use crate::ask::Stop;
use crate::plugins::is_base_or_extra;
use crate::print;

const RELOAD_NOTE: &str = "A running session picks it up with `/reload`.";

/// Turns the plugin `name` on. A base plugin or an Extra that the config does not name yet gets
/// an entry, which is how an Extra that came with a newer velox is switched on.
pub(super) fn enable(cx: &Context, name: &str) -> Result<(), Stop> {
    if cx.entry(name).is_none() && !is_base_or_extra(name) {
        return Err(Stop::failed(format!(
            "no plugin `{name}` in the config, and it is not a first-party Extra: install it \
             with `vx plugin add`"
        )));
    }
    let mut file = cx.config_file()?;
    file.enable_plugin(name);
    file.save().map_err(Stop::failed)?;
    print::out(&format!("Enabled `{name}`. {RELOAD_NOTE}"));
    Ok(())
}

/// Turns the plugin `name` off, which leaves its entry and config where they are.
pub(super) fn disable(cx: &Context, name: &str) -> Result<(), Stop> {
    if cx.entry(name).is_none() {
        return Err(Stop::failed(format!("no plugin `{name}` in the config")));
    }
    let mut file = cx.config_file()?;
    file.disable_plugin(name);
    file.save().map_err(Stop::failed)?;
    print::out(&format!("Disabled `{name}`. {RELOAD_NOTE}"));
    Ok(())
}
