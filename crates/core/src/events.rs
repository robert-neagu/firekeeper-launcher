//! The event bus modules use to talk to each other and to the UI.

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::{DeviceId, GameExit, GameId, VersionId};

/// How a sync attempt ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SyncResult {
    /// Local saves already matched the head.
    UpToDate,
    /// A new version was uploaded and committed.
    Uploaded {
        /// The new head.
        version: VersionId,
    },
    /// A version was restored to this device.
    Restored {
        /// The restored version.
        version: VersionId,
    },
    /// Both sides changed. Nothing was overwritten; the user must choose.
    Conflict {
        /// The current head on the storage backend.
        head: VersionId,
    },
    /// The sync failed.
    Failed {
        /// A message for the user.
        message: String,
    },
}

/// Something that happened, broadcast to every subscriber.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// A game was started on a device.
    GameStarted {
        /// The game.
        game: GameId,
        /// The device it runs on.
        device: DeviceId,
    },
    /// A game's whole process tree exited.
    GameExited {
        /// The game.
        game: GameId,
        /// How it ended.
        exit: GameExit,
    },
    /// A game's save files changed on disk.
    SaveChanged {
        /// The game.
        game: GameId,
    },
    /// A sync attempt finished.
    SyncFinished {
        /// The game.
        game: GameId,
        /// How it ended.
        result: SyncResult,
    },
}

/// Receives events from an [`EventBus`].
///
/// A receiver that falls more than the bus capacity behind gets
/// [`broadcast::error::RecvError::Lagged`] and skips the oldest events.
pub type EventReceiver = broadcast::Receiver<Event>;

/// A broadcast channel of [`Event`]s. Cloning it gives another handle to the
/// same bus.
#[derive(Debug, Clone)]
pub struct EventBus {
    sender: broadcast::Sender<Event>,
}

impl EventBus {
    /// Default number of events buffered per subscriber.
    pub const DEFAULT_CAPACITY: usize = 256;

    /// A bus that buffers [`Self::DEFAULT_CAPACITY`] events per subscriber.
    pub fn new() -> Self {
        Self::with_capacity(Self::DEFAULT_CAPACITY)
    }

    /// A bus that buffers `capacity` events per subscriber (at least one).
    pub fn with_capacity(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity.max(1));
        Self { sender }
    }

    /// Sends an event to every current subscriber. Events published while
    /// nobody is subscribed are dropped.
    pub fn publish(&self, event: Event) {
        // An error only means there are no subscribers right now.
        let _ = self.sender.send(event);
    }

    /// Starts receiving every event published from now on.
    pub fn subscribe(&self) -> EventReceiver {
        self.sender.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}
