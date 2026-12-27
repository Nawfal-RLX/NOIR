//! The engine's outgoing event stream.
//!
//! Everything the UI has to react to without asking - scan progress, newly
//! found content, finished metadata work, connectivity changes, player state -
//! is published here. The desktop shell forwards the stream as Tauri events, the
//! dev server as server-sent events; neither knows what the payloads mean.

use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;

use crate::config::Settings;
use crate::discord::DiscordStatus;
use crate::metadata::Connectivity;
use crate::models::{DiscoveryEvent, PlayerEnded, PlayerSnapshot, ScanProgress, SyncProgress};

/// Something in the library changed; screens showing it should reload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryChange {
    /// The items concerned (empty = "anything may have changed").
    pub media_ids: Vec<i64>,
    /// `scan` | `import` | `metadata` | `watch` | `favorite` | `files` | `remove`
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataQueueStatus {
    /// Items waiting for automatic matching.
    pub pending: u32,
    /// Refreshes waiting for the provider to become reachable.
    pub queued_refreshes: u32,
    /// The background worker is busy right now.
    pub working: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    /// `info` | `warning` | `error`
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub enum Event {
    ScanProgress(ScanProgress),
    SyncProgress(SyncProgress),
    Discovery(DiscoveryEvent),
    DiscoveriesChanged { pending: u32 },
    LibraryChanged(LibraryChange),
    MetadataQueue(MetadataQueueStatus),
    Connectivity(Connectivity),
    PlayerState(Box<PlayerSnapshot>),
    PlayerEnded(PlayerEnded),
    SettingsChanged(Box<Settings>),
    Notice(Notice),
    Discord(DiscordStatus),
}

impl Event {
    /// The name the frontend listens for.
    pub fn name(&self) -> &'static str {
        match self {
            Event::ScanProgress(_) => "scan-progress",
            Event::SyncProgress(_) => "sync-progress",
            Event::Discovery(_) => "discovery",
            Event::DiscoveriesChanged { .. } => "discoveries-changed",
            Event::LibraryChanged(_) => "library-changed",
            Event::MetadataQueue(_) => "metadata-queue",
            Event::Connectivity(_) => "connectivity",
            Event::PlayerState(_) => "player-state",
            Event::PlayerEnded(_) => "player-ended",
            Event::SettingsChanged(_) => "settings-changed",
            Event::Notice(_) => "notice",
            Event::Discord(_) => "discord-status",
        }
    }

    pub fn payload(&self) -> Value {
        let value = match self {
            Event::ScanProgress(p) => serde_json::to_value(p),
            Event::SyncProgress(p) => serde_json::to_value(p),
            Event::Discovery(d) => serde_json::to_value(d),
            Event::DiscoveriesChanged { pending } => Ok(serde_json::json!({ "pending": pending })),
            Event::LibraryChanged(c) => serde_json::to_value(c),
            Event::MetadataQueue(q) => serde_json::to_value(q),
            Event::Connectivity(c) => serde_json::to_value(c),
            Event::PlayerState(s) => serde_json::to_value(s),
            Event::PlayerEnded(e) => serde_json::to_value(e),
            Event::SettingsChanged(s) => serde_json::to_value(s),
            Event::Notice(n) => serde_json::to_value(n),
            Event::Discord(d) => serde_json::to_value(d),
        };
        value.unwrap_or(Value::Null)
    }

    /// High-frequency events that may be dropped for a slow listener without harm
    /// (the next one supersedes them).
    pub fn is_progress(&self) -> bool {
        matches!(
            self,
            Event::ScanProgress(_) | Event::SyncProgress(_) | Event::PlayerState(_)
        )
    }
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Arc<Event>>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self { tx }
    }

    /// Publishes an event. Having no listener is normal (headless runs, tests).
    pub fn emit(&self, event: Event) {
        let _ = self.tx.send(Arc::new(event));
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Event>> {
        self.tx.subscribe()
    }

    pub fn notice(&self, level: &str, message: impl Into<String>) {
        self.emit(Event::Notice(Notice {
            level: level.to_string(),
            message: message.into(),
        }));
    }

    pub fn library_changed(&self, media_ids: Vec<i64>, reason: &str) {
        self.emit(Event::LibraryChanged(LibraryChange {
            media_ids,
            reason: reason.to_string(),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn events_reach_every_subscriber_with_stable_names_and_payloads() {
        let bus = EventBus::new();
        let mut a = bus.subscribe();
        let mut b = bus.subscribe();
        bus.emit(Event::DiscoveriesChanged { pending: 3 });
        bus.library_changed(vec![1, 2], "scan");
        for rx in [&mut a, &mut b] {
            let e = rx.recv().await.unwrap();
            assert_eq!(e.name(), "discoveries-changed");
            assert_eq!(e.payload(), serde_json::json!({"pending": 3}));
            let e = rx.recv().await.unwrap();
            assert_eq!(e.name(), "library-changed");
            assert_eq!(
                e.payload(),
                serde_json::json!({"mediaIds": [1, 2], "reason": "scan"})
            );
        }
    }

    #[test]
    fn emitting_without_listeners_is_fine() {
        let bus = EventBus::new();
        bus.notice("info", "nobody is listening");
    }

    #[test]
    fn every_event_has_a_distinct_name() {
        let names = [
            Event::DiscoveriesChanged { pending: 0 }.name(),
            Event::LibraryChanged(LibraryChange {
                media_ids: vec![],
                reason: String::new(),
            })
            .name(),
            Event::MetadataQueue(MetadataQueueStatus {
                pending: 0,
                queued_refreshes: 0,
                working: false,
            })
            .name(),
            Event::Notice(Notice {
                level: "info".into(),
                message: String::new(),
            })
            .name(),
            Event::SettingsChanged(Box::default()).name(),
            Event::PlayerState(Box::default()).name(),
            Event::Discord(DiscordStatus::default()).name(),
        ];
        let set: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(set.len(), names.len());
    }
}
