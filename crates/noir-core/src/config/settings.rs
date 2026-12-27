//! User settings: typed, validated, persisted as a single JSON document in the
//! `app_settings` table and broadcast to interested subsystems on change.

use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;

use super::shortcut::normalize_shortcut;
use crate::database::Db;
use crate::errors::{NoirError, Result};
use crate::util::now_secs;

const SETTINGS_KEY: &str = "settings.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AnimeProvider {
    #[default]
    Anilist,
    Tmdb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TitleLanguage {
    #[default]
    English,
    Romaji,
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Animations {
    /// Follow the operating system's reduced-motion preference.
    #[default]
    System,
    Full,
    Reduced,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LibrarySettings {
    /// Run an incremental scan of every library root when the app starts.
    pub startup_scan: bool,
    /// Watch library roots for new/removed/renamed files while the app runs.
    pub monitor_filesystem: bool,
    /// Full reconciliation interval in minutes (0 disables it).
    pub periodic_reconcile_minutes: u32,
    /// Process discoveries automatically instead of asking.
    pub auto_import: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncSettings {
    /// "Update New Episodes"
    pub update_new_episodes: bool,
    /// "Update New Shows & Movies"
    pub update_new_shows: bool,
    /// "Refresh Metadata" (allows background refresh of stale metadata and is
    /// included when the user confirms a synchronisation).
    pub refresh_metadata: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MetadataSettings {
    /// BCP-47 language requested from TMDB.
    pub language: String,
    pub include_adult: bool,
    pub anime_provider: AnimeProvider,
    pub title_language: TitleLanguage,
    /// Use TMDB episode data for anime when AniList has none and a reliable
    /// TMDB match exists. Off unless the user opts in.
    pub anime_episode_fallback: bool,
    /// How long cached provider details are considered fresh.
    pub cache_ttl_hours: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerSettings {
    /// Percentage of the runtime after which an episode counts as watched.
    pub watched_threshold_percent: u8,
    pub resume_playback: bool,
    /// Positions earlier than this are not resumed.
    pub resume_min_seconds: u32,
    pub autoplay_next: bool,
    pub autoplay_countdown_seconds: u32,
    /// mpv `hwdec` value: `auto-safe`, `auto`, `no`, `vaapi`, `nvdec`, ...
    pub hardware_decoding: String,
    pub volume: u8,
    pub muted: bool,
    pub seek_step_seconds: u32,
    pub seek_step_long_seconds: u32,
    /// Comma separated ISO 639 codes, e.g. `jpn,eng`.
    pub preferred_audio_languages: String,
    pub preferred_subtitle_languages: String,
    pub subtitles_default_on: bool,
    /// Load external subtitle files that sit next to the video.
    pub subtitle_auto_load: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotificationSettings {
    pub enabled: bool,
    pub duration_ms: u32,
    pub show_artwork: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppearanceSettings {
    /// One of [`THEMES`]: the background and surfaces. `custom` works them out from `custom_background`.
    pub theme: String,
    /// One of [`ACCENTS`]: the colour of buttons, selections, progress and focus. `custom` uses `custom_accent`.
    pub accent: String,
    /// The accent when `accent` is `custom`, as `#rrggbb`.
    pub custom_accent: String,
    /// The background when `theme` is `custom`, as `#rrggbb`. The interface keeps it dark and readable
    /// whatever is chosen (that is worked out where it is drawn, see `src/app/theme.ts`).
    pub custom_background: String,
    pub animations: Animations,
}

/// Screenshots of the film's picture (see `crate::playback`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScreenshotSettings {
    /// The keys that take one while a film is on, written as `Ctrl+Shift+S` (see [`normalize_shortcut`]).
    /// Never anything that cannot be used: [`Settings::sanitize`] puts the default back.
    pub shortcut: String,
    /// `png` (lossless, the film's own pixels) | `jpg`
    pub format: String,
    /// Where the last one was saved: the Save dialog opens there next time. Empty: the pictures folder.
    pub last_directory: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PerformanceSettings {
    pub metadata_concurrency: u8,
    pub image_concurrency: u8,
    pub watcher_debounce_ms: u32,
    pub file_stable_ms: u32,
    pub max_scan_depth: u32,
    pub artwork_cache_max_mb: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LoggingSettings {
    /// `error` | `warn` | `info` | `debug` | `trace`
    pub level: String,
}

/// Discord Rich Presence (see `crate::discord`). Off until the person has read what is shared and said yes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiscordSettings {
    /// Show NOIR on the Discord profile. Never true without `consent_given`: [`Settings::sanitize`] sees to it.
    pub enabled: bool,
    /// The person has been told what is shared and agreed. Taking it back switches everything off.
    pub consent_given: bool,
    /// Name the title and the episode. Off: the profile only says "Watching in NOIR".
    pub show_activity: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub library: LibrarySettings,
    pub sync: SyncSettings,
    pub metadata: MetadataSettings,
    pub player: PlayerSettings,
    pub notifications: NotificationSettings,
    pub appearance: AppearanceSettings,
    pub performance: PerformanceSettings,
    pub logging: LoggingSettings,
    pub discord: DiscordSettings,
    pub screenshot: ScreenshotSettings,
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self {
            startup_scan: true,
            monitor_filesystem: true,
            periodic_reconcile_minutes: 30,
            auto_import: false,
        }
    }
}

impl Default for SyncSettings {
    fn default() -> Self {
        Self {
            update_new_episodes: true,
            update_new_shows: true,
            refresh_metadata: false,
        }
    }
}

impl Default for MetadataSettings {
    fn default() -> Self {
        Self {
            language: "en-US".into(),
            include_adult: false,
            anime_provider: AnimeProvider::Anilist,
            title_language: TitleLanguage::English,
            anime_episode_fallback: false,
            cache_ttl_hours: 24 * 7,
        }
    }
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            watched_threshold_percent: 90,
            resume_playback: true,
            resume_min_seconds: 15,
            autoplay_next: true,
            autoplay_countdown_seconds: 8,
            hardware_decoding: "auto-safe".into(),
            volume: 100,
            muted: false,
            seek_step_seconds: 10,
            seek_step_long_seconds: 60,
            preferred_audio_languages: String::new(),
            preferred_subtitle_languages: "eng".into(),
            subtitles_default_on: true,
            subtitle_auto_load: true,
        }
    }
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            duration_ms: 4000,
            show_artwork: true,
        }
    }
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: "noir".into(),
            accent: "violet".into(),
            custom_accent: DEFAULT_CUSTOM_ACCENT.into(),
            custom_background: DEFAULT_CUSTOM_BACKGROUND.into(),
            animations: Animations::System,
        }
    }
}

