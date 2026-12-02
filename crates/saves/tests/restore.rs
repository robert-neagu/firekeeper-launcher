//! Restore, undo, dry runs, rollback and every refusal.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use firekeeper_core::testing::{FakeStorage, blob_from_bytes, hash_of};
use firekeeper_core::{
    BlobStream, CommitOutcome, DeviceId, FileEntry, GameId, Hash, PathContext, PathTemplate,
    RelPath, SaveSource, SaveSpec, SaveVersion, StorageBackend, Timestamp, VersionId,
};
use firekeeper_saves::restore::{
    FileAction, Problem, RestoreError, RestoreOptions, UndoOptions, plan_restore, read_recovery,
    restore, undo_restore,
};
use firekeeper_saves::snapshot::{ScanOptions, SkipReason, scan};

struct Env {
    _dir: tempfile::TempDir,
    home: PathBuf,
    recovery: PathBuf,
    ctx: PathContext,
    spec: SaveSpec,
    storage: FakeStorage,
    game: GameId,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(home.join("saves")).unwrap();
        Self {
            recovery: dir.path().join("recovery"),
            ctx: PathContext::new().with("home", &home),
            spec: SaveSpec {
                source: SaveSource::Manual,
                paths: vec![PathTemplate::new("<home>/saves")],
                include: vec![],
                exclude: vec![],
                registry: vec![],
            },
            storage: FakeStorage::new(),
            game: GameId::generate(),
            home,
            _dir: dir,
        }
    }

    fn saves(&self) -> PathBuf {
        self.home.join("saves")
    }

    /// Replaces the save folder's contents with `files`.
    fn set_files(&self, files: &[(&str, &str)]) {
        let _ = fs::remove_dir_all(self.saves());
        fs::create_dir_all(self.saves()).unwrap();
        for (name, contents) in files {
            let path = self.saves().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
    }

    /// Every file under the save folder: relative path → contents.
    fn files(&self) -> BTreeMap<String, String> {
        fn walk(dir: &Path, base: &Path, out: &mut BTreeMap<String, String>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, base, out);
                } else {
                    let rel = path.strip_prefix(base).unwrap();
                    let rel = rel
                        .components()
                        .map(|c| c.as_os_str().to_str().unwrap())
                        .collect::<Vec<_>>()
                        .join("/");
                    out.insert(rel, fs::read_to_string(&path).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.saves(), &self.saves(), &mut out);
        out
    }

    /// Scans the save folder, uploads it and commits it as a new version.
    async fn commit_current(&self, parent: Option<VersionId>) -> SaveVersion {
        let report = scan(&self.spec, &self.ctx, &ScanOptions::default()).unwrap();
        for (entry, disk) in report.snapshot.files.iter().zip(&report.disk_paths) {
            let bytes = fs::read(disk).unwrap();
            self.storage
                .put_blob(entry.hash, blob_from_bytes(bytes))
                .await
                .unwrap();
        }
        let version = SaveVersion {
            id: VersionId::generate(),
            game: self.game,
            device: DeviceId::generate(),
            parent,
            size: report.snapshot.total_size,
            manifest: report.snapshot.files,
            created_at: Timestamp::now(),
            pinned: false,
        };
        assert_eq!(
            self.storage.commit(version.clone()).await.unwrap(),
            CommitOutcome::Committed
        );
        version
    }

    fn options(&self) -> RestoreOptions {
        RestoreOptions {
            remove_extra_files: true,
            windows_names: false,
        }
    }
}

fn map(files: &[(&str, &str)]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// Names of leftover temporary files anywhere under `dir`.
fn temp_files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                out.extend(temp_files(&path));
            } else if path.to_string_lossy().contains(".firekeeper-") {
                out.push(path.to_string_lossy().into_owned());
            }
        }
    }
    out
}

