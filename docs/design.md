# Firekeeper Launcher: Design Document

Last updated: 2026-11-30

> **This document is a living draft.** Nothing here is final. Every section is subject to change as the project is built. Changes are proposed and agreed with the maintainer, then recorded here and in the change log in `claudesteps.md`.

## Overview

Firekeeper Launcher is an open-source, self-hostable game launcher that gives any game Steam-style cloud saves on a server you own. It targets the games no store syncs for you: DRM-free and old PC copies, recompilations and source ports distributed through GitHub, and emulated games.

Steam's main advantage over other launchers is that saves follow you between PCs without you thinking about it. Existing tools solve parts of this separately: launchers such as Quiver install GitHub-hosted ports but don't sync saves, and save tools such as Ludusavi, Hoard and BlockSlot sync saves but don't launch or install games. Firekeeper combines both in one app.

**v1 goals**

- Launch any game from one library: a local executable, an emulator plus a game, or an app installed from a GitHub or GitLab release.
- Sync saves automatically: download before launch, upload after exit, with every upload kept as a version.
- Find save locations automatically for known games, and let the user point at any folder for the rest.
- Install and update games from subscribable catalogs or any repo URL.
- Self-host the server as one Docker container, and pair each PC with a code.
- Ship on Linux (including Steam Deck) and Windows.
- Keep every part behind a module boundary so contributors can add storage backends, catalog sources and emulator profiles without touching the core.

Name: Firekeeper Launcher, shortened to Firekeeper in the app and to `firekeeper` in the repo, crates and CLI.

## Non-goals

v1 stays a launcher with save sync and a catalog. These are out of scope, and some are on the roadmap:

- **No game distribution.** Firekeeper never hosts, mirrors or links copyrighted game files or ROMs. Catalogs point to upstream releases, and users supply their own game assets.
- **No store integration.** Steam, GOG and Epic games are not imported in v1. Games with working store cloud saves are skipped by default.
- **No full-PC backup.** Firekeeper syncs saves and, later, installs. It does not back up settings, mods folders or whole drives.
- **No hosted service.** There is no official cloud. Every user runs their own server or chooses a storage backend.
- **No macOS or Android in v1.** The code avoids platform lock-in, but these are not built or tested.
- **Not in v1:** PC-to-PC transfer, server-side downloads, multi-user servers, runtime plugins and a controller (TV) mode. See Roadmap.

## Architecture

Firekeeper is one Cargo workspace: a Tauri desktop app and an axum server built from the same crates, all depending on a shared `core`.

```mermaid
flowchart TB
    app["app: Tauri desktop client<br/>Web UI + Rust module registry and event bus"]
    server["server: axum in Docker<br/>Device pairing, versions, blob store"]
    app <-->|"HTTPS /api/v1"| server

    subgraph features["Feature crates: one trait each, registered at startup"]
        saves["saves<br/>detect, watch, diff"]
        emulators["emulators<br/>per-game profiles"]
        catalog["catalog<br/>lists, repo URLs"]
        launcher["launcher<br/>install, run, update"]
        slocal["storage-local<br/>local folder"]
        sserver["storage-server<br/>Firekeeper server API"]
        s3["storage-s3 (later)"]
        transfer["transfer (later)<br/>PC to PC, server pulls"]
    end

    app -->|calls traits| features
    server -->|reuses core and storage| features
    features -->|everything builds on core| core["core<br/>shared types, traits, event bus, test fakes"]
    plugin["plugin-api (later)<br/>WASM host for the same traits"] --> core
```

The app never calls a crate directly, only the traits in `core`, so a new storage backend or catalog source is a new crate plus one registry line.

```
firekeeper-launcher/
  app/                 # Tauri: src-tauri (Rust) + ui (SvelteKit)
  server/              # axum binary, Dockerfile, docker-compose.yml
  crates/
    core/              # types, traits, event bus, test fakes
    saves/  emulators/  catalog/  launcher/
    storage-local/     # local-folder backend for development and testing
    storage-server/    # client for the Firekeeper server API
  cli/                 # the firekeeper command-line tool
  profiles/            # emulator profiles (TOML, no code)
  schemas/             # catalog.schema.json, OpenAPI spec
  docs/                # this design doc, user and contributor guides
  .github/workflows/   # CI: fmt, clippy, tests, release builds
```

CI runs `cargo fmt`, `clippy` and every crate's tests on Linux and Windows for each pull request. Tagged releases build the AppImage, Flatpak and Windows installer, and push the server image to GHCR.

## Core data model

Six types in the `core` crate carry everything. Every other crate depends on `core`, and nothing in `core` depends on another crate. IDs are UUIDv7, so they sort by creation time. Every type derives `serde` so the app, server and future plugins share one wire format.