impl Default for ScreenshotSettings {
    fn default() -> Self {
        Self {
            shortcut: DEFAULT_SCREENSHOT_SHORTCUT.into(),
            format: "png".into(),
            last_directory: String::new(),
        }
    }
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self {
            metadata_concurrency: 3,
            image_concurrency: 4,
            watcher_debounce_ms: 2000,
            file_stable_ms: 3000,
            max_scan_depth: 6,
            artwork_cache_max_mb: 1024,
        }
    }
}

impl Default for LoggingSettings {
    fn default() -> Self {
        Self {
            level: "info".into(),
        }
    }
}

impl Default for DiscordSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            consent_given: false,
            show_activity: true,
        }
    }
}

const HWDEC_ALLOWED: &[&str] = &[
    "auto-safe",
    "auto",
    "auto-copy",
    "no",
    "vaapi",
    "vaapi-copy",
    "nvdec",
    "nvdec-copy",
    "vdpau",
    "videotoolbox",
    "d3d11va",
    "dxva2",
    "vulkan",
];
/// The backgrounds on offer (`tests/fixtures/appearance.json` holds the same lists, which the interface's
/// tables are checked against). `custom` is worked out from the colour the person picked.
pub const THEMES: &[&str] = &[
    "noir", "midnight", "amoled", "graphite", "ember", "forest", "ocean", "plum", "wine", "custom",
];
/// The accent colours on offer; `custom` is the one the person picked.
pub const ACCENTS: &[&str] = &[
    "violet", "indigo", "blue", "sky", "cyan", "teal", "emerald", "lime", "amber", "orange", "red",
    "rose", "pink", "fuchsia", "custom",
];
pub const DEFAULT_CUSTOM_ACCENT: &str = "#7c3aed";
pub const DEFAULT_CUSTOM_BACKGROUND: &str = "#0b0b14";
pub const DEFAULT_SCREENSHOT_SHORTCUT: &str = "Ctrl+Shift+S";
const SCREENSHOT_FORMATS: &[&str] = &["png", "jpg"];
const LEVELS: &[&str] = &["error", "warn", "info", "debug", "trace"];

