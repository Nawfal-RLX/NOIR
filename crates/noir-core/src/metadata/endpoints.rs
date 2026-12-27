//! Where the providers live.
//!
//! The defaults are the public endpoints. They can be redirected with
//! environment variables - for a corporate proxy, a self-hosted mirror, or the
//! mock provider server the end-to-end tests run against:
//!
//! | variable                | meaning                                            |
//! |-------------------------|----------------------------------------------------|
//! | `NOIR_TMDB_API_BASE`    | TMDB API v3 base URL (default `https://api.themoviedb.org/3`) |
//! | `NOIR_TMDB_IMAGE_BASE`  | TMDB image base URL (default `https://image.tmdb.org/t/p/`)   |
//! | `NOIR_ANILIST_API_BASE` | AniList GraphQL endpoint (default `https://graphql.anilist.co`) |
//!
//! Credentials are *not* part of this and are never read from here.

use tracing::warn;

use super::{anilist, tmdb};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEndpoints {
    pub tmdb_api: String,
    /// `Some` pins the image base: the one TMDB reports in `/configuration` is ignored.
    pub tmdb_image_base: Option<String>,
    pub anilist_api: String,
}

impl Default for ProviderEndpoints {
    fn default() -> Self {
        Self {
            tmdb_api: tmdb::DEFAULT_API_BASE.to_string(),
            tmdb_image_base: None,
            anilist_api: anilist::DEFAULT_ENDPOINT.to_string(),
        }
    }
}

fn clean(var: &str, raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    match reqwest::Url::parse(raw) {
        Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {
            warn!(
                "{var} is set: using a custom provider endpoint ({})",
                crate::util::redact_url(&u)
            );
            Some(raw.trim_end_matches('/').to_string())
        }
        _ => {
            warn!("{var} is not a valid http(s) URL and is ignored");
            None
        }
    }
}

impl ProviderEndpoints {
    pub fn from_env() -> Self {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let mut e = Self::default();
        if let Some(v) = clean("NOIR_TMDB_API_BASE", get("NOIR_TMDB_API_BASE")) {
            e.tmdb_api = v;
        }
        if let Some(v) = clean("NOIR_TMDB_IMAGE_BASE", get("NOIR_TMDB_IMAGE_BASE")) {
            e.tmdb_image_base = Some(v);
        }
        if let Some(v) = clean("NOIR_ANILIST_API_BASE", get("NOIR_ANILIST_API_BASE")) {
            e.anilist_api = v;
        }
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn defaults_are_the_public_endpoints() {
        let e = ProviderEndpoints::from_lookup(env(&[]));
        assert_eq!(e.tmdb_api, "https://api.themoviedb.org/3");
        assert_eq!(e.anilist_api, "https://graphql.anilist.co");
        assert_eq!(e.tmdb_image_base, None);
    }

    #[test]
    fn overrides_are_validated_and_trimmed() {
        let e = ProviderEndpoints::from_lookup(env(&[
            ("NOIR_TMDB_API_BASE", " http://127.0.0.1:4010/3/ "),
            ("NOIR_TMDB_IMAGE_BASE", "http://127.0.0.1:4010/img/"),
            ("NOIR_ANILIST_API_BASE", "http://127.0.0.1:4010/graphql"),
        ]));
        assert_eq!(e.tmdb_api, "http://127.0.0.1:4010/3");
        assert_eq!(
            e.tmdb_image_base.as_deref(),
            Some("http://127.0.0.1:4010/img")
        );
        assert_eq!(e.anilist_api, "http://127.0.0.1:4010/graphql");
    }

    #[test]
    fn garbage_overrides_fall_back_to_the_defaults() {
        let e = ProviderEndpoints::from_lookup(env(&[
            ("NOIR_TMDB_API_BASE", "file:///etc/passwd"),
            ("NOIR_ANILIST_API_BASE", "not a url"),
            ("NOIR_TMDB_IMAGE_BASE", "   "),
        ]));
        assert_eq!(e, ProviderEndpoints::default());
    }
}
