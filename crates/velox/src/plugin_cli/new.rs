//! `velox plugin new`: write the skeleton of a Rust plugin and link it.

use std::fs;
use std::path::{Path, PathBuf};

use super::{Context, link, template};
use crate::ask::Stop;
use crate::print;

/// Writes a plugin crate called `name` into `dir`, which is `~/.config/velox/plugins/<name>`
/// unless `dir` says otherwise, and links it.
///
/// A plugin that is written and then fails to build stays where it is, for its author to fix:
/// only the link is not made.
pub(super) async fn new(cx: &Context, name: &str, dir: Option<&Path>) -> Result<(), Stop> {
    template::check_name(name)?;
    if cx.entry(name).is_some() {
        return Err(Stop::failed(format!(
            "the config has a plugin `{name}` already: choose another name"
        )));
    }
    let dir = match dir {
        Some(dir) => dir.to_owned(),
        None => default_dir(cx, name)?,
    };
    template::write(&dir, name)?;
    print::out(&format!("Wrote the plugin to {}.", dir.display()));
    match link::path(cx, &dir, None).await {
        Err(Stop::Failed(message)) => Err(Stop::Failed(format!(
            "{message}\nthe plugin is written, but not linked: fix it, then run `velox plugin \
             add --path {}`",
            dir.display()
        ))),
        done => done,
    }
}

fn default_dir(cx: &Context, name: &str) -> Result<PathBuf, Stop> {
    let sources = cx.sources_dir.as_ref().ok_or_else(|| {
        Stop::failed("there is no home directory to write the plugin in: use `--dir`")
    })?;
    fs::create_dir_all(sources)
        .map_err(|error| Stop::failed(format!("{}: {error}", sources.display())))?;
    Ok(sources.join(name))
}
