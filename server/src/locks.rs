//! Soft locks: which device is playing a game right now.
//!
//! A device takes a game's lock when it starts the game and releases it
//! when the game exits. Taking a lock always succeeds; if another device
//! held it, the answer names that device so the client can warn the user.
//! It never blocks, because the other device may have crashed while holding
//! the lock. A lock not released within [`LOCK_TTL`] is treated as stale.
//!
//! Locks are kept in memory: a restart forgets them, which only means one
//! warning fewer.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use firekeeper_core::{DeviceId, GameId, Timestamp};

/// How long a lock counts without being released or taken again.
pub const LOCK_TTL: Duration = Duration::from_secs(12 * 60 * 60);

/// Who holds a lock, and since when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holder {
    /// The device playing.
    pub device: DeviceId,
    /// When it took the lock.
    pub since: Timestamp,
}

#[derive(Debug, Clone, Copy)]
struct Lock {
    holder: Holder,
    taken: Instant,
}

/// Every game's lock.
#[derive(Debug)]
pub struct Locks {
    ttl: Duration,
    games: Mutex<HashMap<GameId, Lock>>,
}

impl Default for Locks {
    fn default() -> Self {
        Self::new(LOCK_TTL)
    }
}

impl Locks {
    /// Locks that go stale after `ttl`.
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            games: Mutex::new(HashMap::new()),
        }
    }

    /// Gives `game`'s lock to `device`. Returns the other device that held
    /// it, if its lock was not stale.
    pub fn take(&self, game: GameId, device: DeviceId) -> Option<Holder> {
        let mut games = self.games.lock().unwrap_or_else(|e| e.into_inner());
        let previous = games.insert(
            game,
            Lock {
                holder: Holder {
                    device,
                    since: Timestamp::now(),
                },
                taken: Instant::now(),
            },
        );
        previous
            .filter(|lock| lock.holder.device != device && lock.taken.elapsed() < self.ttl)
            .map(|lock| lock.holder)
    }

    /// Releases `game`'s lock if `device` holds it. Returns whether it did.
    pub fn release(&self, game: GameId, device: DeviceId) -> bool {
        let mut games = self.games.lock().unwrap_or_else(|e| e.into_inner());
        match games.get(&game) {
            Some(lock) if lock.holder.device == device => {
                games.remove(&game);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_device_is_told_who_plays() {
        let locks = Locks::default();
        let (game, pc, deck) = (
            GameId::generate(),
            DeviceId::generate(),
            DeviceId::generate(),
        );
        assert_eq!(locks.take(game, pc), None);
        // Taking it again on the same device is not a warning.
        assert_eq!(locks.take(game, pc), None);
        let other = locks.take(game, deck).unwrap();
        assert_eq!(other.device, pc);
        // Only the holder releases it.
        assert!(!locks.release(game, pc));
        assert!(locks.release(game, deck));
        assert_eq!(locks.take(game, pc), None);
    }

    #[test]
    fn stale_locks_are_not_reported() {
        let locks = Locks::new(Duration::ZERO);
        let (game, pc, deck) = (
            GameId::generate(),
            DeviceId::generate(),
            DeviceId::generate(),
        );
        locks.take(game, pc);
        assert_eq!(locks.take(game, deck), None);
    }
}
