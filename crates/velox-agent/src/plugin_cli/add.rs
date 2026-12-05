//! `vx plugin add`: get a plugin, check that it starts, and enable it.
//!
//! A crate is installed with cargo (here); a crate in a directory or a command is linked
//! (see [`link`]). All three are met the same way before they are enabled.

use serde_json::{Value, json};
use velox_engine::{Launch, PluginSource, Setup, StartError};
use velox_protocol::Manifest;
use velox_terminal_ui::Prompter;

use super::{Context, installs, link};
use crate::ask::schema::{fill, required_fields};
use crate::ask::{Stop, on_a_terminal};
use crate::cargo;
use crate::cli::{AddArgs, AddSource, Origin};
use crate::print;

/// Adds the plugin `args` names to the plugin list.
pub(super) async fn add(cx: &Context, args: &AddArgs) -> Result<(), Stop> {
    let bin = args.bin.as_deref();
    match args.source() {
        AddSource::Cargo(origin) => install(cx, origin, bin).await,
        AddSource::Path(path) => link::path(cx, path, bin).await,
        AddSource::Command(command) => link::command(cx, command).await,
    }
}

/// Installs the crate `origin` names and appends it to the plugin list.
///
/// The plugin is built in a staging directory, started there and moved to its own directory
/// only once it has said who it is. The config is written last, so whatever fails before that
/// leaves no trace.
async fn install(cx: &Context, origin: &Origin, bin: Option<&str>) -> Result<(), Stop> {
    let mut staging = cx.installs.staging()?;
    cargo::install(
        origin,
        cargo::Install::Plugin {
            bin,
            root: staging.path(),
        },
    )?;
    let bin = installs::choose_bin(
        &installs::executables(staging.path()),
        bin,
        origin.crate_name.as_deref(),
    )?;
    let launch = Launch::new(staging.program(&bin));
    let (setup, _ui) = cx.setup()?;
    let (manifest, section) = meet(&setup, &launch, async |schema| {
        ask_on_terminal(cx, schema).await
    })
    .await?;

    let id = manifest.id.clone();
    refuse_a_taken_id(cx, &id)?;
    let root = cx.installs.root_of(&id)?;
    if root.exists() {
        return Err(Stop::failed(format!(
            "{} is in the way: delete it if it is a plugin you no longer use",
            root.display()
        )));
    }
    staging.move_to(&root)?;

    enable(cx, &id, &origin.clone().into_source(bin), section.as_ref())?;
    staging.commit();

    print::out(&added(&manifest));
    Ok(())
}

/// What `add` tells the user once the plugin is in the list.
pub(super) fn added(manifest: &Manifest) -> String {
    format!("Added plugin `{}`.\n{}", manifest.id, summary(manifest))
}

/// Appends the plugin `id` to the config, with the config the user filled in for it.
pub(super) fn enable(
    cx: &Context,
    id: &str,
    source: &PluginSource,
    section: Option<&Value>,
) -> Result<(), Stop> {
    let mut file = cx.config_file()?;
    file.set_plugin_source(id, source);
    if let Some(section) = section {
        file.set_plugin_config(id, section);
    }
    file.save().map_err(Stop::failed)
}

pub(super) fn refuse_a_taken_id(cx: &Context, id: &str) -> Result<(), Stop> {
    match cx.entry(id) {
        None => Ok(()),
        Some(entry) if entry.source.is_some() => Err(Stop::failed(format!(
            "plugin `{id}` is installed already: `vx plugin update {id}` builds it again, \
             `vx plugin remove {id}` makes room for another"
        ))),
        Some(_) => Err(Stop::failed(format!(
            "`{id}` is the id of a plugin that comes with velox; the plugin you are adding must \
             have an id of its own"
        ))),
    }
}

/// Starts the plugin at `program` and has it say what it contributes. A plugin that cannot
/// start without config says which, `ask` gets the user to write it, and the config that works
/// is returned with the manifest.
pub(super) async fn meet(
    setup: &Setup,
    launch: &Launch,
    ask: impl AsyncFnOnce(&Value) -> Result<Value, Stop>,
) -> Result<(Manifest, Option<Value>), Stop> {
    let schema = match setup.probe(launch, json!({})).await {
        Ok(manifest) => return Ok((manifest, None)),
        Err(StartError::PluginLoad { source, .. }) if source.config_schema.is_some() => {
            source.config_schema.unwrap_or_default()
        }
        Err(error) => return Err(Stop::failed(error)),
    };
    let section = ask(&schema).await?;
    let manifest = setup
        .probe(launch, section.clone())
        .await
        .map_err(Stop::failed)?;
    Ok((manifest, Some(section)))
}