```rust
/// A game in the user's library, independent of where it is installed.
pub struct Game {
    pub id: GameId,
    pub title: String,
    pub kind: GameKind,             // Native | Emulated { emulator, game_key } | CatalogApp { entry }
    pub save_spec: Option<SaveSpec>,
    pub cover: Option<ArtworkRef>,
    pub created_at: Timestamp,
}

/// One copy of a game on one device.
pub struct Install {
    pub game: GameId,
    pub device: DeviceId,
    pub root: PathBuf,              // install directory on this device
    pub launch: LaunchSpec,         // executable, args, env, working dir, runner (native / Proton / Wine)
    pub rom: Option<PathBuf>,       // game file for emulated games; per device, like root
    pub version: Option<String>,    // release tag for catalog apps
}

/// Where a game's saves live, written portably.
pub struct SaveSpec {
    pub source: SaveSource,         // Manifest { name } | Manual | EmulatorProfile { profile, game_key }
    pub paths: Vec<PathTemplate>,   // e.g. "<winDocuments>/EA Games/The Sims 2"
    pub include: Vec<Glob>,
    pub exclude: Vec<Glob>,
    pub registry: Vec<RegistryKey>, // Windows / Wine registry saves, optional
}

/// One uploaded snapshot of a game's saves.
pub struct SaveVersion {
    pub id: VersionId,
    pub game: GameId,
    pub device: DeviceId,           // where it was made
    pub parent: Option<VersionId>,  // version it was based on; used to detect conflicts
    pub manifest: Vec<FileEntry>,   // root template, relative path, size, BLAKE3 hash, mtime
    pub size: u64,
    pub created_at: Timestamp,
    pub pinned: bool,               // excluded from retention cleanup
}

pub struct Device { pub id: DeviceId, pub name: String, pub os: Os, pub paired_at: Timestamp }

pub struct CatalogEntry { pub id: String, pub title: String, pub repo: RepoRef, pub assets: AssetRules, /* see Catalog */ }
```

Key decisions:

- `Game` and `Install` are separate, so one game can be installed on several PCs at different paths while sharing one save history.
- An emulated game's ROM location lives on `Install`, because it differs per device. `Game` keeps only the emulator ID and the game key the profile uses to find its saves.
- Paths are stored as templates (`<home>`, `<winDocuments>`, `<xdgData>`, `<root>` for the install folder) and resolved per device. This is what lets a save made on Windows restore on Linux under Proton.
- `SaveVersion.parent` forms a history chain per game. A new upload whose parent is not the current head is a conflict.
- File contents are hashed with BLAKE3, so unchanged files are never re-uploaded and the server stores each blob once.
- Each `FileEntry` records which `SaveSpec` path it was found under (`root`) and a `RelPath` relative to it. `RelPath` always uses `/` and is validated so it can never escape its root (no `..`, no absolute paths, no drive letters, no backslashes).
- Timestamps are a `Timestamp` newtype stored in UTC and serialized as RFC 3339. The date library behind it is not part of the public API.

## Module interfaces

Each extension point is a trait in `core`. A module is a crate that implements one trait and registers itself in a `Registry` at startup. The app only ever calls traits, so adding a backend or a catalog source means adding a crate, with no change to existing code.

```rust
/// Where save blobs and version metadata are stored.
#[async_trait]
pub trait StorageBackend: Send + Sync {
    fn id(&self) -> &'static str;                       // "local", "firekeeper-server", "s3", "webdav"
    async fn head(&self, game: GameId) -> Result<Option<SaveVersion>>;
    async fn list_versions(&self, game: GameId) -> Result<Vec<SaveVersion>>;
    async fn missing_blobs(&self, hashes: &[Hash]) -> Result<Vec<Hash>>;
    async fn put_blob(&self, hash: Hash, data: BlobStream) -> Result<()>;
    async fn get_blob(&self, hash: Hash) -> Result<BlobStream>;
    async fn commit(&self, version: SaveVersion) -> Result<CommitOutcome>; // Ok | Conflict { head }
    async fn set_pinned(&self, game: GameId, version: VersionId, pinned: bool) -> Result<()>;
    async fn delete_version(&self, game: GameId, version: VersionId) -> Result<()>; // never pinned, never the head
    async fn remove_unreferenced_blobs(&self) -> Result<u64>;
}

/// Turns a game into concrete save paths on this device.
pub trait SaveLocator: Send + Sync {
    fn id(&self) -> &'static str;                       // "manifest", "manual", "retroarch", "dolphin"
    fn detect(&self, game: &Game, install: &Install) -> Option<SaveSpec>;
    fn resolve(&self, spec: &SaveSpec, ctx: &PathContext) -> Result<Vec<PathBuf>>;
}

/// Supplies installable entries (catalog JSON, a single repo URL, later itch.io).
#[async_trait]
pub trait CatalogSource: Send + Sync {
    fn id(&self) -> &'static str;
    async fn entries(&self) -> Result<Vec<CatalogEntry>>;
    async fn latest_release(&self, entry: &CatalogEntry) -> Result<Release>;
}

/// Starts a game and reports when it has really exited.
pub trait Runner: Send + Sync {
    fn id(&self) -> &'static str;                       // "native", "proton", "wine", "emulator"
    fn launch(&self, spec: &LaunchSpec) -> Result<RunningGame>;
}
```

Rules that keep modules independent:

