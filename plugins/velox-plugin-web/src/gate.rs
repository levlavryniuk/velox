//! The address gate: which hosts a model-chosen URL may reach.
//!
//! A connection to a non-public address is refused when it opens, against the address that
//! would be connected to, unless the user's `allow_private` config covers it.

use std::error::Error;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use ipnet::IpNet;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use velox_sdk::PluginError;

use crate::network::Resolver;

/// Everything below `prefix` bits of `base`, as `(base, prefix)`.
type V4Range = (Ipv4Addr, u8);
type V6Range = (Ipv6Addr, u8);

/// The IPv4 ranges that are not the public internet.
const SPECIAL_V4: [V4Range; 15] = [
    (Ipv4Addr::UNSPECIFIED, 8),           // "this network"
    (Ipv4Addr::new(10, 0, 0, 0), 8),      // RFC 1918
    (Ipv4Addr::new(100, 64, 0, 0), 10),   // carrier-grade NAT
    (Ipv4Addr::new(127, 0, 0, 0), 8),     // loopback
    (Ipv4Addr::new(169, 254, 0, 0), 16),  // link-local, cloud metadata
    (Ipv4Addr::new(172, 16, 0, 0), 12),   // RFC 1918
    (Ipv4Addr::new(192, 0, 0, 0), 24),    // IETF protocol assignments
    (Ipv4Addr::new(192, 0, 2, 0), 24),    // documentation
    (Ipv4Addr::new(192, 88, 99, 0), 24),  // 6to4 relay anycast
    (Ipv4Addr::new(192, 168, 0, 0), 16),  // RFC 1918
    (Ipv4Addr::new(198, 18, 0, 0), 15),   // benchmarking
    (Ipv4Addr::new(198, 51, 100, 0), 24), // documentation
    (Ipv4Addr::new(203, 0, 113, 0), 24),  // documentation
    (Ipv4Addr::new(224, 0, 0, 0), 4),     // multicast
    (Ipv4Addr::new(240, 0, 0, 0), 4),     // reserved, and the broadcast address
];

/// The IPv6 ranges that are not the public internet, apart from the transition ranges that
/// embed an IPv4 address, which [`embedded_v4`] hands back to the IPv4 table.
const SPECIAL_V6: [V6Range; 11] = [
    (Ipv6Addr::UNSPECIFIED, 96), // unspecified, loopback, IPv4-compatible
    (Ipv6Addr::new(0x64, 0xff9b, 1, 0, 0, 0, 0, 0), 48), // local-use NAT64
    (Ipv6Addr::new(0x100, 0, 0, 0, 0, 0, 0, 0), 64), // discard-only
    (Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 23), // IETF protocol assignments, Teredo
    (Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0), 32), // documentation
    (Ipv6Addr::new(0x3fff, 0, 0, 0, 0, 0, 0, 0), 20), // documentation
    (Ipv6Addr::new(0x5f00, 0, 0, 0, 0, 0, 0, 0), 16), // segment routing
    (Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0), 7), // unique local
    (Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10), // link-local
    (Ipv6Addr::new(0xfec0, 0, 0, 0, 0, 0, 0, 0), 10), // site-local
    (Ipv6Addr::new(0xff00, 0, 0, 0, 0, 0, 0, 0), 8), // multicast
];

fn in_v4(ip: Ipv4Addr, (base, prefix): V4Range) -> bool {
    let mask = u32::MAX << (32 - u32::from(prefix));
    ip.to_bits() & mask == base.to_bits() & mask
}

fn in_v6(ip: Ipv6Addr, (base, prefix): V6Range) -> bool {
    let mask = u128::MAX << (128 - u32::from(prefix));
    ip.to_bits() & mask == base.to_bits() & mask
}

/// NAT64, which carries the IPv4 address in its last 32 bits.
const NAT64: V6Range = (Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0, 0), 96);

/// 6to4, which carries the IPv4 address in bits 16 to 48.
const SIX_TO_FOUR: V6Range = (Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0), 16);

/// The IPv4 address an IPv6 transition address carries, which is where traffic ends up.
fn embedded_v4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let octets = ip.octets();
    if in_v6(ip, NAT64) {
        let [.., a, b, c, d] = octets;
        Some(Ipv4Addr::new(a, b, c, d))
    } else if in_v6(ip, SIX_TO_FOUR) {
        let [_, _, a, b, c, d, ..] = octets;
        Some(Ipv4Addr::new(a, b, c, d))
    } else {
        None
    }
}

