//! Retention: deciding which old versions and recovery folders to remove.
//!
//! Versions: keep the latest version, every pinned version, the newest
//! `keep_last` versions, and the newest version of each day (UTC) for the
//! last `keep_daily_days` days. Everything else is deleted, then blobs no
//! version refers to are removed.
//!
//! Recovery folders (per game): keep a folder if it is among the newest
//! `keep_last`, or younger than `max_age_days`. A game's newest recovery
//! folder is always kept. Folders whose `recovery.json` cannot be read are
//! never removed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use firekeeper_core::{Error, GameId, SaveVersion, StorageBackend, Timestamp, VersionId};

use crate::restore::read_recovery;

const NANOS_PER_DAY: i128 = 86_400 * 1_000_000_000;

/// How many versions to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetentionPolicy {
    /// Always keep this many of the newest versions.
    pub keep_last: usize,
    /// Also keep the newest version of each day for this many days.
    pub keep_daily_days: u32,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            keep_last: 20,
            keep_daily_days: 30,
        }
    }
}

/// Which versions `policy` removes. `versions` is newest first, as
/// [`StorageBackend::list_versions`] returns them. The result is in the same
/// order.
pub fn versions_to_delete(
    versions: &[SaveVersion],
    policy: &RetentionPolicy,
    now: Timestamp,
) -> Vec<VersionId> {
    let today = day(now);
    let oldest_kept_day = today - i128::from(policy.keep_daily_days) + 1;
    let mut days_seen = HashSet::new();
    let mut out = Vec::new();
    for (i, version) in versions.iter().enumerate() {
        let version_day = day(version.created_at);
        // The first version seen for a day is that day's newest.
        let newest_of_its_day = days_seen.insert(version_day);
        let keep = i == 0
            || version.pinned
            || i < policy.keep_last
            || (policy.keep_daily_days > 0 && newest_of_its_day && version_day >= oldest_kept_day);
        if !keep {
            out.push(version.id);
        }
    }
    out
}

fn day(t: Timestamp) -> i128 {
    t.unix_nanos().div_euclid(NANOS_PER_DAY)
}

/// What [`prune_versions`] did, or would do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// Versions deleted (or that would be).
    pub deleted: Vec<VersionId>,
    /// Versions that could not be deleted because the backend refused (for
    /// example pinned in the meantime).
    pub refused: Vec<VersionId>,
    /// Blobs removed. Always 0 in a dry run.
    pub blobs_removed: u64,
}

/// Applies `policy` to one game, then removes unreferenced blobs. A dry run
/// only reports.
pub async fn prune_versions(
    storage: &dyn StorageBackend,
    game: GameId,
    policy: &RetentionPolicy,
    now: Timestamp,
    dry_run: bool,
) -> firekeeper_core::Result<PruneReport> {
    let versions = storage.list_versions(game).await?;
    let mut report = PruneReport::default();
    for id in versions_to_delete(&versions, policy, now) {
        if dry_run {
            report.deleted.push(id);
            continue;
        }
        match storage.delete_version(game, id).await {
            Ok(()) => report.deleted.push(id),
            Err(Error::NotAllowed(_) | Error::NotFound(_)) => report.refused.push(id),
            Err(err) => return Err(err),
        }
    }
    if !dry_run {
        report.blobs_removed = storage.remove_unreferenced_blobs().await?;
    }
    Ok(report)
}

/// How many recovery folders to keep per game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryPolicy {
    /// Keep this many of the newest folders.
    pub keep_last: usize,
    /// Keep every folder younger than this many days.
    pub max_age_days: u32,
}

impl Default for RecoveryPolicy {
    fn default() -> Self {
        Self {
            keep_last: 10,
            max_age_days: 30,
        }
    }
}

/// Which recovery folders `policy` removes. `folders` is (path, creation
/// time) in any order.
pub fn recoveries_to_delete(
    folders: &[(PathBuf, Timestamp)],
    policy: &RecoveryPolicy,
    now: Timestamp,
) -> Vec<PathBuf> {
    let mut sorted: Vec<&(PathBuf, Timestamp)> = folders.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    let max_age = i128::from(policy.max_age_days) * NANOS_PER_DAY;
    sorted
        .into_iter()
        .enumerate()
        .filter(|(i, (_, created))| {
            let young = now.unix_nanos() - created.unix_nanos() < max_age;
            let keep = *i == 0 || *i < policy.keep_last || young;
            !keep
        })
        .map(|(_, (path, _))| path.clone())
        .collect()
}

/// What [`prune_recoveries`] did, or would do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryPruneReport {
    /// Folders removed (or that would be).
    pub removed: Vec<PathBuf>,
    /// Folders left alone because their `recovery.json` could not be read.
    pub unreadable: Vec<PathBuf>,
}

