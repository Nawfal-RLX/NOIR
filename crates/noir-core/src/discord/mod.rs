//! Discord Rich Presence: NOIR on the person's Discord profile, if they ask for it.
//!
//! # What this is
//!
//! The Discord desktop app listens on a local socket (a Unix socket called `discord-ipc-0` … `-9`, or a
//! named pipe of that name on Windows). A program that connects, says which Discord application it is, and
//! sends `SET_ACTIVITY` frames gets a card on the person's profile ("Watching NOIR", the series, the
//! episode, a picture, a time bar). That is all this module does. It talks to the Discord app **on the same
//! computer**: NOIR does not sign in to Discord, holds no token, has no secret, and opens no connection to
//! any server.
//!
//! # What the person controls
//!
//! * Off by default. Nothing is connected to, nothing is looked for, until the person has said yes in the
//!   dialog that explains what is shared (`discord.consentGiven`) and switched it on (`discord.enabled`).
//!   [`crate::config::Settings::sanitize`] makes "on without consent" impossible, however the setting got
//!   there.
//! * `discord.showActivity` decides whether the title is named. Off, the profile says only "A private
//!   screening": no title, no episode, no picture, no times.
//! * Switching it off, withdrawing consent, or closing NOIR clears the card from the profile.
//!
//! # What is shared, and what never is
//!
//! Shared (when on): the name and logo of the application; while the library is open, that it is; and with
//! `showActivity`, for what is playing: the title, the season and episode and the episode's name (or, for a
//! film, its year), how far in it is and how long it is, and **the public address of one picture of it**
//! (the episode's still or the poster, as the metadata providers published them). NOIR does not send the
//! picture: it names its address, and Discord's servers fetch it from the provider, as they would for any
//! program. Never: file names or folder paths, the library, the watch history, the person's Discord
//! account (NOIR never learns more than the user name Discord greets it with, shown in Settings and kept
//! only in memory), or anything over the internet *by NOIR*.
//!
//! The logo is the asset `noir_logo` of the Discord application below. No link, no button.
//!
//! # Safety net
//!
//! The card uses fields (the "Watching" type, an address as a picture) that Discord documents but that
//! this module could only test against a stand-in. If Discord answers a change with an error, the card
//! falls back, for the rest of that connection, to the plain one NOIR has always sent
//! ([`Look::Plain`]), and the change is sent again at once. Nothing else is ever sent twice.
//!
//! # What has been checked, and what has not
//!
//! The protocol is written from Discord's documented IPC framing and checked against **fake Discord
//! servers** that live in the tests (a Unix-socket one, and a named-pipe one run under Wine). It has never
//! been run against a real Discord client, and what it shows there is for the person to see.

mod activity;
mod protocol;
mod service;
mod transport;

#[cfg(test)]
mod fake;
#[cfg(test)]
mod tests;

use serde::Serialize;

pub use activity::{activity_json, presence_of, Kind, Look, Phase, Pictures, Presence};
pub use protocol::{Frame, MAX_FRAME_BYTES, OP_CLOSE, OP_FRAME, OP_HANDSHAKE, OP_PING, OP_PONG};
pub use service::{DiscordConfig, DiscordOptions, DiscordService, Timing};
pub use transport::Endpoints;

/// The Discord application NOIR is registered as (the Application ID of the developer portal).
/// It is an identifier, not a credential: every program that shows Rich Presence ships its own.
pub const APPLICATION_ID: &str = "1574315785575202906";

/// The logo: the asset key of the picture uploaded to that application. It is the big picture of the card
/// while the library is open, and the small one in the corner of the picture of what is playing.
pub const LOGO_KEY: &str = "noir_logo";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum DiscordState {
    /// Off (or not yet allowed): nothing is connected and nothing is looked for.
    #[default]
    Disabled,
    /// On, but Discord is not there (not running, or not reachable); NOIR keeps looking.
    Waiting,
    Connecting,
    Connected,
    /// Something went wrong that looking again will not mend by itself (Discord refused, or the other end
    /// is not speaking Discord's protocol). It is retried slowly all the same.
    Error,
}

/// What is on the profile right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Shown {
    #[default]
    None,
    /// "Exploring the NOIR universe": the library is open and nothing is playing.
    Browsing,
    /// "A private screening": something is playing and the person keeps its name to themselves.
    Generic,
    /// The title, the episode, the picture and the bar.
    Watching,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiscordStatus {
    pub state: DiscordState,
    /// A sentence for the person: why NOIR is waiting, or what went wrong. Never raw protocol text.
    pub detail: Option<String>,
    /// The user name Discord greeted NOIR with. Shown in Settings; never stored, never logged.
    pub user: Option<String>,
    pub shown: Shown,
}
