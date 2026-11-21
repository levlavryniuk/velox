//! The plugin's one config section.

use schemars::JsonSchema;
use serde::Deserialize;

/// `[plugin.config]` of the web plugin.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    /// Addresses, CIDR ranges and hostnames that web access may reach although they are not
    /// public, such as `192.168.1.0/24` or `wiki.lan`. Loopback, private, link-local and the
    /// other special addresses are refused unless they are listed here.
    #[serde(default)]
    pub(crate) allow_private: Vec<String>,
}
