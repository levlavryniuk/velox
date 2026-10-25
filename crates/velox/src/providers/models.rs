//! `velox models`: what each provider offers.

use serde_json::{Value, json};
use velox_core::ModelChoice;
use velox_protocol::{ModelCost, ThinkingLevel};

use super::{Exit, Loaded};
use crate::cli::Cli;
use crate::print;
use crate::table::table;

const HEADER: [&str; 4] = ["MODEL", "CONTEXT", "THINKING", "COST PER 1M TOKENS"];

/// What listing found: the models, and what kept some provider from offering any.
#[derive(Default)]
pub(super) struct Listing {
    pub(super) choices: Vec<ModelChoice>,
    /// Providers that offer nothing until someone logs in to them.
    pub(super) needing_login: Vec<String>,
    /// Plugins that did not load.
    pub(super) unloaded: Vec<String>,
    /// Providers that could not list their models.
    pub(super) unlisted: Vec<String>,
}

impl Listing {
    fn problems(&self) -> impl Iterator<Item = &String> {
        self.unloaded.iter().chain(&self.unlisted)
    }
}

/// `velox models`: prints the models of the providers of the config, or only those of
/// `provider`, as a table or as JSON. Exits with 2 when a provider needs a login.
pub(crate) async fn models(cli: &Cli, provider: Option<&str>, json: bool) -> Result<(), Exit> {
    let loaded = Loaded::open(cli).await?;
    let listing = list(&loaded, provider).await?;
    if json {
        print::out(&to_json(&listing.choices));
    } else if !listing.choices.is_empty() {
        print::out(&to_table(&listing.choices));
    } else if listing.needing_login.is_empty() && listing.problems().next().is_none() {
        print::warn("no models to list");
    }
    for problem in listing.problems() {
        print::warn(&format!("warning: {problem}"));
    }
    match (listing.needing_login.as_slice(), listing.problems().next()) {
        ([], None) => Ok(()),
        ([], Some(_)) => Err(Exit::failure("some providers could not be listed")),
        (providers, _) => Err(Exit::usage(format!(
            "no models from {}: log in with {}",
            providers.join(", "),
            providers
                .iter()
                .map(|provider| format!("`velox login {provider}`"))
                .collect::<Vec<_>>()
                .join(" or ")
        ))),
    }
}

/// The models `loaded` offers, of `provider` alone when it is named.
pub(super) async fn list(loaded: &Loaded, provider: Option<&str>) -> Result<Listing, Exit> {
    let mut listing = Listing::default();
    for meeting in &loaded.plugins {
        let plugin = match &meeting.plugin {
            Ok(plugin) => plugin.clone(),
            Err(error) => {
                listing.unloaded.push(format!(
                    "plugin `{}` did not load: {error}",
                    meeting.entry.id
                ));
                continue;
            }
        };
        let plugin = match provider {
            Some(provider) => plugin.only(provider),
            None => plugin,
        };
        let logins = loaded.setup.logins(&plugin).map_err(Exit::usage)?;
        let missing = logins.into_iter().filter(|login| !login.logged_in);
        listing
            .needing_login
            .extend(missing.map(|login| login.provider));
        let models = loaded.setup.models(&plugin).await;
        listing.choices.extend(models.choices);
        listing.unlisted.extend(models.problems);
    }
    if let Some(provider) = provider
        && listing.choices.is_empty()
        && listing.needing_login.is_empty()
        && listing.problems().next().is_none()
    {
        return Err(Exit::usage(format!(
            "no provider `{provider}` in the config: `velox doctor` shows what is set up"
        )));
    }
    Ok(listing)
}

fn to_table(choices: &[ModelChoice]) -> String {
    let rows: Vec<[String; 4]> = choices
        .iter()
        .map(|choice| {
            let model = &choice.model;
            [
                choice.reference.to_string(),
                tokens(u64::from(model.context_window)),
                thinking(&model.thinking_levels),
                cost(model.cost.as_ref()),
            ]
        })
        .collect();
    table(HEADER, &rows)
}

fn thinking(levels: &[ThinkingLevel]) -> String {
    if levels.is_empty() {
        "-".to_owned()
    } else {
        levels
            .iter()
            .map(|level| level.name())
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn cost(cost: Option<&ModelCost>) -> String {
    match cost {
        Some(cost) => format!(
            "${} in, ${} out",
            money(cost.rates.input),
            money(cost.rates.output)
        ),
        None => "-".to_owned(),
    }
}

/// A price in dollars without trailing zeros: `3`, `0.5`, `0.125`.
fn money(dollars: f64) -> String {
    let text = format!("{dollars:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// A count of tokens as `200k` or `1M`.
fn tokens(count: u64) -> String {
    match count {
        1_000_000.. => format!("{}M", count / 1_000_000),
        1_000.. => format!("{}k", count / 1_000),
        _ => count.to_string(),
    }
}

/// The models as a JSON array: what the provider says of each, and its address `provider/model`.
fn to_json(choices: &[ModelChoice]) -> String {
    let models: Vec<Value> = choices.iter().map(model_json).collect();
    serde_json::to_string_pretty(&models).unwrap_or_else(|_| "[]".to_owned())
}

fn model_json(choice: &ModelChoice) -> Value {
    let mut model = serde_json::to_value(&choice.model).unwrap_or_else(|_| json!({}));
    if let Some(fields) = model.as_object_mut() {
        fields.insert("ref".to_owned(), json!(choice.reference.to_string()));
        fields.insert("provider".to_owned(), json!(choice.reference.provider));
    }
    model
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_of_tokens_is_in_the_largest_unit() {
        assert_eq!(tokens(512), "512");
        assert_eq!(tokens(128_000), "128k");
        assert_eq!(tokens(1_000_000), "1M");
    }

    #[test]
    fn a_price_drops_its_trailing_zeros() {
        assert_eq!(money(3.0), "3");
        assert_eq!(money(0.125), "0.125");
    }
}