const STATE_A: &[(&str, &str)] = &[("a.sav", "slot a v1"), ("sub/b.sav", "slot b v1")];
const STATE_B: &[(&str, &str)] = &[("a.sav", "slot a v2, played more"), ("c.sav", "new slot")];

#[tokio::test]
async fn restore_makes_the_folder_match_the_version() {
    let env = Env::new();
    env.set_files(STATE_A);
    let version = env.commit_current(None).await;
    env.set_files(STATE_B);

    let plan = plan_restore(&version, &env.spec, &env.ctx, &env.options()).unwrap();
    let actions: Vec<_> = plan
        .files
        .iter()
        .map(|f| (f.entry.path.as_str().to_owned(), f.action))
        .collect();
    assert_eq!(
        actions,
        [
            ("a.sav".to_owned(), FileAction::Overwrite),
            ("sub/b.sav".to_owned(), FileAction::Create)
        ]
    );
    assert_eq!(plan.removals, [env.saves().join("c.sav")]);
    // Planning is the dry run: nothing changed.
    assert_eq!(env.files(), map(STATE_B));

    let report = restore(&plan, &env.storage, &env.recovery).await.unwrap();
    assert_eq!(env.files(), map(STATE_A));
    assert_eq!((report.written, report.removed), (2, 1));
    assert!(report.recovery.unwrap().join("recovery.json").is_file());
    assert!(temp_files(&env.home).is_empty());
}

