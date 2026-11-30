//! Games in the library.

use serde::{Deserialize, Serialize};

use crate::{GameId, Hash, SaveSpec, Timestamp};

/// What kind of game this is, which decides how it is launched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GameKind {
    /// A PC executable the user added.
    Native,
    /// A game run inside an emulator.
    Emulated {
        /// Emulator profile ID, such as `retroarch` or `dolphin`.
        emulator: String,
        /// How the emulator profile identifies this game: a ROM file name,
        /// game ID or title ID. The ROM's location is per device, on
        /// [`crate::Install::rom`].
        game_key: String,
    },
    /// An app installed from a catalog entry or a repo URL.
    CatalogApp {
        /// The catalog entry's ID.
        entry: String,
    },
}

/// A reference to an uploaded image, addressed by the BLAKE3 hash of its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArtworkRef(pub Hash);

/// A game in the user's library, independent of where it is installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    /// This game's ID.
    pub id: GameId,
    /// Display title.
    pub title: String,
    /// How the game is launched.
    pub kind: GameKind,
    /// Where its saves live. `None` until detection or the user sets one.
    pub save_spec: Option<SaveSpec>,
    /// Cover image (600×900), if the user added one.
    pub cover: Option<ArtworkRef>,
    /// When the game was added to the library.
    pub created_at: Timestamp,
}
