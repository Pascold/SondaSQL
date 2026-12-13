//! Checking GitHub for a newer SondaSQL release.
//!
//! One anonymous request to the public GitHub API; nothing about the user,
//! their sessions or their databases is sent.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The release SondaSQL is built from.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/Pascold/SondaSQL/releases/latest";
const TIMEOUT: Duration = Duration::from_secs(10);

/// How often the check runs again while SondaSQL stays open.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// The newest published release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Release {
    /// Tag such as `v0.2.2`.
    pub tag: String,
    /// Release page with the downloads.
    pub url: String,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// `major.minor.patch` from `v1.2.3` or `1.2.3-beta`; `None` if malformed.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

/// True if `tag` is a newer version than `current`.
pub fn is_newer(tag: &str, current: &str) -> bool {
    match (parse_version(tag), parse_version(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

/// Parses the `releases/latest` API response.
fn parse_release(json: &str) -> Option<Release> {
    let release: ApiRelease = serde_json::from_str(json).ok()?;
    (!release.draft && !release.prerelease).then_some(Release {
        tag: release.tag_name,
        url: release.html_url,
    })
}

/// Asks GitHub for the latest release. Blocking; call it on a background
/// thread. Returns `None` on any network or parsing problem, which simply
/// means "no update shown".
pub fn fetch_latest() -> Option<Release> {
    // ureq's own rustls feature brings aws-lc-rs since 3.6; next to the
    // ring of MySQL and PostgreSQL, rustls could not pick a provider and
    // panicked. So ureq is built without one and gets ring here.
    #[allow(deprecated)]
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(provider)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .tls_config(tls)
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let body = agent
        .get(LATEST_RELEASE_API)
        .header("User-Agent", &format!("SondaSQL/{CURRENT_VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|error| tracing::info!("update check failed: {error}"))
        .ok()?
        .body_mut()
        .read_to_string()
        .ok()?;
    parse_release(&body)
}

/// The latest release if it is newer than this build.
pub fn check() -> Option<Release> {
    fetch_latest().filter(|release| is_newer(&release.tag, CURRENT_VERSION))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.1.0"), Some((0, 1, 0)));
        assert_eq!(parse_version("1.12.3"), Some((1, 12, 3)));
        assert_eq!(parse_version("v2.0.0-beta.1"), Some((2, 0, 0)));
        assert_eq!(parse_version("v1.2"), None);
        assert_eq!(parse_version("v1.2.3.4"), None);
        assert_eq!(parse_version("latest"), None);
        assert!(parse_version(CURRENT_VERSION).is_some());
    }

    #[test]
    fn newer_versions_are_detected() {
        assert!(is_newer("v0.2.2", "0.2.1"));
        assert!(is_newer("v0.3.0", "0.2.9"));
        assert!(is_newer("v1.0.0", "0.10.0"));
        assert!(!is_newer("v0.2.1", "0.2.1"));
        assert!(!is_newer("v0.1.9", "0.2.0"));
        assert!(!is_newer("nonsense", "0.2.0"));
    }

    /// Asks the real GitHub API: `cargo test -p sondasql-core -- --ignored
    /// latest_release_from_github`.
    #[test]
    #[ignore = "needs the network"]
    fn latest_release_from_github() {
        let release = fetch_latest().expect("a published release");
        assert!(parse_version(&release.tag).is_some(), "{release:?}");
        assert!(release
            .url
            .starts_with("https://github.com/Pascold/SondaSQL/releases/"));
    }

    #[test]
    fn api_response() {
        let json = r#"{"tag_name":"v0.3.0","html_url":"https://github.com/Pascold/SondaSQL/releases/tag/v0.3.0","draft":false,"prerelease":false,"assets":[]}"#;
        assert_eq!(
            parse_release(json),
            Some(Release {
                tag: "v0.3.0".into(),
                url: "https://github.com/Pascold/SondaSQL/releases/tag/v0.3.0".into(),
            })
        );
        let pre = json.replace("\"prerelease\":false", "\"prerelease\":true");
        assert_eq!(parse_release(&pre), None);
        assert_eq!(parse_release("{}"), None);
        assert_eq!(parse_release("not json"), None);
    }
}