#[tokio::test]
async fn undo_puts_back_exactly_what_was_there_and_can_itself_be_undone() {
    let env = Env::new();
    env.set_files(STATE_A);
    let version = env.commit_current(None).await;
    env.set_files(STATE_B);

    let plan = plan_restore(&version, &env.spec, &env.ctx, &env.options()).unwrap();
    let first = restore(&plan, &env.storage, &env.recovery).await.unwrap();
    assert_eq!(env.files(), map(STATE_A));

    let recovery_dir = first.recovery.unwrap();
    let info = read_recovery(&recovery_dir).await.unwrap();
    assert_eq!(info.game, env.game);
    assert_eq!(
        info.restores,
        [env.saves().join("a.sav"), env.saves().join("c.sav")]
    );
    assert_eq!(info.removes, [env.saves().join("sub").join("b.sav")]);
    assert_eq!(info.version, Some(version.id));

    let undo = undo_restore(&recovery_dir, &env.recovery, &UndoOptions::default())
        .await
        .unwrap();
    assert_eq!(env.files(), map(STATE_B));

    // An undo's own recovery folder belongs to no version.
    let undo_info = read_recovery(undo.recovery.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(undo_info.version, None);

    undo_restore(
        &undo.recovery.unwrap(),
        &env.recovery,
        &UndoOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(env.files(), map(STATE_A));
    assert!(temp_files(&env.home).is_empty());
}

#[tokio::test]
async fn restoring_the_current_state_changes_nothing() {
    let env = Env::new();
    env.set_files(STATE_A);
    let version = env.commit_current(None).await;
    let plan = plan_restore(&version, &env.spec, &env.ctx, &env.options()).unwrap();
    assert!(plan.is_noop());
    let report = restore(&plan, &env.storage, &env.recovery).await.unwrap();
    assert_eq!(report.recovery, None);
    assert!(!env.recovery.exists());
}

#[tokio::test]
async fn extra_files_can_be_kept() {
    let env = Env::new();
    env.set_files(STATE_A);
    let version = env.commit_current(None).await;
    env.set_files(STATE_B);
    let keep = RestoreOptions {
        remove_extra_files: false,
        ..env.options()
    };
    let plan = plan_restore(&version, &env.spec, &env.ctx, &keep).unwrap();
    assert!(plan.removals.is_empty());
    restore(&plan, &env.storage, &env.recovery).await.unwrap();
    let mut expected = map(STATE_A);
    expected.insert("c.sav".into(), "new slot".into());
    assert_eq!(env.files(), expected);
}

#[tokio::test]
async fn something_appearing_in_the_way_after_planning_changes_nothing() {
    let env = Env::new();
    env.set_files(&[("a.sav", "a v1"), ("z.sav", "z v1")]);
    let version = env.commit_current(None).await;
    env.set_files(&[("a.sav", "a v2")]);
    let plan = plan_restore(&version, &env.spec, &env.ctx, &env.options()).unwrap();
    assert_eq!(plan.files[1].action, FileAction::Create);

    // After planning, something puts a folder where z.sav should go.
    fs::create_dir_all(env.saves().join("z.sav").join("blocker")).unwrap();

    let err = restore(&plan, &env.storage, &env.recovery)
        .await
        .unwrap_err();
    assert!(matches!(err, RestoreError::Io { .. }), "got {err:?}");
    assert_eq!(
        fs::read_to_string(env.saves().join("a.sav")).unwrap(),
        "a v2"
    );
    assert!(env.saves().join("z.sav").join("blocker").is_dir());
    // The half-made recovery folder was removed again.
    let game_dir = env.recovery.join(env.game.to_string());
    assert_eq!(fs::read_dir(game_dir).map(|d| d.count()).unwrap_or(0), 0);
    assert!(temp_files(&env.home).is_empty());
}

/// Fails partway through applying: the writes succeed, then removing an
/// extra file fails because its folder was made read-only after planning.
/// Unix only, because it relies on folder permissions; the rollback code
/// itself is not platform-specific.
#[cfg(unix)]
#[tokio::test]
async fn a_failure_partway_is_rolled_back() {
    use std::os::unix::fs::PermissionsExt;

    let env = Env::new();
    env.set_files(&[("a.sav", "a v1"), ("new.sav", "new v1")]);
    let version = env.commit_current(None).await;
    env.set_files(&[("a.sav", "a v2"), ("locked/extra.sav", "extra")]);
    let plan = plan_restore(&version, &env.spec, &env.ctx, &env.options()).unwrap();
    assert_eq!(
        plan.removals,
        [env.saves().join("locked").join("extra.sav")]
    );

    let locked = env.saves().join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    if fs::write(locked.join("probe"), "x").is_ok() {
        // Running as root: permissions are not enforced, so this cannot be
        // tested here.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }

    let result = restore(&plan, &env.storage, &env.recovery).await;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let err = result.unwrap_err();
    assert!(matches!(err, RestoreError::RolledBack(_)), "got {err:?}");

    // Both applied writes were put back: a.sav to its old contents, and the
    // created new.sav removed.
    assert_eq!(
        env.files(),
        map(&[("a.sav", "a v2"), ("locked/extra.sav", "extra")])
    );
    assert!(temp_files(&env.home).is_empty());
}

/// A backend that returns the wrong bytes for one blob.
struct CorruptStorage {
    inner: FakeStorage,
    corrupt: Hash,
}

#[async_trait]
impl StorageBackend for CorruptStorage {
    fn id(&self) -> &'static str {
        "corrupt"
    }
    async fn head(&self, game: GameId) -> firekeeper_core::Result<Option<SaveVersion>> {
        self.inner.head(game).await
    }
    async fn list_versions(&self, game: GameId) -> firekeeper_core::Result<Vec<SaveVersion>> {
        self.inner.list_versions(game).await
    }
    async fn missing_blobs(&self, hashes: &[Hash]) -> firekeeper_core::Result<Vec<Hash>> {
        self.inner.missing_blobs(hashes).await
    }
    async fn put_blob(&self, hash: Hash, data: BlobStream) -> firekeeper_core::Result<()> {
        self.inner.put_blob(hash, data).await
    }
    async fn get_blob(&self, hash: Hash) -> firekeeper_core::Result<BlobStream> {
        if hash == self.corrupt {
            return Ok(blob_from_bytes(*b"bit rot"));
        }
        self.inner.get_blob(hash).await
    }
    async fn commit(&self, v: SaveVersion) -> firekeeper_core::Result<CommitOutcome> {
        self.inner.commit(v).await
    }
    async fn set_pinned(&self, g: GameId, v: VersionId, p: bool) -> firekeeper_core::Result<()> {
        self.inner.set_pinned(g, v, p).await
    }
    async fn delete_version(&self, g: GameId, v: VersionId) -> firekeeper_core::Result<()> {
        self.inner.delete_version(g, v).await
    }
    async fn remove_unreferenced_blobs(&self) -> firekeeper_core::Result<u64> {
        self.inner.remove_unreferenced_blobs().await
    }
}

#[tokio::test]
async fn corrupt_downloads_change_nothing() {
    let env = Env::new();
    env.set_files(STATE_A);
    let version = env.commit_current(None).await;
    env.set_files(STATE_B);
    let plan = plan_restore(&version, &env.spec, &env.ctx, &env.options()).unwrap();

    let corrupt = CorruptStorage {
        inner: FakeStorage::new(),
        corrupt: hash_of(b"slot b v1"),
    };
    for (contents, _) in [("slot a v1", 0), ("slot b v1", 1)] {
        corrupt
            .put_blob(hash_of(contents.as_bytes()), blob_from_bytes(contents))
            .await
            .unwrap();
    }
    let err = restore(&plan, &corrupt, &env.recovery).await.unwrap_err();
    assert!(matches!(err, RestoreError::Corrupt { .. }), "got {err:?}");
    assert_eq!(env.files(), map(STATE_B));
    assert!(
        !env.saves().join("sub").exists(),
        "created folders are removed"
    );
    assert!(
        !env.recovery.exists(),
        "no recovery folder for a restore that never started"
    );
    assert!(temp_files(&env.home).is_empty());
}

#[tokio::test]
async fn missing_blobs_change_nothing() {
    let env = Env::new();
    env.set_files(STATE_A);
    let version = env.commit_current(None).await;
    env.set_files(STATE_B);
    let plan = plan_restore(&version, &env.spec, &env.ctx, &env.options()).unwrap();
    let empty = FakeStorage::new();
    let err = restore(&plan, &empty, &env.recovery).await.unwrap_err();
    assert!(matches!(err, RestoreError::Storage(_)), "got {err:?}");
    assert_eq!(env.files(), map(STATE_B));
}

/// A version with one file at `root`/`path`.
fn crafted(env: &Env, root: &str, path: &str) -> SaveVersion {
    SaveVersion {
        id: VersionId::generate(),
        game: env.game,
        device: DeviceId::generate(),
        parent: None,
        manifest: vec![FileEntry {
            root: PathTemplate::new(root),
            path: RelPath::new(path).unwrap(),
            size: 1,
            hash: hash_of(b"x"),
            mtime: Timestamp::now(),
        }],
        size: 1,
        created_at: Timestamp::now(),
        pinned: false,
    }
}

fn problems(result: Result<impl std::fmt::Debug, RestoreError>) -> Vec<Problem> {
    match result {
        Err(RestoreError::NeedsUser(problems)) => problems,
        other => panic!("expected NeedsUser, got {other:?}"),
    }
}

#[test]
fn files_outside_the_save_spec_are_refused() {
    let env = Env::new();
    let evil = crafted(&env, "<home>", ".bashrc");
    let found = problems(plan_restore(&evil, &env.spec, &env.ctx, &env.options()));
    assert_eq!(
        found,
        [Problem::OutsideSaveSpec {
            target: env.home.join(".bashrc")
        }]
    );
    assert!(!env.home.join(".bashrc").exists());
}

#[test]
fn excluded_files_are_outside_the_spec() {
    let mut env = Env::new();
    env.spec.exclude = vec![firekeeper_core::Glob::new("*.exe")];
    let v = crafted(&env, "<home>/saves", "payload.exe");
    assert!(matches!(
        problems(plan_restore(&v, &env.spec, &env.ctx, &env.options()))[0],
        Problem::OutsideSaveSpec { .. }
    ));
}

#[test]
fn roots_missing_on_this_device_are_refused() {
    let env = Env::new();
    let v = crafted(&env, "<winDocuments>/Game", "a.sav");
    assert!(matches!(
        problems(plan_restore(&v, &env.spec, &env.ctx, &env.options()))[0],
        Problem::NotApplicable { .. }
    ));
}

#[test]
fn windows_naming_rules_are_checked_when_asked() {
    let env = Env::new();
    let mut v = crafted(&env, "<home>/saves", "CON.sav");
    let mut second = v.manifest[0].clone();
    second.path = RelPath::new("Slot.sav").unwrap();
    let mut third = v.manifest[0].clone();
    third.path = RelPath::new("slot.sav").unwrap();
    v.manifest.extend([second, third]);

    let windows = RestoreOptions {
        windows_names: true,
        ..env.options()
    };
    let found = problems(plan_restore(&v, &env.spec, &env.ctx, &windows));
    assert!(
        found
            .iter()
            .any(|p| matches!(p, Problem::WindowsName { .. }))
    );
    assert!(
        found
            .iter()
            .any(|p| matches!(p, Problem::CaseCollision { .. }))
    );

    // Without Windows rules the same version is fine on Linux.
    assert!(plan_restore(&v, &env.spec, &env.ctx, &env.options()).is_ok());
}

#[test]
fn a_folder_in_the_way_is_refused() {
    let env = Env::new();
    fs::create_dir_all(env.saves().join("a.sav")).unwrap();
    let v = crafted(&env, "<home>/saves", "a.sav");
    assert!(matches!(
        problems(plan_restore(&v, &env.spec, &env.ctx, &env.options()))[0],
        Problem::NotAFile { .. }
    ));
}

#[cfg(unix)]
#[test]
fn writing_through_a_symlink_is_refused() {
    let env = Env::new();
    let outside = env.home.join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, env.saves().join("link")).unwrap();
    let v = crafted(&env, "<home>/saves", "link/x.sav");
    assert_eq!(
        problems(plan_restore(&v, &env.spec, &env.ctx, &env.options())),
        [Problem::Symlink {
            path: env.saves().join("link")
        }]
    );
}

const LEFTOVERS: [&str; 2] = [
    ".firekeeper-restore-123-0.tmp",
    "sub/.firekeeper-rollback-456-1.tmp",
];

#[tokio::test]
async fn leftovers_from_an_interrupted_restore_are_never_synced_and_get_cleaned_up() {
    let env = Env::new();
    env.set_files(STATE_A);
    let version = env.commit_current(None).await;
    // A restore was killed: its temporary files are still there.
    for name in LEFTOVERS {
        let path = env.saves().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "half-written").unwrap();
    }

    // Scans (so backups) skip them and report them.
    let report = scan(&env.spec, &env.ctx, &ScanOptions::default()).unwrap();
    assert_eq!(report.snapshot.files.len(), 2);
    let skipped: Vec<_> = report
        .skipped
        .iter()
        .filter(|s| s.reason == SkipReason::FirekeeperTemp)
        .collect();
    assert_eq!(skipped.len(), 2);

    // The next restore lists them (a dry run leaves them) and removes them.
    let plan = plan_restore(&version, &env.spec, &env.ctx, &env.options()).unwrap();
    assert_eq!(plan.leftovers.len(), 2);
    assert!(!plan.is_noop());
    assert!(env.saves().join(LEFTOVERS[0]).exists());
    let done = restore(&plan, &env.storage, &env.recovery).await.unwrap();
    assert_eq!(done.leftovers_removed, 2);
    assert!(temp_files(&env.home).is_empty());
    assert_eq!(env.files(), map(STATE_A));
}

