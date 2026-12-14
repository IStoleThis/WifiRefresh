//! Which anisette server Impactor talks to.
//!
//! Anisette data comes from Apple's ADI library. When that library isn't available
//! locally, omnisette asks a remote "anisette v3" server instead. By default that's a
//! public server; these helpers let users point Impactor at their own instance
//! (for example `anisette-v3-server` running on the same Linux machine).
//!
//! Precedence, highest first:
//! 1. an explicit override (e.g. `plumesign --anisette-url`)
//! 2. the `IMPACTOR_ANISETTE_URL` environment variable
//! 3. the URL saved in `accounts.json` (Settings → Anisette server)
//! 4. omnisette's built-in default

use std::path::PathBuf;

use plume_core::AnisetteConfiguration;

use crate::AccountStore;

/// Environment variable that overrides the anisette server for one run.
pub const ANISETTE_URL_ENV: &str = "IMPACTOR_ANISETTE_URL";

/// Cleans up a user-entered anisette server URL.
///
/// Trims whitespace and trailing slashes, and assumes `http://` for bare
/// `host:port` values such as `localhost:6969`. Returns `Ok(None)` for an empty
/// value (meaning "use the default server").
pub fn normalize_anisette_url(input: &str) -> Result<Option<String>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    if trimmed.chars().any(char::is_whitespace) {
        return Err(format!("\"{trimmed}\" is not a valid URL"));
    }

    let (scheme, rest) = trimmed.split_once("://").unwrap_or(("http", trimmed));
    let scheme = scheme.to_ascii_lowercase();
    let rest = rest.trim_end_matches('/');

    if (scheme != "http" && scheme != "https") || rest.is_empty() {
        return Err(format!(
            "\"{trimmed}\" must be an http:// or https:// address, e.g. http://localhost:6969"
        ));
    }

    Ok(Some(format!("{scheme}://{rest}")))
}

/// Resolves the anisette server URL to use, or `None` for omnisette's default.
pub fn resolve_anisette_url(
    explicit: Option<&str>,
    store: Option<&AccountStore>,
) -> Option<String> {
    let from_env = std::env::var(ANISETTE_URL_ENV).ok();

    [
        explicit,
        from_env.as_deref(),
        store.and_then(|s| s.anisette_url()),
    ]
    .into_iter()
    .flatten()
    .find_map(|candidate| normalize_anisette_url(candidate).ok().flatten())
}

/// Builds the anisette configuration every Impactor tool should use.
pub fn anisette_configuration(
    data_path: PathBuf,
    explicit: Option<&str>,
    store: Option<&AccountStore>,
) -> AnisetteConfiguration {
    let config = AnisetteConfiguration::default().set_configuration_path(data_path);

    match resolve_anisette_url(explicit, store) {
        Some(url) => config.set_anisette_url_v3(url),
        None => config,
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_anisette_url;

    #[test]
    fn normalizes_common_inputs() {
        assert_eq!(normalize_anisette_url("  "), Ok(None));
        assert_eq!(
            normalize_anisette_url("http://localhost:6969/"),
            Ok(Some("http://localhost:6969".to_string()))
        );
        assert_eq!(
            normalize_anisette_url("localhost:6969"),
            Ok(Some("http://localhost:6969".to_string()))
        );
        assert_eq!(
            normalize_anisette_url(" https://ani.example.com "),
            Ok(Some("https://ani.example.com".to_string()))
        );
    }

    #[test]
    fn rejects_bad_inputs() {
        assert!(normalize_anisette_url("ftp://example.com").is_err());
        assert!(normalize_anisette_url("http://").is_err());
        assert!(normalize_anisette_url("local host:6969").is_err());
    }
}