/// Whether `ip` is an address of the public internet.
pub(crate) fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => !SPECIAL_V4.iter().any(|range| in_v4(ip, *range)),
        IpAddr::V6(ip) => match embedded_v4(ip) {
            Some(embedded) => is_public(IpAddr::V4(embedded)),
            None => !SPECIAL_V6.iter().any(|range| in_v6(ip, *range)),
        },
    }
}

/// What the user's `allow_private` config lets the plugin reach beyond the public internet.
#[derive(Debug, Default)]
pub(crate) struct AllowPrivate {
    addresses: Vec<IpAddr>,
    ranges: Vec<IpNet>,
    hostnames: Vec<String>,
}

impl AllowPrivate {
    /// Reads the config entries: each is an address, a CIDR range or a hostname.
    pub(crate) fn parse(entries: &[String]) -> Result<Self, PluginError> {
        let mut allowed = Self::default();
        for entry in entries {
            if let Ok(address) = entry.parse::<IpAddr>() {
                allowed.addresses.push(address.to_canonical());
            } else if let Ok(range) = entry.parse::<IpNet>() {
                allowed.ranges.push(range);
            } else if is_hostname(entry) {
                allowed.hostnames.push(normalize_host(entry));
            } else {
                return Err(PluginError::new(format!(
                    "invalid config: allow_private entry `{entry}` is not an address, a CIDR range or a hostname"
                )));
            }
        }
        Ok(allowed)
    }

    /// Whether `ip`, the address of a URL that names `host`, is one the user allowed.
    fn covers(&self, host: &str, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        self.addresses.contains(&ip)
            || self.ranges.iter().any(|range| range.contains(&ip))
            || self.names(host)
    }

    /// Whether the user named `host` itself.
    fn names(&self, host: &str) -> bool {
        self.hostnames.contains(&normalize_host(host))
    }
}

fn normalize_host(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// A DNS name: dot-separated labels of letters, digits and inner hyphens.
fn is_hostname(text: &str) -> bool {
    let name = text.trim_end_matches('.');
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// A connection to an address the gate refused.
#[derive(Debug, Clone)]
pub(crate) struct Blocked {
    host: String,
    ip: IpAddr,
}

impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host == self.ip.to_string() {
            write!(f, "refused: {} is not a public address", self.ip)?;
        } else {
            write!(
                f,
                "refused: {} resolves to {}, which is not a public address",
                self.host, self.ip
            )?;
        }
        f.write_str(". Only the user can allow it, with `allow_private` in the web plugin's config")
    }
}

impl Error for Blocked {}

/// Why the gate refused a URL.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// A scheme other than `http` or `https`.
    Scheme(String),
    /// A user name or password in the URL, which the client would send as a credential.
    Credentials,
    /// An address that is not public.
    Address(Blocked),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scheme(scheme) => {
                write!(f, "only http and https URLs are read, not {scheme}")
            }
            Self::Credentials => f.write_str("URLs with a user name or password are not read"),
            Self::Address(blocked) => blocked.fmt(f),
        }
    }
}

/// The gate itself: [`check_url`](Self::check_url) for what needs no lookup, and the resolver it
/// installs in the client for what does.
#[derive(Clone)]
pub(crate) struct Gate {
    allow: Arc<AllowPrivate>,
    /// Addresses that stand in for the public internet, on a test network.
    stand_ins: Arc<[IpAddr]>,
}

impl Gate {
    /// The gate that lets through the public internet, the `stand_ins` for it, and what `allow`
    /// allows.
    pub(crate) fn new(allow: AllowPrivate, stand_ins: &[IpAddr]) -> Self {
        Self {
            allow: Arc::new(allow),
            stand_ins: stand_ins.iter().map(IpAddr::to_canonical).collect(),
        }
    }

    /// The HTTP client every request goes out on, its names looked up by `resolver`: each
    /// connection passes the gate, and none has cookies, a proxy or redirects followed for it.
    pub(crate) fn client(&self, resolver: Arc<dyn Resolver>) -> Result<Client, PluginError> {
        Client::builder()
            .user_agent(concat!("velox/", env!("CARGO_PKG_VERSION")))
            .redirect(Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(GatedResolver {
                upstream: resolver,
                gate: self.clone(),
            }))
            .build()
            .map_err(|error| PluginError::new(format!("could not start the web client: {error}")))
    }