#[test]
fn a_version_cannot_write_a_firekeeper_temp_file() {
    let env = Env::new();
    let v = crafted(&env, "<home>/saves", ".firekeeper-restore-1-0.tmp");
    assert!(matches!(
        problems(plan_restore(&v, &env.spec, &env.ctx, &env.options()))[0],
        Problem::OutsideSaveSpec { .. }
    ));
}

#[tokio::test]
async fn store_bookkeeping_files_are_never_backed_up_written_or_removed() {
    let env = Env::new();
    env.set_files(STATE_A);
    let version = env.commit_current(None).await;
    assert_eq!(version.manifest.len(), 2);

    // Steam writes its file after the backup; a mirror restore leaves it.
    fs::write(env.saves().join("steam_autocloud.vdf"), "steam's own").unwrap();
    let plan = plan_restore(&version, &env.spec, &env.ctx, &env.options()).unwrap();
    assert!(plan.is_noop(), "{plan:?}");
    assert!(env.saves().join("steam_autocloud.vdf").exists());

    // An older version that holds one restores without writing it.
    let mut old = crafted(&env, "<home>/saves", "steam_autocloud.vdf");
    old.manifest.extend(version.manifest.clone());
    let plan = plan_restore(&old, &env.spec, &env.ctx, &env.options()).unwrap();
    assert!(plan.is_noop(), "{plan:?}");
    restore(&plan, &env.storage, &env.recovery).await.unwrap();
    assert_eq!(
        fs::read_to_string(env.saves().join("steam_autocloud.vdf")).unwrap(),
        "steam's own"
    );
}

