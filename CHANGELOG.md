# Changelog

All notable changes to this project are recorded here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/).
Breaking changes to traits in `firekeeper-core` are always listed.

## [Unreleased]

### Added

- (Draft) Desktop app scaffold in `app/`: Tauri 2 with SvelteKit, deliberately unstyled; Tauri commands for listing and adding games, setting save locations, launch, backup, restore, history and pending saves, over the CLI code (`firekeeper-cli` now also builds as a library). `prompt::disable()` for callers without a terminal. CI builds the app on Linux and Windows.
- (Draft) Pending saves: `firekeeper pending`, `pending resolve <game> overwrite-cloud|overwrite-local|keep-both|cancel`, `firekeeper watch [--interval] [--once]`, and `launch --pending <choice>`; launching with a pending save asks first, or keeps both without a terminal. Library games record `local_state`; `restore` in the CLI returns its recovery folder. `firekeeper_launcher::process_exists`.
- (Draft) `firekeeper launch <game> [--offline] [--dry-run] [-- args]`: restores a newer backup first, stops if both sides changed, starts the game with its runner, waits for the whole process tree, then backs up. Plays offline when the server cannot be reached. `--exe` is now used.
- (Draft) Soft locks: `POST`/`DELETE /api/v1/games/{game}/lock` on the server (in memory, 12-hour staleness, never refusing) and `ServerStorage::take_lock`/`release_lock` in the client.
- (Draft) The server stores blobs zstd-compressed (`<hash>.zst`, level 3); the API, the client and hashes are unchanged, and uncompressed blobs from older servers are still served. New dependency: `async-compression` (tokio + zstd).
- (Draft) `[storage] token_file` and `pair --token-file`: keep the device token in an owner-only file instead of the OS keychain, with a note on every use. `pair` refuses plain `http://` to a host that is not loopback unless `--insecure` is given.
- (Draft) CLI on the server backend: `[storage] backend = "server"` with `url`, `firekeeper pair <url> <code> [--name] [--dry-run]`, token in the OS keychain (`FIREKEEPER_TOKEN_FILE` for tests), "pair again" message when the server rejects the token. `TokenError::new`.
- (Draft) Server deployment: `server/Dockerfile`, `server/docker-compose.yml`, `firekeeper-server --healthcheck`, CI image build and smoke test, `schemas/openapi.yaml`, `docs/server.md` with Caddy, nginx, Cloudflare Tunnel and Tailscale examples.
- (Draft) Server maintenance job: retention and blob cleanup on a schedule (`maintenance_interval_hours`, `blob_grace_minutes`, `[retention]` in the server config). `firekeeper-saves` has a default `manifest` feature.
- (Draft) `firekeeper-storage-server`: `ServerStorage`, `pair`, `TokenStore` with keychain and memory stores. Server: `Options`/`open_with`, `POST /api/v1/blobs/cleanup`.
- (Draft) The server stores the authenticated device on each commit. `StorageBackend::commit` may record the authenticated device instead of `version.device`; the conformance suite ignores `device` when comparing versions.
- (Draft, before Gate M1) `firekeeper-server`: axum + SQLite server with config file and env vars, `/api/v1/health`, owner setup, owner login, device pairing and revocation, and the save endpoints. `storage_conformance!(async make)`.
- (Draft) Runners ignore known Wine and Proton helper processes (`wineserver`, `services.exe`, `winedevice.exe`, `explorer.exe`, …) when deciding a game has exited, on Linux only. `tree::ProcessTree`, `ProcessInfo` and `Remaining` make the decision testable without real processes.
- (Draft) `firekeeper-launcher`: `NativeRunner`, `ProtonRunner` and `WineRunner`, with process-tree exit detection (launch marker in the environment plus parent tracking, polled with `sysinfo`). `CommandPlan` shows what a runner would run. New dependency: `sysinfo` 0.36 (`system` feature only).
- Scans skip game store bookkeeping files (Steam Cloud's `steam_autocloud.vdf`) as `SkipReason::StoreMetadata`, shown in `saves preview`; a restore never writes or removes them (`snapshot::is_store_metadata`).
- `firekeeper dev sandbox-cycle` (hidden): copies a game's save folders into a sandbox and runs the whole backup and restore cycle on the copies. `docs/testing/real-games.md`: the checklist for step 1.9.
- Undo refuses `recovery.json` entries whose target or root has `.` or `..` components.
- Retention: `firekeeper prune [game] [--dry-run]` deletes old versions and recovery folders per `[retention]` and `[recovery]` in `config.toml` (`saves::retention`).
- `restore` asks before replacing changes that were never backed up (`--yes` when not on a terminal); `undo --force` for recovery folders outside the recovery root or files outside the current save locations; `restore` removes leftovers of an interrupted restore.
- The `firekeeper` CLI (`firekeeper-cli`): `game add|list|remove`, `saves detect|set|preview`, `backup`, `restore`, `undo`, `history`, `pin`, `unpin`, with `--dry-run` on every command that changes files. `config.toml` and `library.json`.
- Restore leftovers: scans skip `.firekeeper-*.tmp` files (`SkipReason::FirekeeperTemp`) and the next restore deletes them (`RestorePlan.leftovers`). Undo checks: recovery folder inside the recovery root, targets inside their recorded save folder with no symlinks, and optionally covered by the current save spec (`UndoOptions`). `ScanReport.root_dirs`. `read_recovery`.
- Restore: `plan_restore` (checks and dry run), `restore` (stage, recover, apply, roll back on failure) and `undo_restore`, with Windows naming checks and a spec coverage check (`snapshot::covers`).
- `firekeeper-storage-local`: the local-folder storage backend. `Error::MissingBlobs`, returned by `commit` when blobs are absent. The storage conformance suite and `storage_conformance!` macro in `firekeeper_core::testing::conformance`; the fake storage passes it too.
- Snapshots: `snapshot::scan` (glob expansion, BLAKE3 hashing, include/exclude, large-spec flag, symlinks skipped) and `snapshot::diff`. `FileEntry.root` is documented as always a folder.
- Manual save locator: `spec_from_selection`, `ManualLocator`, and `SaveFilter` for include and exclude globs (`globset`). `PathTemplate::from_path` escapes glob characters.
- `firekeeper-saves` crate with the Ludusavi manifest locator: parsing, exact and fuzzy lookup, translation to `SaveSpec`, and an ETag-aware download cache. `SaveSpec::resolve_paths` in core.
- Path templates: `PathTemplate::resolve` and `from_path`, `Placeholder`, `DeviceDirs::detect` and `PathContext::for_game`, with Proton and Wine prefixes. New `Error::Template` kind.
- Cargo workspace with the `firekeeper-core` crate.
- Repository tooling: `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `.editorconfig`, `.gitattributes`.
- Design document in `docs/design.md`.
- Core data model in `firekeeper-core`: ID types (UUIDv7), `Timestamp`, `Hash`, `Game`, `Install`, `LaunchSpec`, `SaveSpec`, `SaveVersion`, `FileEntry`, `RelPath`, `Device`, `CatalogEntry`. An emulated game's ROM path is stored per device on `Install`.
- `StorageBackend::set_pinned`, `delete_version` and `remove_unreferenced_blobs`, and the `Error::NotAllowed` kind. Backends must reject blobs whose bytes do not match their hash.
- `EntryKind::Decomp`. `AssetRule.exec` is a validated `RelPath`, so a catalog cannot point an executable outside the install folder.
- `Event` and `SyncResult` are `#[non_exhaustive]`, so new events can be added without a breaking change.
- Module traits `StorageBackend`, `SaveLocator`, `CatalogSource` and `Runner`, the `Registry`, the `EventBus` and in-memory fakes in `firekeeper_core::testing` (feature `testing`).
- CI on GitHub Actions: formatting, clippy and tests on Linux and Windows, plus a minimum-Rust-version check.

### Fixed

- `saves detect`/`saves set`: "1 of them does not apply" (singular).
- `saves detect`: a similar-name match is no longer one keypress away. The list warns that similar names may be different games; after picking (no "Pick 1-1" with a single candidate) it shows the entry's save locations and asks for an explicit yes. `--pick N` skips the questions and prints a reminder to check the preview. Only `y`/`yes` confirms, so a stray pasted line cancels.