impl Settings {
    /// Clamps every value into its valid range; unknown enum-like strings fall
    /// back to defaults so a corrupt settings file can never brick the app.
    pub fn sanitize(&mut self) {
        let d = Settings::default();
        let p = &mut self.player;
        p.watched_threshold_percent = p.watched_threshold_percent.clamp(50, 100);
        p.resume_min_seconds = p.resume_min_seconds.min(600);
        p.autoplay_countdown_seconds = p.autoplay_countdown_seconds.clamp(0, 60);
        p.volume = p.volume.min(130);
        p.seek_step_seconds = p.seek_step_seconds.clamp(1, 120);
        p.seek_step_long_seconds = p.seek_step_long_seconds.clamp(5, 600);
        if !HWDEC_ALLOWED.contains(&p.hardware_decoding.as_str()) {
            p.hardware_decoding = d.player.hardware_decoding.clone();
        }
        p.preferred_audio_languages = clean_lang_list(&p.preferred_audio_languages);
        p.preferred_subtitle_languages = clean_lang_list(&p.preferred_subtitle_languages);

        let n = &mut self.notifications;
        n.duration_ms = n.duration_ms.clamp(1500, 15000);

        let a = &mut self.appearance;
        if !THEMES.contains(&a.theme.as_str()) {
            a.theme = d.appearance.theme.clone();
        }
        if !ACCENTS.contains(&a.accent.as_str()) {
            a.accent = d.appearance.accent.clone();
        }
        a.custom_accent = normalize_hex(&a.custom_accent).unwrap_or(d.appearance.custom_accent);
        a.custom_background =
            normalize_hex(&a.custom_background).unwrap_or(d.appearance.custom_background);

        let sc = &mut self.screenshot;
        sc.shortcut = normalize_shortcut(&sc.shortcut).unwrap_or(d.screenshot.shortcut);
        if !SCREENSHOT_FORMATS.contains(&sc.format.as_str()) {
            sc.format = d.screenshot.format;
        }
        let dir = sc.last_directory.trim();
        sc.last_directory = if dir.len() > 1024 || dir.contains('\0') {
            String::new()
        } else {
            dir.to_string()
        };

        let f = &mut self.performance;
        f.metadata_concurrency = f.metadata_concurrency.clamp(1, 8);
        f.image_concurrency = f.image_concurrency.clamp(1, 12);
        f.watcher_debounce_ms = f.watcher_debounce_ms.clamp(250, 30_000);
        f.file_stable_ms = f.file_stable_ms.clamp(500, 120_000);
        f.max_scan_depth = f.max_scan_depth.clamp(1, 16);
        f.artwork_cache_max_mb = f.artwork_cache_max_mb.clamp(64, 65_536);

        let m = &mut self.metadata;
        m.cache_ttl_hours = m.cache_ttl_hours.clamp(1, 24 * 365);
        if m.language.trim().is_empty() || m.language.len() > 12 {
            m.language = d.metadata.language.clone();
        }

        self.library.periodic_reconcile_minutes =
            self.library.periodic_reconcile_minutes.min(24 * 60);
        if !LEVELS.contains(&self.logging.level.as_str()) {
            self.logging.level = d.logging.level.clone();
        }

        // Rich Presence on without the person's consent is impossible, however the value got here
        // (an old file, a hand-edited one, a patch that forgot the consent).
        if !self.discord.consent_given {
            self.discord.enabled = false;
        }
    }
}