- Modules never call each other directly. The app calls them through their traits in `core`; events (`GameStarted`, `GameExited`, `SaveChanged`, `SyncFinished`, ...) tell other modules and the UI what happened.
- Events are notifications only. Saving, uploading and restoring never depend on an event being received: the code that changes data does the work directly, then publishes an event. `Event` is `#[non_exhaustive]`, so new events can be added later.
- No module reads another module's config. Each one gets its own config section, validated with a schema it publishes.
- Every trait has a fake implementation in `core::testing`, so each crate's tests run without a network, a server or real games.
- Fakes are behind the `testing` feature of `firekeeper-core`; crates enable it in their `[dev-dependencies]`.
- Every storage backend runs the shared conformance suite (`firekeeper_core::testing::conformance`, one `storage_conformance!(make)` line per backend). It pins down the contract: history in commit order, conflicts on a stale or missing parent, `Error::MissingBlobs` listing what to upload when a commit references absent blobs, hash checks on upload, pin and delete rules, and blob cleanup.
- The local-folder backend (`firekeeper-storage-local`) stores blobs at `blobs/ab/cd/<hash>` and versions at `games/<game>/versions/<n>-<id>.json` with a `head` file, writing through `tmp/` and renaming. It serialises writes within one process only; it is for development and single-PC use.
- Storage backends never trust a client's hash: `put_blob` re-hashes the bytes and rejects a mismatch. `delete_version` refuses pinned versions and the current head, and leaves blobs to `remove_unreferenced_blobs`, which keeps recently uploaded blobs for a grace period. The fake storage follows the same rules, using BLAKE3 only when the `testing` feature is on.
- All traits share one `core::Error` type. `BlobStream` is a boxed `tokio::io::AsyncRead`, so blobs never have to fit in memory. Async traits use `async-trait` so they can be stored as `Arc<dyn Trait>` in the `Registry`.
- The `Registry` keeps modules in registration order and rejects duplicate IDs. Save detection asks locators in that order.
- Trait changes follow semver for the `core` crate. Breaking changes bump the major version and are listed in `CHANGELOG.md`.

**Runtime plugins (later).** The same traits are later exposed through a WASM plugin host (Extism or wasmtime with the component model), so third parties can ship a catalog source or emulator profile without rebuilding Firekeeper. Designing the traits around `core` types now is what makes that a wrapper instead of a rewrite.

## Save detection

When a game is added, Firekeeper asks each `SaveLocator` in order and takes the first answer. The user can always override the result, and the chosen spec is stored on the game so every device uses the same one.

