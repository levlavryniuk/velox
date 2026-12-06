//! `vx plugin new`: write the skeleton of a Rust plugin and link it.

use std::path::{Path, PathBuf};

use velox_engine::HostDirs;

use super::{Context, link, template};
use crate::ask::Stop;
use crate::print;

/// Writes a plugin crate called `name` into `dir`, which is `~/.config/velox/plugins/<name>`
/// unless `dir` says otherwise, and links it.
///
/// A plugin that is written and then fails to build stays where it is, for its author to fix:
/// only the link is not made.
pub(super) async fn new(cx: &Context, name: &str, dir: Option<&Path>) -> Result<(), Stop> {
    if cx.entry(name).is_some() {
        return Err(Stop::failed(format!(
            "the config has a plugin `{name}` already: choose another name"
        )));
    }
    let dir = write(name, dir, cx.sources_dir.as_deref())?;
    match link::path(cx, &dir, None).await {
        Err(Stop::Failed(message)) => Err(Stop::Failed(format!(
            "{message}\nthe plugin is written, but not linked: fix it, then run `vx plugin \
             add --path {}`",
            dir.display()
        ))),
        done => done,
    }
}

/// Writes a plugin crate called `name` for a machine with no config: nothing is linked, because
/// a config holding only this plugin would keep `vx setup` from being the first thing to run.
pub(super) fn new_unlinked(name: &str, dir: Option<&Path>) -> Result<(), Stop> {
    let dir = write(
        name,
        dir,
        HostDirs::from_process().plugin_sources_dir().as_deref(),
    )?;
    print::out(&format!(
        "There is no config yet, so the plugin is not linked: run `vx setup`, then `vx plugin \
         add --path {}`.",
        dir.display()
    ));
    Ok(())
}

/// Writes the crate into `dir`, or into `name` under `sources` without one, and says where.
fn write(name: &str, dir: Option<&Path>, sources: Option<&Path>) -> Result<PathBuf, Stop> {
    template::check_name(name)?;
    let dir = match (dir, sources) {
        (Some(dir), _) => dir.to_owned(),
        (None, Some(sources)) => sources.join(name),
        (None, None) => {
            return Err(Stop::failed(
                "there is no home directory to write the plugin in: use `--dir`",
            ));
        }
    };
    template::write(&dir, name)?;
    print::out(&format!("Wrote the plugin to {}.", dir.display()));
    Ok(dir)
}