/// Applies `policy` to one game's recovery folders under `recovery_root`. A
/// dry run only reports.
pub async fn prune_recoveries(
    recovery_root: &Path,
    game: GameId,
    policy: &RecoveryPolicy,
    now: Timestamp,
    dry_run: bool,
) -> std::io::Result<RecoveryPruneReport> {
    let game_dir = recovery_root.join(game.to_string());
    let mut report = RecoveryPruneReport::default();
    let mut entries = match tokio::fs::read_dir(&game_dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(err) => return Err(err),
    };
    let mut folders = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if !entry.file_type().await?.is_dir() {
            continue;
        }
        match read_recovery(&path).await {
            Ok(info) if info.game == game => folders.push((path, info.created_at)),
            _ => report.unreadable.push(path),
        }
    }
    report.unreadable.sort();
    for path in recoveries_to_delete(&folders, policy, now) {
        if !dry_run {
            tokio::fs::remove_dir_all(&path).await?;
        }
        report.removed.push(path);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use firekeeper_core::DeviceId;

    const DAY: i128 = NANOS_PER_DAY;
    const HOUR: i128 = DAY / 24;

    /// Midday on day 20 000 (in 2024).
    fn now() -> Timestamp {
        Timestamp::from_unix_nanos(20_000 * DAY + 12 * HOUR).unwrap()
    }

    fn at(offset: i128) -> Timestamp {
        Timestamp::from_unix_nanos(now().unix_nanos() + offset).unwrap()
    }

    /// Versions created at these offsets from now, newest first.
    fn versions(offsets: &[i128]) -> Vec<SaveVersion> {
        let game = GameId::generate();
        offsets
            .iter()
            .map(|offset| SaveVersion {
                id: VersionId::generate(),
                game,
                device: DeviceId::generate(),
                parent: None,
                manifest: vec![],
                size: 0,
                created_at: at(*offset),
                pinned: false,
            })
            .collect()
    }

    fn deleted_indexes(list: &[SaveVersion], policy: RetentionPolicy) -> Vec<usize> {
        let gone = versions_to_delete(list, &policy, now());
        list.iter()
            .enumerate()
            .filter(|(_, v)| gone.contains(&v.id))
            .map(|(i, _)| i)
            .collect()
    }

    #[test]
    fn keeps_the_newest_n() {
        let list = versions(&[0, -HOUR, -2 * HOUR, -3 * HOUR, -4 * HOUR]);
        let policy = RetentionPolicy {
            keep_last: 2,
            keep_daily_days: 0,
        };
        assert_eq!(deleted_indexes(&list, policy), [2, 3, 4]);
    }

    #[test]
    fn keeps_one_per_day_within_the_window() {
        // Today: three versions. Yesterday: two. Five days ago: one.
        let list = versions(&[0, -HOUR, -2 * HOUR, -DAY, -DAY - HOUR, -5 * DAY]);
        let three_days = RetentionPolicy {
            keep_last: 1,
            keep_daily_days: 3,
        };
        // Kept: 0 (latest, also today's newest) and 3 (yesterday's newest).
        // Five days ago is outside a three-day window.
        assert_eq!(deleted_indexes(&list, three_days), [1, 2, 4, 5]);

        let week = RetentionPolicy {
            keep_last: 1,
            keep_daily_days: 7,
        };
        assert_eq!(deleted_indexes(&list, week), [1, 2, 4]);
    }

    #[test]
    fn never_deletes_pinned_versions_or_the_latest() {
        let mut list = versions(&[-10 * DAY, -20 * DAY, -30 * DAY]);
        list[2].pinned = true;
        let strict = RetentionPolicy {
            keep_last: 0,
            keep_daily_days: 0,
        };
        assert_eq!(deleted_indexes(&list, strict), [1]);
    }

    #[test]
    fn an_empty_history_deletes_nothing() {
        assert!(versions_to_delete(&[], &RetentionPolicy::default(), now()).is_empty());
    }

    fn folders(offsets: &[i128]) -> Vec<(PathBuf, Timestamp)> {
        offsets
            .iter()
            .enumerate()
            .map(|(i, offset)| (PathBuf::from(format!("r{i}")), at(*offset)))
            .collect()
    }

    #[test]
    fn recovery_folders_are_kept_if_recent_or_among_the_newest() {
        // Newest first: 1 day, 2 days, 40 days, 50 days, 60 days old.
        let list = folders(&[-DAY, -2 * DAY, -40 * DAY, -50 * DAY, -60 * DAY]);
        let policy = RecoveryPolicy {
            keep_last: 3,
            max_age_days: 30,
        };
        let gone = recoveries_to_delete(&list, &policy, now());
        assert_eq!(gone, [PathBuf::from("r3"), PathBuf::from("r4")]);

        // Young folders are kept beyond keep_last.
        let young = folders(&[-HOUR, -2 * HOUR, -3 * HOUR]);
        let one = RecoveryPolicy {
            keep_last: 1,
            max_age_days: 30,
        };
        assert!(recoveries_to_delete(&young, &one, now()).is_empty());
    }

    #[test]
    fn the_newest_recovery_folder_is_always_kept() {
        let list = folders(&[-100 * DAY, -200 * DAY]);
        let none = RecoveryPolicy {
            keep_last: 0,
            max_age_days: 0,
        };
        assert_eq!(
            recoveries_to_delete(&list, &none, now()),
            [PathBuf::from("r1")]
        );
    }
}
