//! `velox doctor`: what is set up, what is wrong, and the command that fixes each problem.

use std::time::{SystemTime, UNIX_EPOCH};

use velox_core::{Config, ConfigError, HostDirs, StartError};
use velox_protocol::AuthMethod;

use super::models::{self, Listing};
use super::{Account, Exit, Loaded};
use crate::cli::Cli;
use crate::config;
use crate::plugin_cli::installs::Installs;
use crate::plugin_cli::list::origin;
use crate::print;

/// What `velox doctor` says, one line at a time, and how many problems it found.
#[derive(Default)]
struct Report {
    lines: Vec<String>,
    problems: usize,
}

impl Report {
    fn heading(&mut self, title: &str) {
        self.lines.push(title.to_owned());
    }

    fn ok(&mut self, what: &str, detail: &str) {
        self.line("ok", what, detail);
    }

    fn note(&mut self, what: &str, detail: &str) {
        self.line("--", what, detail);
    }

    fn problem(&mut self, what: &str, detail: &str, fix: &str) {
        self.problems += 1;
        self.line("FAIL", what, detail);
        self.lines.push(format!("        fix: {fix}"));
    }

    fn line(&mut self, status: &str, what: &str, detail: &str) {
        let line = format!("  {status:<4}  {what}  {detail}");
        self.lines.push(line.trim_end().to_owned());
    }

    /// Prints the report, and fails when it holds a problem.
    fn finish(self) -> Result<(), Exit> {
        print::out(&self.lines.join("\n"));
        match self.problems {
            0 => Ok(()),
            1 => Err(Exit::failure("1 problem found")),
            problems => Err(Exit::failure(format!("{problems} problems found"))),
        }
    }
}

/// `velox doctor`.
pub(crate) async fn doctor(cli: &Cli) -> Result<(), Exit> {
    let mut report = Report::default();
    let path = config::path(cli.config.as_deref()).map_err(Exit::usage)?;
    report.heading("Config");
    let config = match Config::load(&path) {
        Ok(config) => {
            report.ok(&path.display().to_string(), "");
            config
        }
        Err(ConfigError::NotFound { .. }) => {
            report.problem(&path.display().to_string(), "does not exist", "velox setup");
            return report.finish();
        }
        Err(error) => {
            report.problem(
                &path.display().to_string(),
                &error.to_string(),
                "edit the file at the line named above",
            );
            return report.finish();
        }
    };
    let loaded = Loaded::load(path, config).await?;
    check_plugins(&mut report, &loaded);
    let listing = models::list(&loaded, None).await?;
    check_providers(&mut report, &loaded, &listing)?;
    check_default_model(&mut report, &loaded.config, &listing);
    report.finish()
}

fn check_plugins(report: &mut Report, loaded: &Loaded) {
    report.heading("Plugins");
    let installs = loaded
        .config
        .plugins_dir(&HostDirs::from_process())
        .map(Installs::new);
    let width = loaded
        .config
        .plugins
        .iter()
        .map(|entry| entry.id.chars().count())
        .max()
        .unwrap_or_default();
    for entry in &loaded.config.plugins {
        let (source, version) = origin(installs.as_ref(), entry);
        let what = format!("{:<width$}", entry.id);
        let detail = format!("{source} {version}");
        let Some(meeting) = loaded
            .plugins
            .iter()
            .find(|meeting| meeting.entry.id == entry.id)
        else {
            report.note(&what, &format!("{detail}, turned off"));
            continue;
        };
        match &meeting.plugin {
            Ok(_) => report.ok(&what, &detail),
            Err(error) => report.problem(
                &what,
                &format!("{detail}: {error}"),
                &plugin_fix(&entry.id, error),
            ),
        }
    }
}

/// The command or edit that gets a plugin that did not load to load.
fn plugin_fix(id: &str, error: &StartError) -> String {
    match error {
        StartError::UnknownPlugin { .. } => {
            format!("install it with `velox plugin add`, or `velox plugin remove {id}`")
        }
        StartError::PluginSpawn { .. } | StartError::PluginBuild { .. } => {
            format!("`velox plugin update {id}`, or check its `source` in the config")
        }
        StartError::PluginLoad { .. } => format!("check its `[plugin.config]` section for {id}"),
        StartError::Config(_)
        | StartError::NoModel
        | StartError::UnknownModel { .. }
        | StartError::NoPluginsDir { .. }
        | StartError::Credentials(_)
        | StartError::ModelList { .. }
        | StartError::DuplicatePlugin { .. }
        | StartError::PluginIdMismatch { .. } => {
            format!("`velox plugin list` shows where {id} comes from")
        }
    }
}

fn check_providers(report: &mut Report, loaded: &Loaded, listing: &Listing) -> Result<(), Exit> {
    report.heading("Providers");
    let accounts = loaded.accounts()?;
    let width = accounts
        .iter()
        .map(|account| account.login.provider.chars().count())
        .max()
        .unwrap_or_default();
    for account in &accounts {
        let provider = &account.login.provider;
        let what = format!("{provider:<width$}");
        let fix = format!("velox login {provider}");
        match credential_of(loaded, account)? {
            Credential::Stored => report.ok(&what, "credential stored"),
            Credential::RenewedOnUse => {
                report.ok(&what, "credential expired, renewed on the next request");
            }
            Credential::Expired => report.problem(&what, "credential expired", &fix),
            Credential::Missing => report.problem(&what, "no credential", &fix),
        }
    }
    for provider in keyless(&accounts, listing) {
        report.ok(&format!("{provider:<width$}"), "needs no login");
    }
    for unlisted in &listing.unlisted {
        report.problem(
            "models",
            unlisted,
            "check that the provider is reachable, then run `velox models`",
        );
    }
    Ok(())
}

/// The providers that list models without a login: those of the listing that have no account.
fn keyless(accounts: &[Account], listing: &Listing) -> Vec<String> {
    let mut providers: Vec<String> = listing
        .choices
        .iter()
        .map(|choice| choice.reference.provider.clone())
        .filter(|provider| {
            accounts
                .iter()
                .all(|account| account.login.provider != *provider)
        })
        .collect();
    providers.dedup();
    providers
}

/// How good the credential stored for a provider is.
enum Credential {
    Stored,
    /// It has expired, and the provider renews it when a request needs it.
    RenewedOnUse,
    Expired,
    Missing,
}

fn credential_of(loaded: &Loaded, account: &Account) -> Result<Credential, Exit> {
    let Some(stored) = loaded
        .store
        .get(&account.login.provider)
        .map_err(Exit::usage)?
    else {
        return Ok(Credential::Missing);
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    Ok(match stored.expires_at {
        Some(at) if at <= now && account.login.methods.contains(&AuthMethod::OAuth) => {
            Credential::RenewedOnUse
        }
        Some(at) if at <= now => Credential::Expired,
        Some(_) | None => Credential::Stored,
    })
}

fn check_default_model(report: &mut Report, config: &Config, listing: &Listing) {
    report.heading("Default model");
    let Some(model) = &config.model else {
        report.problem(
            "none",
            "the config has no `model`",
            "set `model` in the config; `velox models` lists what you can use",
        );
        return;
    };
    let name = model.to_string();
    if listing
        .choices
        .iter()
        .any(|choice| choice.reference == *model)
    {
        report.ok(&name, "offered");
    } else if listing.needing_login.contains(&model.provider) {
        let fix = format!("velox login {}", model.provider);
        report.problem(&name, "its provider needs a login", &fix);
    } else {
        report.problem(&name, "no provider offers it", "velox models");
    }
}
