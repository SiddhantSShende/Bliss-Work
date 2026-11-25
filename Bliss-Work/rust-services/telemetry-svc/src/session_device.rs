//! Device-label and IP-coarsening helpers for `user_sessions` rows, ported from
//! `services/telemetry-svc/app/session_device.py`. Pure functions: no database, no clock.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::net::IpAddr;

// Ordered longest-first so "Edge" is not reported as "Chrome" (its UA contains both) and "Chrome" is
// not reported as "Safari" (ditto). Deliberately coarse: a label an admin can read, not a fingerprint.
const BROWSERS: [(&str, &str); 5] = [
    ("Edg/", "Edge"),
    ("OPR/", "Opera"),
    ("Firefox/", "Firefox"),
    ("Chrome/", "Chrome"),
    ("Safari/", "Safari"),
];
const PLATFORMS: [(&str, &str); 7] = [
    ("Windows", "Windows"),
    ("Macintosh", "macOS"),
    ("Mac OS X", "macOS"),
    ("Android", "Android"),
    ("iPhone", "iOS"),
    ("iPad", "iPadOS"),
    ("Linux", "Linux"),
];

/// A short, non-identifying description of the client, e.g. `Chrome · Windows`. This (not the raw
/// user agent, which is a fingerprint and stays encrypted) is what the UI renders.
pub fn device_label(user_agent: Option<&str>, source: &str) -> String {
    let base = if source == "desktop" {
        "BlissWork Desktop"
    } else {
        user_agent
            .and_then(|ua| BROWSERS.iter().find(|(token, _)| ua.contains(token)))
            .map_or("Browser", |(_, name)| name)
    };
    let platform = user_agent
        .and_then(|ua| PLATFORMS.iter().find(|(token, _)| ua.contains(token)))
        .map(|(_, name)| *name);
    match platform {
        Some(platform) => format!("{base} · {platform}"),
        None => base.to_owned(),
    }
}

/// Coarsen an address to a /24 (v4) or /48 (v6): enough to notice "signed in from somewhere new"
/// without decrypting anything, not enough to identify a household. `None` for an empty or
/// unparsable address.
pub fn ip_prefix(ip: Option<&str>) -> Option<String> {
    let address: IpAddr = ip.filter(|value| !value.is_empty())?.trim().parse().ok()?;
    Some(match address {
        IpAddr::V4(v4) => {
            let masked = u32::from(v4) & 0xFFFF_FF00;
            format!("{}/24", std::net::Ipv4Addr::from(masked))
        }
        IpAddr::V6(v6) => {
            let masked = u128::from(v6) & (!0u128 << 80);
            format!("{}/48", std::net::Ipv6Addr::from(masked))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_use_a_fixed_vocabulary() {
        let edge = "Mozilla/5.0 (Windows NT 10.0) Chrome/120 Safari/537 Edg/120";
        assert_eq!(device_label(Some(edge), "web"), "Edge · Windows");
        let chrome = "Mozilla/5.0 (Macintosh; Intel Mac OS X) Chrome/120 Safari/537";
        assert_eq!(device_label(Some(chrome), "web"), "Chrome · macOS");
        assert_eq!(device_label(Some("curl/8"), "web"), "Browser");
        assert_eq!(device_label(None, "web"), "Browser");
        assert_eq!(
            device_label(Some("Mozilla (Linux)"), "desktop"),
            "BlissWork Desktop · Linux"
        );
        assert_eq!(device_label(None, "desktop"), "BlissWork Desktop");
    }

    #[test]
    fn ip_addresses_are_coarsened() {
        assert_eq!(
            ip_prefix(Some("203.0.113.77")).as_deref(),
            Some("203.0.113.0/24")
        );
        assert_eq!(
            ip_prefix(Some(" 203.0.113.77 ")).as_deref(),
            Some("203.0.113.0/24")
        );
        assert_eq!(
            ip_prefix(Some("2001:db8:abcd:1234:5678::1")).as_deref(),
            Some("2001:db8:abcd::/48")
        );
        assert_eq!(ip_prefix(Some("not an ip")), None);
        assert_eq!(ip_prefix(Some("")), None);
        assert_eq!(ip_prefix(None), None);
    }
}