/// Restores STATE_A over STATE_B and returns the recovery folder.
async fn restored(env: &Env) -> PathBuf {
    env.set_files(STATE_A);
    let version = env.commit_current(None).await;
    env.set_files(STATE_B);
    let plan = plan_restore(&version, &env.spec, &env.ctx, &env.options()).unwrap();
    restore(&plan, &env.storage, &env.recovery)
        .await
        .unwrap()
        .recovery
        .unwrap()
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let dest = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_dir(&path, &dest);
        } else {
            fs::copy(&path, &dest).unwrap();
        }
    }
}

#[tokio::test]
async fn undo_only_accepts_recovery_folders_inside_the_root() {
    let env = Env::new();
    let recovery = restored(&env).await;
    let elsewhere = env.home.join("elsewhere");
    copy_dir(&recovery, &elsewhere);

    let err = undo_restore(&elsewhere, &env.recovery, &UndoOptions::default())
        .await
        .unwrap_err();
    assert!(
        matches!(err, RestoreError::OutsideRecoveryRoot { .. }),
        "got {err:?}"
    );
    assert_eq!(env.files(), map(STATE_A));

    let forced = UndoOptions {
        allow_outside_root: true,
        ..UndoOptions::default()
    };
    undo_restore(&elsewhere, &env.recovery, &forced)
        .await
        .unwrap();
    assert_eq!(env.files(), map(STATE_B));
}

