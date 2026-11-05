//! Linked plugins: ones velox runs from where their source lives, so that editing them and
//! reloading is the whole loop.
//!
//! A crate is built in place, into the target directory all linked plugins share, every time
//! velox starts or reloads; a command is run as written. Nothing is copied into the data
//! directory, which is also why there is nothing to update, and nothing of the plugin's to delete
//! when it is removed.

use std::path::Path;

use velox_engine::{BuildOutput, Launch, PluginSource};

use super::Context;
use super::add::{added, ask_on_terminal, enable, meet, refuse_a_taken_id};
use crate::ask::Stop;
use crate::print;

/// Links the crate in the directory `path`: builds it, checks that it starts, and appends it to
/// the plugin list. `bin` picks the executable of a crate that builds several.
///
/// The config is written last, so whatever fails before that leaves no trace.
pub(super) async fn path(cx: &Context, path: &Path, bin: Option<&str>) -> Result<(), Stop> {
    let path = path
        .canonicalize()
        .map_err(|error| Stop::failed(format!("{}: {error}", path.display())))?;
    let program = cx
        .linker
        .build(&path, bin, BuildOutput::Inherit)
        .await
        .map_err(Stop::failed)?;
    let source = PluginSource::Path {
        path,
        bin: bin.map(str::to_owned),
    };
    link(cx, &Launch::new(program), &source).await
}

/// Links the command, which is a program and the arguments it takes: checks that it starts as a
/// plugin, and appends it to the plugin list.
pub(super) async fn command(cx: &Context, command: &[String]) -> Result<(), Stop> {
    let Some((program, args)) = command.split_first() else {
        return Err(Stop::failed("`--command` needs a program to run"));
    };
    let launch = Launch::new(program).with_args(args.iter().cloned());
    let source = PluginSource::Command {
        program: program.clone(),
        args: args.to_vec(),
    };
    link(cx, &launch, &source).await
}

/// Meets the plugin that `launch` starts, and enables it as `source`.
pub(super) async fn link(cx: &Context, launch: &Launch, source: &PluginSource) -> Result<(), Stop> {
    let (setup, _ui) = cx.setup()?;
    let (manifest, section) = meet(&setup, launch, async |schema| {
        ask_on_terminal(cx, schema).await
    })
    .await?;
    refuse_a_taken_id(cx, &manifest.id)?;
    enable(cx, &manifest.id, source, section.as_ref())?;
    print::out(&added(&manifest));
    Ok(())
}