1. **Emulator profile.** If the game is emulated, the emulator's profile maps that game to its own save files.
2. **Catalog hint.** Catalog entries can declare save paths, which matters most for recomps and ports the manifest doesn't know.
3. **Manifest.** Match the title against the Ludusavi manifest. It is downloaded at runtime from its upstream URL, never committed to the repo, refreshed weekly and cached offline. Fuzzy matches are shown for confirmation, never applied silently: the user picks a candidate, sees its save locations and confirms with an explicit yes. Similarity scores cannot tell a typo from a different game ("Half-Life" scores 0.96 against "Half-Life 2"; "The Witcher 3" only 0.91 against "The Witcher 3: Wild Hunt"), so the threshold stays low (0.88) and the confirmation is the safeguard.
   - Only exact matches are detected automatically: equal after ignoring case, punctuation and ™/®/©, or through a manifest alias. Anything else returns ranked candidates (Jaro-Winkler ≥ 0.88, top 5) for the user to pick. Two entries that look identical once normalised are also returned as candidates.
   - Translation: Ludusavi's `<base>` becomes `<root>`; `<storeUserId>`, `<osUserName>`, `<storeGameId>` and `<game>` become `*`; paths under Ludusavi's `<root>` (a store's library, such as Steam Cloud `userdata`) are skipped. Only `save`-tagged or untagged entries are kept, and macOS-only entries are dropped. Other `when` conditions are ignored.
   - The cache (`manifest.yaml` plus ETag and fetch time) is only replaced by a download that parses, and files are swapped by rename.
4. **Manual.** The user picks one or more folders or files, with optional include and exclude globs.
   - Picked paths are stored as templates via `PathTemplate::from_path` (deepest placeholder wins), so they work on other devices. Paths inside another picked folder, and duplicates, are dropped.
   - Templates are glob patterns, so glob characters in real names are escaped (`Saves [old]` becomes `Saves [[]old[]]`).
   - Include and exclude patterns are matched against a file's path relative to its save folder: a pattern without `/` matches the file name at any depth, one with `/` is anchored; `*` never crosses `/`, `**` does; matching is case-sensitive; exclude wins.

Before the first sync, Firekeeper shows a preview of the files it found and their total size. If a spec matches more than 500 MB, it warns, because that usually means it caught game data instead of saves.

**Snapshots.** Scanning a spec splits each path template into a glob-free base and an optional pattern. A folder brings every file under it; a single file is stored under its parent folder; a pattern is matched one segment per folder level (`**` searches every level), and a matching folder brings its whole subtree. Every `FileEntry.root` is therefore a folder template, and restore writes to `resolve(root)/path`. Files are hashed with BLAKE3; two snapshots are diffed by `(root, path)` and hash, so a new mtime alone is not a change. Symlinks inside save folders are skipped and reported, never followed. A file that cannot be read, or whose name cannot be stored safely (not UTF-8, or containing a backslash), stops the scan with an error naming it, so a snapshot never silently lacks a file. Specs over 500 MiB are flagged.

**Path templates.** Specs use placeholders resolved per device, so one spec works everywhere:

| Placeholder | Windows | Linux native | Linux via Proton/Wine (`drive_c` of the prefix) |
| --- | --- | --- | --- |
| `<root>` | install folder | install folder | install folder |
| `<home>` | user profile | `$HOME` | `users/<user>` |
| `<winDocuments>` | Documents known folder (follows OneDrive or moved folders) | not used | `users/<user>/Documents` |
| `<winAppData>` | `AppData\Roaming` | not used | `users/<user>/AppData/Roaming` |
| `<winLocalAppData>` | `AppData\Local` | not used | `users/<user>/AppData/Local` |
| `<winLocalAppDataLow>` | `AppData\LocalLow` | not used | `users/<user>/AppData/LocalLow` |
| `<winPublic>` | `C:\Users\Public` | not used | `users/Public` |
| `<winProgramData>` | `C:\ProgramData` | not used | `ProgramData` |
| `<winDir>` | `C:\Windows` | not used | `windows` |
| `<xdgData>` | not used | `$XDG_DATA_HOME` (`~/.local/share`) | not used |
| `<xdgConfig>` | not used | `$XDG_CONFIG_HOME` (`~/.config`) | not used |

The Proton and Wine prefix comes from the game's `LaunchSpec`, so a Windows save restores into the right prefix on a Steam Deck. Under Proton, `drive_c` is `<compatdata>/pfx/drive_c` and `<user>` is `steamuser`; under Wine, `drive_c` is `$WINEPREFIX/drive_c` and `<user>` is the login name.

Rules (implemented in `firekeeper-core`, `PathTemplate::resolve` and `PathTemplate::from_path`):

- Names match the Ludusavi manifest where it has the same placeholder. Ludusavi's `<base>` (the install folder) maps to our `<root>`; the manifest locator translates it.
- A placeholder may only be the first segment. Other segments are literal (glob characters are kept) and may not be empty, `.` or `..`, or contain a backslash.
- A template whose placeholder has no value on a device (for example `<xdgData>` on Windows) does not apply there and is skipped, not an error for the game.
- A template may also be an absolute path (`/opt/game` or `D:/Games`). These only resolve on their own OS and are used only when no placeholder matches.
- `from_path` turns a folder the user picked into a template, using the placeholder with the deepest match (`<root>` wins ties).

**Emulator profiles.** v1 ships profiles for RetroArch, Dolphin, PCSX2, PPSSPP, DuckStation and Ryujinx-family Switch emulators. Each profile knows where that emulator keeps saves and how to split them per game (by ROM filename, game ID or title ID). Save states are opt-in, because they are large and often tied to an emulator version. Any emulator without a profile falls back to syncing its whole save folder as one entry. Profiles are data files (TOML) in `profiles/`, so adding one is a pull request with no Rust code.

## Sync flow

Firekeeper wraps every launch: it pulls the latest save before the game starts and pushes a new version after it exits. It never overwrites anything silently.

```mermaid
flowchart TB
    play([Press Play]) --> fetch[Fetch save head from server]
    fetch --> local{Unsynced local changes?}
    local -->|"yes, and server is newer"| conflict[["Conflict: keep both<br/>show dates and devices, user picks"]]
    local -->|no| restore["Restore head if newer<br/>(local copy snapshotted first)"]
    restore --> launch[Launch and wait for exit]
    launch --> upload[Hash files, upload new blobs]
    watcher["Background watcher<br/>game started elsewhere:<br/>flags a pending save"] -.-> upload
    upload --> moved{Server head moved?}
    moved -->|yes| conflict
    moved -->|no| commit(["Commit new version<br/>parent = last synced head"])
```

- **Before launch.** "Unsynced local changes" means the local files' hashes differ from the version this device last synced. If so and the server also has a newer head, both sides changed, which is a conflict. If the server isn't reachable, the game still launches, Firekeeper shows that it is playing offline, and the upload waits for the connection.
- **After exit.** Firekeeper waits for the game's whole process tree to exit (launchers often spawn a child and quit). (Step 3.1 draft, `firekeeper-launcher`: each launch sets a unique `FIREKEEPER_LAUNCH_ID` in the game's environment; a watcher thread polls the process list with `sysinfo` and counts a process as part of the game if it carries that value or descends from one already seen, remembered by process ID and start time. No `unsafe`, so no Linux subreaper or Windows job object; the gap is a process that clears its environment and whose parent exits before a poll sees it. On Linux, known Wine and Proton helpers in the tree (`wineserver`, `services.exe`, `winedevice.exe`, `plugplay.exe`, `explorer.exe`, `rpcss.exe`, `svchost.exe`, …; `tree::WINE_HELPERS`, matched by process name, its 15-character cut, or the Windows program in the first argument) do not keep the game running, since `wineserver` can linger after the game closes. On Windows the list is empty. The decision is a pure function over process snapshots, tested on made-up trees. Proton runs `<proton>/proton run <exe>` with `STEAM_COMPAT_DATA_PATH` and `STEAM_COMPAT_CLIENT_INSTALL_PATH`; Wine runs `wine <exe>` with `WINEPREFIX`; both are Linux only.) It then hashes the save files, asks the server which blobs it is missing, uploads only those, and commits a version whose parent is the head it started from.
- **Launch wrap (step 3.2 draft, `firekeeper launch`).** Compares the local files with the version this device last synced and that version with the head: server newer and no local changes restores the head (recovery first); both changed stops before launching and starts nothing (the keep-both flow is step 3.3 / 3.7); local changes only are uploaded after playing. Then the runner launches the game, and after the whole tree exits the same code as `backup` commits on top of the version the game started from. `Error::Unavailable` before launching means "playing offline" (launch anyway, try the backup after exit, keep the saves local if it still fails); `--offline` skips the storage. With the server backend the soft lock is taken just before the game starts and released after the backup; another holder only produces a warning, and lock errors never stop a launch.
- **Watcher.** For games started outside Firekeeper, a filesystem watcher (the `notify` crate) notices changes after 30 seconds without further writes. Its result becomes a pending save (below) instead of an automatic upload. (Step 3.3 draft, CLI: `firekeeper watch` polls instead, with no new dependency: every interval (30 s) it scans each game's save files and records a pending save once they are unchanged for one interval and differ from both `last_synced` and `local_state`, a digest of the files as Firekeeper last left them, set after every backup, restore, undo and game session. Games with a live `launch` (a `running/<game>` marker holding its process ID) are skipped. The app can switch to `notify` events later; the detection rule stays the same.)
- **Conflicts.** Nothing is deleted. Both versions are kept and the user sees each one's device, time and changed files, then picks which becomes the head. The other stays in history and can be restored or pinned.
- **Locks.** While a game is running on one device, that device holds a soft lock on the server. Another device trying to launch it gets a warning rather than a block, because the first device may have crashed. (Draft: `POST /api/v1/games/{game}/lock` takes the lock and answers with the other holder, if any; `DELETE` releases it if this device holds it. Locks are in memory on the server, so a restart forgets them, and a lock older than 12 hours is stale. `ServerStorage::take_lock`/`release_lock` are plain client methods, not part of `StorageBackend`, so `core` is unchanged; the local backend has no locks.)

**Pending saves.** (Step 3.3 draft: `pending.json` in the data folder; `firekeeper pending`, `pending resolve <game> overwrite-cloud|overwrite-local|keep-both|cancel`, `launch --pending <choice>`. A launch that finds both sides changed records a pending save too. Keep both without a newer backup backs up on top and pins the base version; with one, it restores it and keeps this PC's files aside in `pending/` (out of reach of `prune`) with the save still pending. Overwrite cloud commits on top of the current head, putting kept files back first.) When a game started outside Firekeeper has new save data, its game page shows a small pending-save box next to Play with three actions: overwrite cloud, overwrite local, or keep both. Cancel leaves it pending for later. If it is still pending when the user presses Play in Firekeeper, the same prompt opens first. Choosing to play anyway applies keep both, so nothing is lost, and the box stays until the user decides. If the game is still running in the background, the box waits until it exits.

## Catalog

A catalog is one JSON file at a stable URL, usually in a git repo, so anyone can publish one and changes are reviewed as pull requests. Users get entries three ways:

- **Subscriptions.** Add a catalog by URL. Firekeeper refreshes it on launch and every 24 hours, using ETags so an unchanged file costs one small request.
- **Add by URL.** Paste any GitHub or GitLab repo URL. Firekeeper creates a local one-entry catalog and guesses the asset rules, which the user confirms.
- **Default catalog.** On first start, Firekeeper offers the project's maintained catalog with a short description. Nothing is subscribed until the user accepts, and it can be removed like any other subscription.

**Format** (`schema_version` 1, validated against `schemas/catalog.schema.json`). The entry below is an illustration of the shape, not a verified asset layout:

```json
{
  "schema_version": 1,
  "name": "Example catalog",
  "maintainer": "https://github.com/example",
  "entries": [
    {
      "id": "zelda64recomp",
      "title": "Zelda 64: Recompiled",
      "type": "recomp",
      "repo": { "host": "github", "owner": "Zelda64Recomp", "name": "Zelda64Recomp" },
      "assets": {
        "linux-x86_64": { "match": "*Linux*.zip", "exec": "Zelda64Recompiled" },
        "windows-x86_64": { "match": "*Windows*.zip", "exec": "Zelda64Recompiled.exe" }
      },
      "requires_user_files": ["Original game ROM, supplied by the user"],
      "saves": ["<root>/saves"],
      "tags": ["n64", "zelda"],
      "homepage": "https://github.com/Zelda64Recomp/Zelda64Recomp"
    }
  ]
}
```

**Release resolution.** Firekeeper asks the host's releases API for the newest non-prerelease, picks the asset whose name matches the current platform's glob, downloads it to a staging folder, checks its size and any published checksum, then unpacks it into a versioned folder (`<library>/<id>/<tag>/`). The previous version is kept until the new one has launched once, so a bad update can be rolled back in one click.

**Merging.** When two subscribed catalogs share an entry `id`, the one higher in the user's subscription order wins. Entries never execute code from a catalog: an entry can only name an asset pattern, an executable inside it, and paths. The executable is a validated relative path, so it can never point outside the install folder.

**Trust.** The default catalog is always signed with minisign, and community catalogs can be. When a subscribed catalog changes an entry's repo or asset pattern, Firekeeper shows the change and waits for the user to accept it.

## Library and artwork

(Step 3.4 draft: `app/` holds a deliberately unstyled SvelteKit page and `app/src-tauri` the Tauri 2 shell, a Cargo workspace of its own so nothing else needs WebKitGTK. Its commands call the `firekeeper-cli` library, each on a blocking thread with its own runtime, loading library and config fresh like one CLI run; terminal questions are disabled, so the CLI's non-interactive rules apply. Events to the UI and structured progress output are later steps.) The library is a cover-art grid like Steam's, with fewer layers. One click opens a game page that holds Play, sync status, the pending-save box and settings together, with no separate properties dialog.

- **Artwork.** Each game has four slots matching Steam's: cover (600×900), hero banner, logo and icon. Users upload their own images, and Firekeeper ships no artwork. If the user adds their own SteamGridDB API key in settings, Firekeeper suggests images for empty slots. Without a key, nothing is fetched.
- **Add to Steam.** A button on the game page writes a non-Steam shortcut into Steam's `shortcuts.vdf`. The shortcut points at `firekeeper launch <game-id>`, so save sync still wraps every launch from Steam, including Steam Deck Game Mode. Firekeeper also copies the game's artwork into Steam's grid folder. Steam must be closed while the file is written, so Firekeeper asks the user to close it first.
- **Frontend.** SvelteKit inside Tauri, for small bundles and fast startup.

## Command-line tool

`firekeeper` (crate `firekeeper-cli`) drives the same crates from a terminal. It keeps `config.toml` in the config folder and `library.json` (this device's ID, its games, each game's install folder, runner and the version it last synced) in the data folder; `--home`/`FIREKEEPER_HOME` puts everything in one folder. Only `cli/src/library.rs` reads or writes `library.json`, so moving to SQLite is a contained change.

Commands: `game add|list|remove`, `saves detect|set|preview`, `backup`, `restore [version]` (latest by default), `undo <recovery>`, `history`, `pin`, `unpin`. Everything that changes files has `--dry-run`. Games and versions are named by title or by short ID (the last 8 characters, since UUIDv7 IDs share their first characters).

Sync rules in the CLI: a backup's parent is the version this device last synced; if the latest backup is newer than that, the backup is refused and the user is told to restore first (the restore copies their files to recovery). Before a restore replaces or removes local files that changed since the version this device last synced (changes never backed up), it lists them, says they go to the recovery folder, and asks on a terminal; elsewhere it needs `--yes`. `undo` only accepts recovery folders inside the recovery root and only writes where the game's current save locations reach; `--force` overrides both, with a warning. Restoring the latest version marks the device as synced with it; restoring an older one marks it as synced with the latest, so the next backup makes the restored content the new latest version.

## Server

The server is one Rust binary (axum, SQLite via sqlx) shipped as a Docker image and a static binary. It stores save versions and blobs, and is used through the `firekeeper-server` storage backend. Everything is under `/api/v1`, with an OpenAPI spec generated from the code so third-party clients are possible.

| Method and path | Purpose |
| --- | --- |
| `POST /api/v1/pair/start` | Owner starts pairing, gets a 6-digit code valid for 10 minutes |
| `POST /api/v1/pair/complete` | New device sends code and name, gets a device token |
| `GET /api/v1/devices` · `DELETE /api/v1/devices/{id}` | List and revoke devices |
| `GET /api/v1/games/{id}/head` | Current save version for a game |
| `GET /api/v1/games/{id}/versions` | Version history |
| `POST /api/v1/blobs/missing` | Which of these hashes the server lacks |
| `PUT /api/v1/blobs/{hash}` · `GET /api/v1/blobs/{hash}` | Upload or download one blob |
| `POST /api/v1/games/{id}/commit` | Commit a version; `409` with the current head on conflict |
| `POST /api/v1/games/{id}/versions/{v}/pin` | Pin or unpin a version |
| `GET /api/v1/health` | Liveness and version |

**Auth.** On first run the server prints a one-time setup URL to its log. The owner opens it, sets a password, and from then on pairs devices from the web page. Each device gets its own random token, stored hashed (Argon2id) on the server and in the OS keychain on the device. Revoking a device invalidates only its token. Tables already carry a `user_id` column set to the single owner, so multi-user support later is a migration, not a redesign.

**Implementation notes (M2 draft, not reviewed yet).**

- One SQLite database (`firekeeper.db`, WAL mode, sqlx migrations in `server/migrations/`) holds the owner, devices, versions and heads. Versions are stored as their JSON with a per-game commit number. Every table has `user_id`, set to `owner` in v1.
- The server's storage engine implements `StorageBackend` (`SqliteStorage`) and passes the same conformance suite as the local backend; the HTTP handlers only call the trait.
- Setup: on first start a one-time setup token is logged as a `/setup?token=…` link. The page sets the owner password (12 characters or more, Argon2id). Restarting before setup prints a new token.
- Owner login (`POST /api/v1/owner/login`) returns a session token valid for one hour, kept in memory only. After 10 failed logins, login is locked for 5 minutes.
- Pairing: one 6-digit code at a time, valid 10 minutes; 5 wrong attempts cancel it. A paired device gets a token `<device-id>.<secret>`; only an Argon2id hash of the secret is stored. Verified tokens are cached in memory (by BLAKE3 of the token) and the cache entry is dropped on revoke.
- Setup, login and pairing require `X-Forwarded-Proto: https` from the reverse proxy unless the server runs with `--insecure-local`.
- Extra endpoints beyond the table: `POST /api/v1/owner/login`, `DELETE /api/v1/games/{id}/versions/{v}` (same rules as `delete_version`). A commit with absent blobs returns `422` with `missing`.
- A commit's `device` is set by the server to the authenticated device; the client's claim is ignored. The `StorageBackend` contract allows this, and the conformance suite compares versions without `device`.
- Blobs are stored zstd-compressed (level 3) as `<hash>.zst`. Uploads and downloads stay uncompressed, and every hash is of the uncompressed contents, so compression is invisible to the API and the client. Uploads are compressed while they are hashed; downloads are decompressed on the fly. A file without the suffix (from a server before compression) is served as it is; the suffix, not the content, decides, because a save can itself look like a zstd frame.
- Maintenance (step 2.5 draft): a background job runs one minute after start and then every `maintenance_interval_hours` (default 24). For every game it applies the client's retention rules (`[retention] keep_last`, `keep_daily_days`, defaults 20 and 30), then removes blobs no version uses that are older than `blob_grace_minutes` (default 60). A failed run is logged and retried at the next interval.
- Client side (`firekeeper-storage-server`, step 2.4 draft): `ServerStorage` implements `StorageBackend` over `/api/v1`, streaming blobs both ways, and passes the conformance suite over real HTTP (tests run a server on a loopback port). `pair()` exchanges a pairing code for a token. Tokens live in a `TokenStore`: the OS keychain via `keyring` 3 (Secret Service through pure-Rust `zbus` on Linux, Credential Manager on Windows), or memory in tests. HTTP 401 becomes `ClientError::Unauthorized` (pair again); unreachable servers and 5xx become `Error::Unavailable`. `remove_unreferenced_blobs` calls `POST /api/v1/blobs/cleanup`, which honours the server's grace period.
- CLI (step 2.7 draft): `[storage] backend = "server"` with `url`; the token is looked up in the keychain by URL. `firekeeper pair <url> <code>` pairs, stores the token, takes the server's device ID as the library's device ID (so history shows "this device" correctly), and writes `[storage]` to `config.toml` only when the file has none, never rewriting the user's own section. A 401 anywhere prints "This device is no longer paired" with the pair command. Gate M2's two-PC flow runs as an automatic test: two CLI homes and one server on a loopback port.

**Storage layout.**

```
/data
  firekeeper.db         # SQLite: devices, games, versions, file manifests
  blobs/ab/cd/abcd....zst  # content-addressed by BLAKE3 hash of the uncompressed bytes, zstd-compressed
```

Retention keeps the last 20 versions per game plus one per day for 30 days, and never deletes pinned versions. The limits are configurable. A nightly job removes blobs no version refers to. The same rules (in `firekeeper_saves::retention`) run on the client for the local backend through `firekeeper prune`: keep the latest version, every pinned version, the newest `keep_last`, and the newest of each UTC day for `keep_daily_days`, then remove unreferenced blobs. Recovery folders are pruned in the same command: a folder is kept if it is among the newest 10 for its game or younger than 30 days, a game's newest folder is always kept, and unreadable folders are never removed. Pruning only runs when asked, never automatically after a backup.

**Deployment.** `docker run -v firekeeper-data:/data -p 8710:8710 ghcr.io/<owner>/firekeeper-server`, plus a `docker-compose.yml` in the repo. (Step 2.6 draft: `server/Dockerfile` and `server/docker-compose.yml` build the image locally; CI builds it, starts it and checks the health endpoint; publishing to GHCR comes with releases and needs approval. The API is described by a hand-written `schemas/openapi.yaml`, with a test that every documented endpoint is routed. User docs: `docs/server.md`.) The server speaks plain HTTP and expects TLS from a reverse proxy or tunnel. The docs include Caddy, Tailscale and Cloudflare Tunnel examples. Back up `/data` and you have every save.

## Security, privacy and legal

**Security**

- Downloads come only from the host named in a catalog entry over HTTPS. Archives are unpacked with path-traversal checks, and nothing runs until the user presses Play.
- A save restore never writes outside the resolved save paths. Before overwriting local files, Firekeeper snapshots them into a local recovery folder, so a bad restore can always be undone offline.
- Restore runs as plan, stage, recover, apply. The plan (also the dry run) refuses, and asks the user, if any file would land outside the game's current save spec (including its include and exclude patterns), pass through a symlink, come from a path that does not exist on this device, or break Windows naming rules (reserved names, trailing dots or spaces, forbidden characters, names that differ only by case; checked on Windows and for Proton or Wine prefixes). Blobs are downloaded next to their targets and hash-checked before anything changes. Every file about to be overwritten or removed is copied to a recovery folder with a `recovery.json`. If applying fails partway, the applied changes are put back from it. Undo goes through the same steps, so an undo can be undone.
- Restore's temporary files are always named `.firekeeper-*.tmp` and sit next to the files they replace. Scans never include them (and a version can never write one), so a restore killed midway cannot sync its half-written files; the next restore of that game deletes any it finds.
- Files a game store keeps for its own cloud sync (Steam's `steam_autocloud.vdf`, matched ignoring case) are not saves. Scans skip them and show them as skipped in the preview; a restore never writes or removes them, and silently passes over one held by an older version.
- Undo only accepts recovery folders inside the recovery root, unless overridden. Each recovery entry records the save folder it belongs to, and undo refuses to write outside it or through a symlink below it. With the game's current save spec, undo also refuses targets the spec no longer covers, unless overridden (for example after the spec changed on purpose).
- By default a restore also removes local files the version does not contain (after copying them to recovery), so the folder matches the version exactly and the next sync does not see false local changes. This can be turned off.
- Device tokens live in the OS keychain (Secret Service on Linux, Credential Manager on Windows) by default, never in `config.toml`. Devices without a usable keychain (Steam Deck in Game Mode) can set `[storage] token_file` (or `pair --token-file`): a JSON file written through a temporary file and renamed, mode 0600 on Unix (reset on every write; a warning when others can read it), and every command that uses it prints a note. The CLI's tests set `FIREKEEPER_TOKEN_FILE` to keep tokens in a file in their temporary home instead, so no test touches a real keychain; `token_file` in `config.toml` wins over it.
- `firekeeper pair` refuses plain `http://` unless the host is loopback (`localhost`, 127.0.0.0/8, `::1`) or `--insecure` is given, which prints a warning.
- The server refuses non-HTTPS origins for pairing unless started with `--insecure-local`, which is meant for LAN testing.
- Optional end-to-end encryption (post-v1): blobs encrypted on the device with a key derived from a passphrase, so the server only stores ciphertext.

**Privacy.** No telemetry, no accounts with the project, and no network calls except to the user's own server, subscribed catalogs, release hosts and the manifest URL. Each of these is listed in the settings.

**Legal**

- Firekeeper ships no game code, ROMs, BIOS files or assets, and catalogs must not link to them. The catalog schema has a `requires_user_files` field so entries can say what the user must provide.
- Catalog guidelines in the repo forbid entries for projects that distribute copyrighted game data. Pull requests adding such entries are closed.
- Firekeeper code is MIT. Third-party data keeps its own licence. The Ludusavi manifest repo is MIT, but its data comes from PCGamingWiki, whose content is CC BY-NC-SA 3.0. Firekeeper therefore downloads the manifest at runtime instead of shipping it, and credits the Ludusavi manifest and PCGamingWiki in the app and README.

## Roadmap

v1 ships in five milestones. Each one ends at a gate that must pass before the next starts, and the order means saves work end to end before any UI polish. The detailed steps live in `claudesteps.md`.

```mermaid
flowchart TB
    m0["M0 Foundations<br/>Monorepo, core types and traits, event bus, test fakes, CI"]
    m1["M1 Local saves<br/>Manifest and manual locators, versioning, local-folder backend, CLI"]
    m2["M2 Server<br/>axum server, device pairing, blob store, storage-server backend, Docker image"]
    m3["M3 Launcher and app<br/>Tauri library grid, runners, launch wrap, watcher, conflict screen"]
    m4["M4 Catalog and emulators<br/>Subscriptions, add by URL, default catalog, emulator profiles, app updates"]
    v1(["v1.0 public release"])
    m0 -->|"Gate: CI green on both platforms"| m1
    m1 -->|"Gate: real games back up and restore byte for byte"| m2
    m2 -->|"Gate: two PCs sync one game through the server"| m3
    m3 -->|"Gate: play, exit and resume on a second PC, no manual steps"| m4
    m4 --> v1
```

**After v1:** PC-to-PC transfer, server-side downloads, S3 and WebDAV backends, multi-user servers, WASM plugin API, controller (TV) mode, end-to-end encryption, macOS and Android clients, store imports (Steam, GOG, Heroic).

Milestones carry no dates. Each becomes a GitHub milestone with its issues, so progress is visible to contributors.

## Decisions

Decided on 2026-11-30, all open to revision:

- **Name.** Firekeeper Launcher. Hearth and Ember were already used by save-sync projects. Before v1.0, confirm the crates.io name and Flathub ID are free.
- **Manifest data.** Downloaded at runtime and credited, never committed. See Legal.
- **Ludusavi.** Reference only. Firekeeper has its own save engine that reads the manifest format. Ludusavi and Spool are studied, not depended on.
- **Frontend.** SvelteKit in Tauri.
- **Artwork.** User uploads first; SteamGridDB only with the user's own key.
- **Games launched outside Firekeeper.** Pending-save box with overwrite cloud, overwrite local or keep both. See Sync flow.
- **Catalog trust.** minisign signatures and a review step for changed download sources. See Catalog.
- **Development order.** Core first, then the local save engine with a CLI, then the server, then the desktop app. See Roadmap.