/// `#rgb` or `#rrggbb` in any case, as `#rrggbb` in lower case; anything else is `None`.
pub fn normalize_hex(raw: &str) -> Option<String> {
    let digits = raw.trim().strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        6 => Some(format!("#{}", digits.to_ascii_lowercase())),
        3 => {
            let mut out = String::from("#");
            for c in digits.chars() {
                let c = c.to_ascii_lowercase();
                out.push(c);
                out.push(c);
            }
            Some(out)
        }
        _ => None,
    }
}

fn clean_lang_list(raw: &str) -> String {
    raw.split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| {
            !s.is_empty() && s.len() <= 8 && s.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// RFC 7396 style merge: objects merge recursively, everything else replaces.
fn merge_patch(target: &mut Value, patch: &Value) {
    match (target, patch) {
        (Value::Object(t), Value::Object(p)) => {
            for (k, v) in p {
                match t.get_mut(k) {
                    Some(existing) if existing.is_object() && v.is_object() => {
                        merge_patch(existing, v)
                    }
                    _ => {
                        t.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (t, p) => *t = p.clone(),
    }
}

pub struct SettingsStore {
    db: Db,
    current: RwLock<Settings>,
    tx: watch::Sender<Settings>,
}

impl SettingsStore {
    pub async fn load(db: &Db) -> Result<Self> {
        let row: Option<(String,)> = sqlx::query_as("SELECT value FROM app_settings WHERE key = ?")
            .bind(SETTINGS_KEY)
            .fetch_optional(db.pool())
            .await?;
        let mut settings = match row {
            Some((json,)) => serde_json::from_str::<Settings>(&json).unwrap_or_else(|e| {
                tracing::warn!("stored settings are unreadable ({e}); falling back to defaults");
                Settings::default()
            }),
            None => Settings::default(),
        };
        settings.sanitize();
        let (tx, _rx) = watch::channel(settings.clone());
        Ok(Self {
            db: db.clone(),
            current: RwLock::new(settings),
            tx,
        })
    }

    pub fn get(&self) -> Settings {
        self.current.read().unwrap().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Settings> {
        self.tx.subscribe()
    }

    /// Applies a (partial) JSON patch, validates, persists and notifies.
    pub async fn update(&self, patch: Value) -> Result<Settings> {
        if !patch.is_object() {
            return Err(NoirError::invalid("settings patch must be a JSON object"));
        }
        let mut doc = serde_json::to_value(self.get())?;
        merge_patch(&mut doc, &patch);
        let mut next: Settings = serde_json::from_value(doc)
            .map_err(|e| NoirError::invalid(format!("invalid settings value: {e}")))?;
        next.sanitize();
        self.persist(&next).await?;
        *self.current.write().unwrap() = next.clone();
        let _ = self.tx.send(next.clone());
        Ok(next)
    }

    pub async fn reset(&self) -> Result<Settings> {
        let next = Settings::default();
        self.persist(&next).await?;
        *self.current.write().unwrap() = next.clone();
        let _ = self.tx.send(next.clone());
        Ok(next)
    }

    async fn persist(&self, s: &Settings) -> Result<()> {
        let json = serde_json::to_string(s)?;
        sqlx::query(
            "INSERT INTO app_settings(key, value, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(SETTINGS_KEY)
        .bind(json)
        .bind(now_secs())
        .execute(self.db.pool())
        .await?;
        Ok(())
    }

    /// Small key/value helper for non-user-facing state (e.g. "onboarded").
    pub async fn get_flag(db: &Db, key: &str) -> Result<Option<String>> {
        let row: Option<(String,)> = sqlx::query_as("SELECT value FROM app_settings WHERE key = ?")
            .bind(key)
            .fetch_optional(db.pool())
            .await?;
        Ok(row.map(|r| r.0))
    }

    pub async fn set_flag(db: &Db, key: &str, value: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO app_settings(key, value, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(key)
        .bind(value)
        .bind(now_secs())
        .execute(db.pool())
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_match_the_specification() {
        let s = Settings::default();
        assert_eq!(s.player.watched_threshold_percent, 90);
        assert_eq!(s.notifications.duration_ms, 4000);
        assert!(s.sync.update_new_episodes && s.sync.update_new_shows);
        assert!(!s.library.auto_import, "automatic import must be opt-in");
        assert!(
            !s.metadata.anime_episode_fallback,
            "TMDB fallback for anime must be opt-in"
        );
    }

    #[test]
    fn sanitize_clamps_out_of_range_values() {
        let mut s = Settings::default();
        s.player.watched_threshold_percent = 5;
        s.player.hardware_decoding = "rm -rf /".into();
        s.performance.metadata_concurrency = 200;
        s.appearance.theme = "neon".into();
        // "; drop" is not a language code: the whole token is discarded, the rest is normalised
        s.player.preferred_subtitle_languages = " ENG, ; drop,jpn ".into();
        s.sanitize();
        assert_eq!(s.player.watched_threshold_percent, 50);
        assert_eq!(s.player.hardware_decoding, "auto-safe");
        assert_eq!(s.performance.metadata_concurrency, 8);
        assert_eq!(s.appearance.theme, "noir");
        assert_eq!(s.player.preferred_subtitle_languages, "eng,jpn");
    }

    #[tokio::test]
    async fn settings_persist_across_reload_and_merge_partial_patches() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("noir.db")).await.unwrap();
        let store = SettingsStore::load(&db).await.unwrap();
        let rx = store.subscribe();

        let updated = store
            .update(json!({ "sync": { "updateNewEpisodes": false }, "player": { "watchedThresholdPercent": 75 } }))
            .await
            .unwrap();
        assert!(!updated.sync.update_new_episodes);
        assert!(
            updated.sync.update_new_shows,
            "untouched siblings keep their value"
        );
        assert_eq!(updated.player.watched_threshold_percent, 75);
        assert!(rx.has_changed().unwrap());

        let reloaded = SettingsStore::load(&db).await.unwrap();
        assert_eq!(reloaded.get(), updated);
    }

    #[tokio::test]
    async fn invalid_patches_are_rejected_without_changing_state() {
        let db = Db::open_in_memory().await.unwrap();
        let store = SettingsStore::load(&db).await.unwrap();
        assert!(store
            .update(json!({ "sync": { "updateNewEpisodes": "yes" } }))
            .await
            .is_err());
        assert!(store.update(json!([1, 2])).await.is_err());
        assert_eq!(store.get(), Settings::default());
    }

    #[test]
    fn discord_is_off_and_not_consented_to_by_default() {
        let d = Settings::default().discord;
        assert!(!d.enabled, "Rich Presence must be opt-in");
        assert!(!d.consent_given, "consent must be given, not assumed");
        assert!(
            d.show_activity,
            "once on, it names what is watched unless the person says otherwise"
        );
    }

    #[test]
    fn discord_cannot_be_on_without_consent() {
        let mut s = Settings::default();
        s.discord.enabled = true;
        s.sanitize();
        assert!(!s.discord.enabled, "on without consent is not a state");
        s.discord.consent_given = true;
        s.discord.enabled = true;
        s.sanitize();
        assert!(s.discord.enabled, "with consent it stays on");
        s.discord.consent_given = false;
        s.sanitize();
        assert!(
            !s.discord.enabled,
            "taking the consent back switches it off"
        );
    }

    #[test]
    fn settings_saved_before_discord_existed_read_with_it_off() {
        let old = json!({ "player": { "volume": 80 }, "logging": { "level": "debug" } });
        let mut s: Settings = serde_json::from_value(old).unwrap();
        s.sanitize();
        assert_eq!(s.discord, DiscordSettings::default());
        assert_eq!(s.player.volume, 80);
    }

    #[tokio::test]
    async fn a_patch_cannot_turn_discord_on_by_itself_but_can_with_the_consent() {
        let db = Db::open_in_memory().await.unwrap();
        let store = SettingsStore::load(&db).await.unwrap();
        let s = store
            .update(json!({ "discord": { "enabled": true } }))
            .await
            .unwrap();
        assert!(!s.discord.enabled && !s.discord.consent_given);
        let s = store
            .update(json!({ "discord": { "enabled": true, "consentGiven": true } }))
            .await
            .unwrap();
        assert!(s.discord.enabled && s.discord.consent_given);
        // it is kept, and read back, across a restart
        let again = SettingsStore::load(&db).await.unwrap().get();
        assert!(
            again.discord.enabled && again.discord.consent_given && again.discord.show_activity
        );
        // withdrawing the consent switches it off in the same step
        let s = store
            .update(json!({ "discord": { "consentGiven": false } }))
            .await
            .unwrap();
        assert!(!s.discord.enabled && !s.discord.consent_given);
        // and a reset puts everything back, consent included
        store.update(json!({ "discord": { "consentGiven": true, "enabled": true, "showActivity": false } })).await.unwrap();
        assert_eq!(
            store.reset().await.unwrap().discord,
            DiscordSettings::default()
        );
    }

    #[test]
    fn the_appearance_lists_are_the_ones_in_the_shared_fixture() {
        let f: Value =
            serde_json::from_str(include_str!("../../../../tests/fixtures/appearance.json"))
                .unwrap();
        let names = |key: &str| -> Vec<String> {
            f[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(names("themes"), THEMES);
        assert_eq!(names("accents"), ACCENTS);
        let d = AppearanceSettings::default();
        assert_eq!(f["defaults"]["theme"], d.theme.as_str());
        assert_eq!(f["defaults"]["accent"], d.accent.as_str());
        assert_eq!(f["defaults"]["customAccent"], d.custom_accent.as_str());
        assert_eq!(
            f["defaults"]["customBackground"],
            d.custom_background.as_str()
        );
    }

    #[test]
    fn every_theme_and_accent_on_offer_is_kept_and_unknown_ones_are_not() {
        for theme in THEMES {
            for accent in ACCENTS {
                let mut s = Settings::default();
                s.appearance.theme = (*theme).into();
                s.appearance.accent = (*accent).into();
                s.sanitize();
                assert_eq!(
                    (s.appearance.theme.as_str(), s.appearance.accent.as_str()),
                    (*theme, *accent)
                );
            }
        }
        let mut s = Settings::default();
        s.appearance.theme = "neon".into();
        s.appearance.accent = "chartreuse".into();
        s.sanitize();
        assert_eq!(
            (s.appearance.theme.as_str(), s.appearance.accent.as_str()),
            ("noir", "violet")
        );
    }

    #[test]
    fn custom_colours_are_kept_in_one_spelling_or_put_back() {
        assert_eq!(normalize_hex("#7C3AED").as_deref(), Some("#7c3aed"));
        assert_eq!(normalize_hex("  #abc ").as_deref(), Some("#aabbcc"));
        for bad in [
            "",
            "7c3aed",
            "#7c3ae",
            "#7c3aedaa",
            "#ggg",
            "rgb(1,2,3)",
            "#12345g",
            "red",
        ] {
            assert_eq!(normalize_hex(bad), None, "{bad:?}");
        }
        let mut s = Settings::default();
        s.appearance.custom_accent = "#E11D48".into();
        s.appearance.custom_background = "javascript:alert(1)".into();
        s.sanitize();
        assert_eq!(s.appearance.custom_accent, "#e11d48");
        assert_eq!(s.appearance.custom_background, DEFAULT_CUSTOM_BACKGROUND);
    }

    #[test]
    fn screenshots_default_to_png_and_ctrl_shift_s() {
        let d = Settings::default().screenshot;
        assert_eq!(d.shortcut, "Ctrl+Shift+S");
        assert_eq!(d.format, "png");
        assert!(d.last_directory.is_empty());
    }

    #[test]
    fn a_screenshot_shortcut_that_cannot_be_used_is_replaced_by_the_default() {
        for bad in [
            "",
            "S",
            "Ctrl+W",
            "Meta+S",
            "F5",
            "Shift+ArrowLeft",
            "Ctrl+Shift+Banana",
        ] {
            let mut s = Settings::default();
            s.screenshot.shortcut = bad.into();
            s.sanitize();
            assert_eq!(s.screenshot.shortcut, "Ctrl+Shift+S", "{bad:?}");
        }
        // a usable one is kept, in the canonical spelling
        let mut s = Settings::default();
        s.screenshot.shortcut = "shift+ctrl+k".into();
        s.sanitize();
        assert_eq!(s.screenshot.shortcut, "Ctrl+Shift+K");
    }

    #[test]
    fn screenshot_format_and_folder_are_checked() {
        let mut s = Settings::default();
        s.screenshot.format = "bmp".into();
        s.screenshot.last_directory = "bad\0dir".into();
        s.sanitize();
        assert_eq!(s.screenshot.format, "png");
        assert_eq!(s.screenshot.last_directory, "");
        s.screenshot.format = "jpg".into();
        s.screenshot.last_directory = "  /home/me/Pictures  ".into();
        s.sanitize();
        assert_eq!(s.screenshot.format, "jpg");
        assert_eq!(s.screenshot.last_directory, "/home/me/Pictures");
    }

    #[tokio::test]
    async fn the_shortcut_and_the_colours_are_kept_across_a_restart_and_a_reset_puts_them_back() {
        let db = Db::open_in_memory().await.unwrap();
        let store = SettingsStore::load(&db).await.unwrap();
        store
            .update(json!({
                "screenshot": { "shortcut": "alt+shift+p", "format": "jpg" },
                "appearance": { "theme": "custom", "accent": "custom", "customAccent": "#10B981", "customBackground": "#101820" }
            }))
            .await
            .unwrap();
        let again = SettingsStore::load(&db).await.unwrap().get();
        assert_eq!(again.screenshot.shortcut, "Alt+Shift+P");
        assert_eq!(again.screenshot.format, "jpg");
        assert_eq!(
            (
                again.appearance.theme.as_str(),
                again.appearance.accent.as_str(),
                again.appearance.custom_accent.as_str(),
                again.appearance.custom_background.as_str()
            ),
            ("custom", "custom", "#10b981", "#101820")
        );
        let reset = store.reset().await.unwrap();
        assert_eq!(reset.screenshot, ScreenshotSettings::default());
        assert_eq!(reset.appearance, AppearanceSettings::default());
    }

    #[test]
    fn settings_saved_before_screenshots_and_custom_colours_existed_read_with_the_defaults() {
        let old = json!({ "appearance": { "theme": "midnight", "accent": "rose", "animations": "full" } });
        let mut s: Settings = serde_json::from_value(old).unwrap();
        s.sanitize();
        assert_eq!(s.screenshot, ScreenshotSettings::default());
        assert_eq!(s.appearance.theme, "midnight");
        assert_eq!(s.appearance.accent, "rose");
        assert_eq!(s.appearance.custom_accent, DEFAULT_CUSTOM_ACCENT);
        assert_eq!(s.appearance.animations, Animations::Full);
    }

    #[tokio::test]
    async fn corrupt_stored_settings_fall_back_to_defaults() {
        let db = Db::open_in_memory().await.unwrap();
        SettingsStore::set_flag(&db, SETTINGS_KEY, "{not json")
            .await
            .unwrap();
        let store = SettingsStore::load(&db).await.unwrap();
        assert_eq!(store.get(), Settings::default());
    }
}