#[tokio::test]
async fn undo_refuses_an_edited_recovery_file() {
    let env = Env::new();
    let recovery = restored(&env).await;
    let manifest_path = recovery.join("recovery.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let outside = env.home.join(".bashrc");
    manifest["entries"][0]["target"] = serde_json::json!(outside);
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

    let found = problems(undo_restore(&recovery, &env.recovery, &UndoOptions::default()).await);
    assert_eq!(
        found,
        [Problem::OutsideRecordedRoot {
            target: outside.clone()
        }]
    );
    assert!(!outside.exists());
    assert_eq!(env.files(), map(STATE_A));
}

#[tokio::test]
async fn undo_checks_the_current_save_spec() {
    let env = Env::new();
    let recovery = restored(&env).await;
    let mut moved = env.spec.clone();
    moved.paths = vec![PathTemplate::new("<home>/other-saves")];

    let checked = UndoOptions {
        spec: Some((&moved, &env.ctx)),
        ..UndoOptions::default()
    };
    let found = problems(undo_restore(&recovery, &env.recovery, &checked).await);
    assert!(
        found
            .iter()
            .all(|p| matches!(p, Problem::OutsideSaveSpec { .. }))
    );
    assert_eq!(env.files(), map(STATE_A));

    // A changed spec can be overridden on purpose.
    let forced = UndoOptions {
        allow_uncovered: true,
        ..checked
    };
    undo_restore(&recovery, &env.recovery, &forced)
        .await
        .unwrap();
    assert_eq!(env.files(), map(STATE_B));
}

#[tokio::test]
async fn undo_passes_the_spec_check_with_the_unchanged_spec() {
    let env = Env::new();
    let recovery = restored(&env).await;
    let checked = UndoOptions {
        spec: Some((&env.spec, &env.ctx)),
        ..UndoOptions::default()
    };
    undo_restore(&recovery, &env.recovery, &checked)
        .await
        .unwrap();
    assert_eq!(env.files(), map(STATE_B));
}

#[cfg(unix)]
#[tokio::test]
async fn undo_refuses_to_write_through_a_symlink() {
    let env = Env::new();
    let recovery = restored(&env).await;
    // The undo would remove sub/b.sav (the restore created it). Someone
    // replaces sub/ with a link to a folder outside the save folder.
    let outside = env.home.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("b.sav"), "not a save, keep me").unwrap();
    fs::remove_dir_all(env.saves().join("sub")).unwrap();
    std::os::unix::fs::symlink(&outside, env.saves().join("sub")).unwrap();

    let found = problems(undo_restore(&recovery, &env.recovery, &UndoOptions::default()).await);
    assert_eq!(
        found,
        [Problem::Symlink {
            path: env.saves().join("sub")
        }]
    );
    assert_eq!(
        fs::read_to_string(outside.join("b.sav")).unwrap(),
        "not a save, keep me"
    );
}

