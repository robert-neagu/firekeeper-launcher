# Testing with real games (step 1.9)

Goal: for each game on the test list, saves back up and restore **byte for byte**, and nothing outside the game's save folders is touched.

**Rule: never point a command that writes (`restore`, `undo`, `prune`) at a real save folder during this test.** Everything below works on copies.

## The test list

Pick one game for each row, together with the maintainer:

| Kind | What it exercises | Game | Save folder (on this PC) |
| --- | --- | --- | --- |
| Native PC game | `<xdgData>`/`<home>` on Linux, `<winAppData>`/`<winDocuments>` on Windows | Stardew Valley (Steam, native Linux) | `~/.config/StardewValley/Saves` |
| Recomp or source port | `<root>` saves next to the executable (or its own data folder) | Sky Recomp | `~/.local/share/skyrecomp/save` |
| Proton game (Linux) | paths inside a Proton prefix | Peggle Deluxe (Steam 3480) | `<prefix>/pfx/drive_c/ProgramData/Steam/Peggle/userdata` |
| Manual-path game | `saves set` with include/exclude patterns | Minecraft Java (official launcher), one world | `~/.minecraft/saves/Mundo nuevo` |

## Fast path: the sandbox cycle

One command copies the save folders into a sandbox and runs the whole cycle on the copies:

```sh
cargo run -p firekeeper-cli -- dev sandbox-cycle "<save folder>" [more folders or files] \
    --title "<game title>" [--detect] [--keep]
```

It runs `firekeeper` against a config, library and storage inside the sandbox, so neither your real save folders nor your real Firekeeper data are written to. The steps, each reported PASS or FAIL:

First it copies the save folders into the sandbox (symlinks are not copied; over 500 MiB needs `--allow-large`). Then:

1. `game add`.
2. With `--detect`: `saves detect` against the manifest.
3. With `--detect`: `saves preview` against the **real** paths. Both only read. Compare the preview with what you expect.
4. `saves set` to the sandbox copies.
5. `saves preview`: the file count matches the copy.
6. `backup` (version 1).
7. A change (a marker file in the first folder, or a line appended to a single file), then `backup` (version 2).
8. `history` shows both versions.
9. `restore` version 1.
10. The files match version 1 byte for byte.
11. `undo`.
12. The files match version 2 again.
13. `prune --dry-run`.
14. `prune`.
15. `history` still has both versions.
16. The original save folders are unchanged (hashed before and after).

Without `--detect`, steps 2 and 3 are left out (14 steps).

The sandbox is deleted when everything passes, and kept when a step fails, or with `--keep`.

## Manual path: one game, step by step

Use this to look at each step yourself. First copy the save folder somewhere temporary, and use a throwaway Firekeeper home:

```sh
cp -r "<save folder>" /tmp/fk-test-saves
export FIREKEEPER_HOME=/tmp/fk-test-home
```

| # | Command | Check |
| --- | --- | --- |
| 1 | `firekeeper game add "<title>" [--root <install dir>] [--proton <compatdata dir>]` | The game is listed by `game list`. |
| 2a | `firekeeper saves detect "<title>"` | Exact match, or sensible candidates. Note what it finds. |
| 2b | `firekeeper saves preview "<title>"` | Lists the real save files and nothing else (no game data, sizes look right). Read-only. |
| 2c | `firekeeper saves set "<title>" /tmp/fk-test-saves --replace` | From here on only the copy is used. Templates printed look portable (`<home>/…`, not a raw temp path, where possible). |
| 3 | `firekeeper backup "<title>"` | "Backed up as version …". `history` shows one version. |
| 4 | Change a save: play in the game with its save folder pointed at the copy, or edit/add a file in `/tmp/fk-test-saves`. | |
| 5 | `firekeeper backup "<title>" --dry-run`, then `backup` | The dry run counts the change correctly; a second version appears. |
| 6 | `firekeeper restore "<title>" <version 1> --dry-run`, then without `--dry-run` | The plan lists exactly the changed files; afterwards the copy matches version 1 (compare with `diff -r` against a copy taken after step 3). |
| 7 | `firekeeper undo <recovery folder>` | The copy matches the state before step 6 again. |
| 8 | `firekeeper prune --dry-run`, then `prune` | Nothing recent is deleted with default settings. |
| 9 | Compare the real save folder with its state before the test | Unchanged. |

## Recording results

For each game, note: the game, kind, Firekeeper version (commit), OS, result of the sandbox cycle, anything `saves preview` got wrong, and any issue found. Issues go to GitHub with the label `1.9`.

Registry saves (`.reg` export under `<registry>`) are done together during this step on Windows and Wine; they are not covered by the sandbox cycle yet.

## Results

| Game | Kind | Commit | OS | Sandbox cycle | Preview | Issues |
| --- | --- | --- | --- | --- | --- | --- |
| Stardew Valley (Steam) | Native PC game | `db6b3a0` | Linux | 16/16 PASS, originals unchanged | Exact manifest match (`<xdgConfig>/StardewValley/Saves`, `<winAppData>` skipped); an empty farm folder correctly lists nothing | `steam_autocloud.vdf` was backed up (now skipped as store bookkeeping); "1 of them do not apply" wording (fixed) |
| Sky Recomp | Recomp | `db6b3a0` | Linux | 14/14 PASS, originals unchanged | Not in the manifest; `saves set` stored `<xdgData>/skyrecomp/save` (save, `skip.dat`, slot thumbnails, 407.7 KiB); the `--replace` guard worked | Detect offered a different game ("Sky Reaper", 88%) one keypress away; "Pick 1-1" with one choice; a pasted next line was read as the answer (all fixed: confirmation with save locations, see `docs/cli.md`) |
| Peggle Deluxe (Steam 3480) | Proton | `3020da0` | Linux | 14/14 PASS, originals unchanged | No exact match: "Peggle Extreme" (90%, a different game) listed above "Peggle" (89%); the confirmation showed the locations before anything was set. `<winProgramData>/Steam/Peggle/userdata` resolved inside the prefix (5 files, 12.5 KiB); the `PopCap Games` location was skipped as not found; the sound cache was left out | None |
| Minecraft Java, world "Mundo nuevo" (13 MB, name with a space) | Manual path | `3020da0` | Linux | 14/14 PASS; manual cycle with `--exclude session.lock --exclude '*_old'` also correct: the edit to an excluded file was not backed up, restore planned only the marker removal and left the excluded file untouched, undo brought the marker back | `<home>/.minecraft/saves/Mundo nuevo` plus both excludes; 35 files, 12.3 MiB, newer world layout found | Suggestions: preview should list excluded files; undo prints the full version ID instead of the short one |
