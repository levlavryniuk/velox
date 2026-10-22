//! The login most providers share: an API key.

use velox_plugin::LoginCx;
use velox_protocol::{Credential, ProviderError, ProviderErrorKind};

/// Logs in to `provider` with an API key: offers the one in the first of `env_vars` that is set, and asks the
/// user to type one otherwise, or when they decline it. The key is asked for as a secret, so it
/// is not echoed.
///
/// This is what [`Provider::login`](crate::Provider::login) does for
/// [`AuthMethod::ApiKey`](crate::AuthMethod::ApiKey) unless the provider says otherwise.
///
/// # Errors
///
/// Fails when the user dismisses a prompt or gives an empty key.
pub async fn api_key(
    cx: &LoginCx,
    provider: &str,
    env_vars: &[String],
) -> Result<Credential, ProviderError> {
    if let Some((name, key)) = exported(env_vars, |name| std::env::var(name).ok())
        && cx
            .confirm(format!("Use the {provider} API key in ${name}?"))
            .await?
    {
        return Ok(Credential::api_key(key));
    }
    let typed = cx.secret(format!("Enter {provider} API key")).await?;
    let key = typed.trim();
    if key.is_empty() {
        return Err(ProviderError::new(
            ProviderErrorKind::InvalidRequest,
            "no API key entered",
        ));
    }
    Ok(Credential::api_key(key))
}

/// The first of `env_vars` that holds a key according to `lookup`, with its name.
fn exported(
    env_vars: &[String],
    lookup: impl Fn(&str) -> Option<String>,
) -> Option<(&str, String)> {
    env_vars.iter().find_map(|name| {
        let value = lookup(name)?;
        let key = value.trim();
        (!key.is_empty()).then(|| (name.as_str(), key.to_owned()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn the_first_variable_that_holds_a_key_is_offered() {
        let lookup = |name: &str| match name {
            "SECOND" => Some("  key-2\n".to_owned()),
            "THIRD" => Some("key-3".to_owned()),
            _ => None,
        };

        let env_vars = names(&["FIRST", "SECOND", "THIRD"]);

        let found = exported(&env_vars, lookup);

        assert_eq!(found, Some(("SECOND", "key-2".to_owned())));
    }

    #[test]
    fn a_variable_that_is_blank_offers_nothing() {
        let env_vars = names(&["BLANK"]);

        let found = exported(&env_vars, |_| Some("  ".to_owned()));

        assert_eq!(found, None);
    }
}
