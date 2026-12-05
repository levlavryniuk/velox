//! `vx plugin update`: build installed plugins again from the source they were installed from.

use velox_engine::{CargoSource, Launch, PluginEntry, PluginSource};

use super::Context;
use crate::ask::Stop;
use crate::cargo;
use crate::cli::Origin;
use crate::print;

/// Updates the plugin `name`, or every third-party plugin without one. One that cannot be
/// updated keeps the build it has, and the others are still updated.
pub(super) async fn update(cx: &Context, name: Option<&str>) -> Result<(), Stop> {
    let targets = targets(cx, name)?;
    let mut failed = 0_usize;
    for (entry, source) in &targets {
        match update_one(cx, entry, source).await {
            Ok(done) => print::out(&done),
            Err(Stop::Failed(message)) => {
                print::warn(&format!("vx: plugin `{}`: {message}", entry.id));
                failed += 1;
            }
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
        }
    }
    match failed {
        0 => Ok(()),
        count => Err(Stop::failed(format!(
            "{count} of {} plugins could not be updated",
            targets.len()
        ))),
    }
}

type Target<'a> = (&'a PluginEntry, &'a PluginSource);

fn targets<'a>(cx: &'a Context, name: Option<&str>) -> Result<Vec<Target<'a>>, Stop> {
    let Some(name) = name else {
        let third_party = cx.config.plugins.iter();
        return Ok(third_party
            .filter_map(|entry| Some((entry, entry.source.as_ref()?)))
            .collect());
    };
    let entry = cx
        .entry(name)
        .ok_or_else(|| Stop::failed(format!("no plugin `{name}` in the config")))?;
    let source = entry.source.as_ref().ok_or_else(|| {
        Stop::failed(format!(
            "plugin `{name}` is first-party: it is updated with velox"
        ))
    })?;
    Ok(vec![(entry, source)])
}

async fn update_one(
    cx: &Context,
    entry: &PluginEntry,
    source: &PluginSource,
) -> Result<String, Stop> {
    let id = &entry.id;
    match source {
        PluginSource::Cargo(cargo) => reinstall(cx, entry, cargo).await,
        PluginSource::Path { .. } => Ok(format!("{id}: linked, so `/reload` builds it again")),
        PluginSource::Command { .. } => Ok(format!("{id}: runs a command, nothing to update")),
    }
}

/// Builds the plugin again in a staging directory, checks that it still starts with the config
/// it has and is still the same plugin, and only then replaces the build in use.
async fn reinstall(
    cx: &Context,
    entry: &PluginEntry,
    source: &CargoSource,
) -> Result<String, Stop> {
    let id = &entry.id;
    let Some(origin) = Origin::from_source(source) else {
        return Ok(format!("{id}: not installed by velox, nothing to update"));
    };
    let before = cx.installs.version_of(id, source.crate_name.as_deref());
    let staging = cx.installs.staging()?;
    cargo::install(
        &origin,
        cargo::Install::Plugin {
            bin: Some(&source.bin),
            root: staging.path(),
        },
    )?;

    let launch = Launch::new(staging.program(&source.bin));
    let (setup, _ui) = cx.setup()?;
    let manifest = setup
        .probe(&launch, entry.config.clone())
        .await
        .map_err(Stop::failed)?;
    if manifest.id != *id {
        return Err(Stop::failed(format!(
            "the new build calls itself `{}`, so it is a different plugin; the old build is kept",
            manifest.id
        )));
    }
    cx.installs.replace(id, staging)?;

    let after = cx.installs.version_of(id, source.crate_name.as_deref());
    Ok(match (before, after) {
        (Some(before), Some(after)) if before != after => {
            format!("{id}: updated from {before} to {after}")
        }
        (_, Some(version)) => format!("{id}: built again, at {version}"),
        (_, None) => format!("{id}: built again"),
    })
}