/// The config section the user fills in for `schema` at the terminal.
pub(super) async fn ask_on_terminal(cx: &Context, schema: &Value) -> Result<Value, Stop> {
    if !on_a_terminal() {
        return Err(Stop::failed(format!(
            "the plugin cannot start without config ({}), and there is no terminal to ask in: \
             run `vx plugin add` in a terminal, or see `vx docs config`",
            required_fields(schema).join(", ")
        )));
    }
    let mut prompter = Prompter::open(cx.keymap.clone())?;
    fill(schema, &mut prompter).await
}

/// What the plugin contributes, for the user to see that it is what they meant to install.
fn summary(manifest: &Manifest) -> String {
    let lines = [
        (
            "providers",
            names(manifest.providers.iter().map(|p| p.id.as_str())),
        ),
        (
            "tools",
            names(manifest.tools.iter().map(|t| t.name.as_str())),
        ),
        (
            "commands",
            names(manifest.commands.iter().map(|c| c.name.as_str())),
        ),
        (
            "hooks",
            names(manifest.hooks.iter().map(|hook| hook.name())),
        ),
    ];
    let lines: Vec<String> = lines
        .into_iter()
        .filter(|(_, names)| !names.is_empty())
        .map(|(kind, names)| format!("  {kind}: {names}"))
        .collect();
    if lines.is_empty() {
        "  It contributes nothing.".to_owned()
    } else {
        lines.join("\n")
    }
}

fn names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use velox_engine::CredentialStore;
    use velox_engine::Registry;
    use velox_terminal_ui::DIALOG_KINDS;

    use super::*;
    use crate::ask::script::{Do, User};

    /// A plugin written in shell, which starts only if its config has a `token`.
    const NEEDS_A_TOKEN: &str = r#"#!/bin/sh
read request
id=$(echo "$request" | sed 's/.*"id":\([0-9]*\).*/\1/')
case "$request" in
*'"token":"s3cret"'*)
    echo '{"jsonrpc":"2.0","id":'$id',"result":{"id":"guarded","protocol":"7.0","providers":[]}}' ;;
*)
    schema='{"type":"object","properties":{"token":{"type":"string"}},"required":["token"]}'
    echo '{"jsonrpc":"2.0","id":'$id',"error":{"code":-32000,"message":"no token","data":{"message":"no token","config_schema":'$schema'}}}' ;;
esac
cat > /dev/null
"#;

    fn plugin_script(dir: &tempfile::TempDir) -> Launch {
        let program = dir.path().join("needs-a-token");
        std::fs::write(&program, NEEDS_A_TOKEN).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Launch::new(program)
    }

    fn setup(dir: &tempfile::TempDir) -> Setup {
        let store = CredentialStore::new(dir.path().join("credentials.json"));
        Setup::new(Registry::new(), store, &DIALOG_KINDS).0
    }

    #[tokio::test]
    async fn the_user_writes_the_config_a_plugin_cannot_start_without() {
        let dir = tempfile::tempdir().unwrap();
        let mut user = User::new([Do::Input("s3cret")]);

        let (manifest, section) = meet(&setup(&dir), &plugin_script(&dir), async |schema| {
            fill(schema, &mut user).await
        })
        .await
        .unwrap();

        assert_eq!(manifest.id, "guarded");
        assert_eq!(section, Some(json!({"token": "s3cret"})));
        assert_eq!(user.titles(), ["token"]);
    }

    #[tokio::test]
    async fn a_user_who_gives_up_adds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut user = User::new([Do::Cancel]);

        let outcome = meet(&setup(&dir), &plugin_script(&dir), async |schema| {
            fill(schema, &mut user).await
        })
        .await;

        assert_eq!(outcome.unwrap_err(), Stop::Cancelled);
    }
}