    /// Refuses what the client could not check when it connects: another scheme than `http` or
    /// `https`, credentials in the URL, and an address written into the URL, which is connected
    /// to without a lookup.
    pub(crate) fn check_url(&self, url: &Url) -> Result<(), Refusal> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Refusal::Scheme(url.scheme().to_owned()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Refusal::Credentials);
        }
        match literal_address(url) {
            Some(ip) if !self.permits(&ip.to_string(), ip) => Err(Refusal::Address(Blocked {
                host: ip.to_string(),
                ip,
            })),
            Some(_) | None => Ok(()),
        }
    }

    /// Whether `url` is on the public internet: its address, or every address its name
    /// resolves to with `resolver`, is public, and the user did not name its host as private.
    /// What `allow_private` lets the plugin reach stays off the internet: only a public URL may
    /// be handed to a service outside the user's network.
    pub(crate) async fn is_public_url(&self, url: &Url, resolver: &dyn Resolver) -> bool {
        if self.check_url(url).is_err() {
            return false;
        }
        let addresses = match (literal_address(url), url.host_str()) {
            (Some(ip), _) => vec![ip],
            (None, Some(host)) if !self.allow.names(host) => {
                resolver.resolve(host).await.unwrap_or_default()
            }
            (None, Some(_) | None) => Vec::new(),
        };
        !addresses.is_empty() && addresses.into_iter().all(|ip| self.is_public(ip))
    }

    /// Whether `ip` is on the public internet, or stands in for it.
    fn is_public(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        is_public(ip) || self.stand_ins.contains(&ip)
    }

    /// Whether a connection to `ip` may open, for a URL that names `host`.
    fn permits(&self, host: &str, ip: IpAddr) -> bool {
        self.is_public(ip) || self.allow.covers(host, ip)
    }
}

/// The address written into `url` as its host, if one is.
fn literal_address(url: &Url) -> Option<IpAddr> {
    match url.host()? {
        url::Host::Ipv4(ip) => Some(IpAddr::V4(ip)),
        url::Host::Ipv6(ip) => Some(IpAddr::V6(ip)),
        url::Host::Domain(_) => None,
    }
}

/// Resolves through the configured resolver and refuses the whole name when any of its
/// addresses is not allowed, so changing answers cannot get a private address past the gate.
pub(crate) struct GatedResolver {
    upstream: Arc<dyn Resolver>,
    gate: Gate,
}

impl Resolve for GatedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let upstream = Arc::clone(&self.upstream);
        let gate = self.gate.clone();
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let ips = upstream.resolve(&host).await?;
            if ips.is_empty() {
                return Err(format!("{host} has no addresses").into());
            }
            if let Some(ip) = ips.iter().find(|ip| !gate.permits(&host, **ip)) {
                return Err(Box::new(Blocked { host, ip: *ip }) as Box<dyn Error + Send + Sync>);
            }
            let addresses: Addrs = Box::new(
                ips.into_iter()
                    .map(|ip| SocketAddr::new(ip, 0))
                    .collect::<Vec<_>>()
                    .into_iter(),
            );
            Ok(addresses)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_public_text(ip: &str) -> bool {
        is_public(ip.parse().unwrap())
    }

    #[test]
    fn the_public_internet_passes() {
        for ip in [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "172.15.255.255",
            "172.32.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "2606:4700:4700::1111",
            "2a00:1450:4001::200e",
            // Transition addresses that carry a public IPv4 address.
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::1",
        ] {
            assert!(is_public_text(ip), "{ip}");
        }
    }

    #[test]
    fn the_edges_of_the_special_ranges_do_not_pass() {
        for ip in [
            "0.255.255.255",
            "100.64.0.0",
            "100.127.255.255",
            "172.16.0.0",
            "172.31.255.255",
            "169.254.0.0",
            "169.254.255.255",
            "224.0.0.0",
            "fe80::",
            "febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fc00::",
            "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "2002:a00:1::1",
        ] {
            assert!(!is_public_text(ip), "{ip}");
        }
    }

    #[test]
    fn a_hostname_is_labels_of_letters_digits_and_inner_hyphens() {
        for good in [
            "wiki",
            "wiki.lan",
            "a-b.c1.example.com",
            "Wiki.LAN.",
            "1.example",
        ] {
            assert!(is_hostname(good), "{good}");
        }
        for bad in [
            "", ".", "a..b", "-a", "a-", "a b", "a_b", "http://a", "a/b", "a:80",
        ] {
            assert!(!is_hostname(bad), "{bad}");
        }
    }
}
