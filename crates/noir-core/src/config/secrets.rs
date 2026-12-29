//! Credential storage.
//!
//! The TMDB credential is read from the environment first (`TMDB_ACCESS_TOKEN`
//! for a v4 read-access token, `TMDB_API_KEY` for a v3 key) and otherwise from a
//! user-private file in the configuration directory. The value is never part of
//! `Settings`, never sent to the frontend after it was submitted and never
//! logged: callers only see `CredentialStatus`.

use std::path::PathBuf;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::errors::{NoirError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CredentialSource {
    Environment,
    Stored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CredentialKind {
    /// TMDB v3 `api_key` query parameter.
    ApiKey,
    /// TMDB v4 "API Read Access Token", sent as a bearer token.
    AccessToken,
}

#[derive(Clone)]
pub struct TmdbCredential {
    pub value: String,
    pub kind: CredentialKind,
    pub source: CredentialSource,
}

impl std::fmt::Debug for TmdbCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TmdbCredential")
            .field("kind", &self.kind)
            .field("source", &self.source)
            .field("value", &"<redacted>")
            .finish()
    }
}

impl TmdbCredential {
    pub fn classify(value: &str) -> CredentialKind {
        // v4 tokens are JWTs: three dot separated base64url segments, ~200 chars.
        if value.len() > 60 && value.matches('.').count() == 2 {
            CredentialKind::AccessToken
        } else {
            CredentialKind::ApiKey
        }
    }
}

/// What the frontend may know about the credential.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialStatus {
    pub configured: bool,
    pub source: Option<CredentialSource>,
    pub kind: Option<CredentialKind>,
    /// Last four characters, e.g. `••••c9f2`.
    pub hint: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoredSecrets {
    #[serde(default)]
    tmdb_credential: Option<String>,
}

pub struct SecretsStore {
    path: PathBuf,
    stored: RwLock<StoredSecrets>,
    /// Test hook / explicit override of the environment lookup.
    env_override: RwLock<Option<Option<String>>>,
}

impl SecretsStore {
    pub fn load(path: PathBuf) -> Self {
        let stored = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<StoredSecrets>(&s).ok())
            .unwrap_or_default();
        Self {
            path,
            stored: RwLock::new(stored),
            env_override: RwLock::new(None),
        }
    }

    fn env_value(&self) -> Option<String> {
        if let Some(over) = self.env_override.read().unwrap().clone() {
            return over;
        }
        ["TMDB_ACCESS_TOKEN", "TMDB_API_KEY"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .map(|v| v.trim().to_string())
            .find(|v| !v.is_empty() && !v.starts_with("your_") && !v.contains("placeholder"))
    }

    /// Overrides the environment lookup (`Some(None)` = pretend it is unset).
    pub fn set_env_override(&self, value: Option<Option<String>>) {
        *self.env_override.write().unwrap() = value;
    }

    pub fn tmdb_credential(&self) -> Option<TmdbCredential> {
        if let Some(v) = self.env_value() {
            return Some(TmdbCredential {
                kind: TmdbCredential::classify(&v),
                value: v,
                source: CredentialSource::Environment,
            });
        }
        let stored = self.stored.read().unwrap();
        stored
            .tmdb_credential
            .clone()
            .filter(|v| !v.is_empty())
            .map(|v| TmdbCredential {
                kind: TmdbCredential::classify(&v),
                value: v,
                source: CredentialSource::Stored,
            })
    }

    pub fn status(&self) -> CredentialStatus {
        match self.tmdb_credential() {
            Some(c) => {
                let tail: String = c
                    .value
                    .chars()
                    .rev()
                    .take(4)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                CredentialStatus {
                    configured: true,
                    source: Some(c.source),
                    kind: Some(c.kind),
                    hint: Some(format!("••••{tail}")),
                }
            }
            None => CredentialStatus {
                configured: false,
                source: None,
                kind: None,
                hint: None,
            },
        }
    }

    /// Stores (or clears, with `None`) the user supplied credential.
    pub fn set_tmdb_credential(&self, value: Option<String>) -> Result<()> {
        let cleaned = value
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        if let Some(v) = &cleaned {
            if v.len() < 16
                || v.len() > 1024
                || v.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(NoirError::invalid(
                    "That does not look like a TMDB API key or read-access token.",
                ));
            }
        }
        {
            let mut stored = self.stored.write().unwrap();
            stored.tmdb_credential = cleaned;
        }
        self.persist()
    }

    fn persist(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&*self.stored.read().unwrap())?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_masks_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretsStore::load(dir.path().join("secrets.json"));
        store.set_env_override(Some(None));
        assert!(!store.status().configured);

        store
            .set_tmdb_credential(Some("0123456789abcdef0123456789abcdef".into()))
            .unwrap();
        let st = store.status();
        assert!(st.configured);
        assert_eq!(st.source, Some(CredentialSource::Stored));
        assert_eq!(st.hint.as_deref(), Some("••••cdef"));
        assert_eq!(st.kind, Some(CredentialKind::ApiKey));

        // survives a reload
        let again = SecretsStore::load(dir.path().join("secrets.json"));
        again.set_env_override(Some(None));
        assert!(again.status().configured);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("secrets.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        store.set_tmdb_credential(None).unwrap();
        assert!(!store.status().configured);
    }

    #[test]
    fn environment_wins_and_debug_is_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretsStore::load(dir.path().join("s.json"));
        store
            .set_tmdb_credential(Some("stored-key-stored-key-1234".into()))
            .unwrap();
        store.set_env_override(Some(Some("env-key-env-key-env-key-9999".into())));
        let c = store.tmdb_credential().unwrap();
        assert_eq!(c.source, CredentialSource::Environment);
        assert!(!format!("{c:?}").contains("env-key"));
    }

    #[test]
    fn rejects_garbage() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretsStore::load(dir.path().join("s.json"));
        assert!(store.set_tmdb_credential(Some("short".into())).is_err());
        assert!(store
            .set_tmdb_credential(Some("has space in it but is long enough".into()))
            .is_err());
    }

    #[test]
    fn classifies_tokens() {
        let jwt = format!("{}.{}.{}", "a".repeat(30), "b".repeat(100), "c".repeat(40));
        assert_eq!(TmdbCredential::classify(&jwt), CredentialKind::AccessToken);
        assert_eq!(
            TmdbCredential::classify("0123456789abcdef0123456789abcdef"),
            CredentialKind::ApiKey
        );
    }
}
