pub mod paths;
pub mod secrets;
pub mod settings;
pub mod shortcut;

pub use paths::AppPaths;
pub use secrets::{
    CredentialKind, CredentialSource, CredentialStatus, SecretsStore, TmdbCredential,
};
pub use settings::{
    Animations, AnimeProvider, AppearanceSettings, DiscordSettings, LibrarySettings,
    LoggingSettings, MetadataSettings, NotificationSettings, PerformanceSettings, PlayerSettings,
    ScreenshotSettings, Settings, SettingsStore, SyncSettings, TitleLanguage,
};
pub use shortcut::normalize_shortcut;