/// Edits one entry of a recovery folder's `recovery.json`.
fn edit_entry(recovery: &Path, index: usize, field: &str, value: &Path) {
    let manifest_path = recovery.join("recovery.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest["entries"][index][field] = serde_json::json!(value);
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

#[tokio::test]
async fn undo_rejects_dot_dot_in_a_target() {
    let env = Env::new();
    let recovery = restored(&env).await;
    // Still "inside" the root for Path::starts_with, but escapes it.
    let escape = env.saves().join("..").join("escaped.sav");
    edit_entry(&recovery, 0, "target", &escape);

    let err = undo_restore(&recovery, &env.recovery, &UndoOptions::default())
        .await
        .unwrap_err();
    assert!(
        matches!(err, RestoreError::BadRecovery { .. }),
        "got {err:?}"
    );
    assert!(!env.home.join("escaped.sav").exists());
    assert_eq!(env.files(), map(STATE_A));
}

#[tokio::test]
async fn undo_rejects_dot_components_in_a_root() {
    let env = Env::new();
    let recovery = restored(&env).await;
    let root = env.saves().join("sub").join("..");
    edit_entry(&recovery, 0, "root", &root);
    let err = undo_restore(&recovery, &env.recovery, &UndoOptions::default())
        .await
        .unwrap_err();
    assert!(
        matches!(err, RestoreError::BadRecovery { .. }),
        "got {err:?}"
    );

    let dotted = env.saves().join(".").join("a.sav");
    edit_entry(&recovery, 0, "root", &env.saves());
    edit_entry(&recovery, 0, "target", &dotted);
    let err = undo_restore(&recovery, &env.recovery, &UndoOptions::default())
        .await
        .unwrap_err();
    assert!(
        matches!(err, RestoreError::BadRecovery { .. }),
        "got {err:?}"
    );
    assert_eq!(env.files(), map(STATE_A));
}
