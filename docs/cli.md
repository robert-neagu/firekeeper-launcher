# The `firekeeper` command-line tool

`firekeeper` backs up and restores game saves on one PC, using a local storage folder. (Syncing through a Firekeeper server comes in a later version.)

Every command that changes files has `--dry-run`, and a restore always copies the files it replaces to a recovery folder first, so it can be undone.

- [Quick start](#quick-start)
- [Naming games and versions](#naming-games-and-versions)
- [Games](#games): `game add`, `game list`, `game remove`
- [Save locations](#save-locations): `saves detect`, `saves set`, `saves preview`
- [Backing up and restoring](#backing-up-and-restoring): `backup`, `history`, `restore`, `undo`
- [Keeping versions](#keeping-versions): `pin`, `unpin`, `prune`
- [Steam](#steam): `steam add`
- [Files and settings](#files-and-settings)
- [Two devices sharing one game](#two-devices-sharing-one-game)

## Quick start

```console
$ firekeeper game add "Lantern Keeper"
Added "Lantern Keeper" (01a23243-797e-7141-b19e-f2bd61892fda).
Next: `firekeeper saves detect 61892fda` or `firekeeper saves set 61892fda <folders>`.

$ firekeeper saves detect "Lantern Keeper"     # look it up in the Ludusavi manifest
$ firekeeper saves preview "Lantern Keeper"    # check the files it found
$ firekeeper backup "Lantern Keeper"
Backed up as version d9780160.
```

Play, then back up again. To go back to an earlier version:

```console
$ firekeeper history "Lantern Keeper"
$ firekeeper restore "Lantern Keeper" d9780160 --dry-run
$ firekeeper restore "Lantern Keeper" d9780160
```

**Trying it out?** Set `FIREKEEPER_HOME` to a temporary folder so the library, settings and backups go there instead of your real data folders:

```sh
export FIREKEEPER_HOME=/tmp/firekeeper-try
```

## Naming games and versions

Wherever a command takes `<game>`, you can give:

- the title, ignoring case: `"lantern keeper"`;
- the **short ID**: the last 8 characters of the game's ID, as shown by `game list` (`61892fda`);
- the full ID.

Versions work the same way: the short ID from `history` (`d9780160`) or the full ID. Short IDs use the *end* of the ID because IDs made close together share their first characters. If a name matches more than one game or version, the command lists them and stops.

## Games

### `game add <title>`

Adds a game to the library.

| Option | Meaning |
| --- | --- |
| `--root <DIR>` | The install folder. Needed when save locations are inside it (`<root>/Saves`). |
| `--proton <DIR>` | The game runs through Proton; `DIR` is its compatibility data folder (the one containing `pfx`). Windows save locations then point inside the prefix. |
| `--wine <DIR>` | The game runs through Wine with this `WINEPREFIX`. |
| `--exe <FILE>`, `--proton-build <DIR>`, `--wine-binary <FILE>` | Stored for the launcher; not used yet. |
| `--id <ID>` | Use an existing game ID, so this device shares the game's history with another one. |

```sh
firekeeper game add "Ember Quest" --root ~/Games/ember-quest
firekeeper game add "Old Windows Game" --proton ~/.steam/steam/steamapps/compatdata/2147483650
```

A title already in the library is refused.

### `game list`

```console
$ firekeeper game list
ID         SAVES        RUNNER     TITLE
61892fda   manual       native     Lantern Keeper
```

`SAVES` shows where the save locations came from: `manifest`, `manual`, or `not set`.

### `game remove <game> [--dry-run]`

Removes the game from the library. **Its backups and save files are not touched**; `game add --id <ID>` brings it back with its history.

## Save locations

Save locations are stored as portable *templates* such as `<xdgData>/Lantern` or `<winDocuments>/My Games/Ember Quest`, so the same game works on another PC, on Windows and Linux, and inside Proton prefixes.

### `saves detect <game>`

Looks the title up in the [Ludusavi manifest](https://github.com/mtkennerly/ludusavi-manifest), a community list of save locations built from PCGamingWiki. The manifest is downloaded on first use and refreshed weekly.

- An exact match (ignoring case, punctuation and ™) is used directly.
- Otherwise similar titles are listed. **A similar name can be a different game** ("Sky Reaper" for "Sky Recomp", "Half-Life" for "Half-Life 2"), so check it. You pick one by number (with a single candidate there is nothing to pick); Firekeeper then shows that entry's save locations and asks `Use these for "<title>"? [y/N]`. Only `y` or `yes` goes ahead; anything else, including an empty line, cancels.
- With `--pick N`, candidate N is used without asking, with a reminder to check `saves preview`. When not on a terminal, `--pick` is required.
- Don't paste several commands after a `saves detect` that may ask: the next pasted line is read as the answer. That cancels safely, but use `--pick N` in scripts and pasted command lists.

| Option | Meaning |
| --- | --- |
| `--pick <N>` | Choose candidate N without being asked. |
| `--replace` | Replace save locations the game already has (otherwise refused). |
| `--offline` | Use the cached manifest only. |

Some manifest locations do not apply on every PC (a Windows path on Linux, for example); they are skipped there.

### `saves set <game> <paths>…`

Sets the save locations to folders or files you choose. Paths are turned into templates where possible (a folder under your home becomes `<home>/…`).

| Option | Meaning |
| --- | --- |
| `--include <GLOB>` | Only sync files matching this pattern. Repeatable. |
| `--exclude <GLOB>` | Never sync files matching this pattern. Repeatable. |
| `--replace` | Replace save locations the game already has. |

Patterns are matched against a file's path inside the save folder, with `/`:

- a pattern without `/` matches the file name at any depth: `*.bak` excludes `a.bak` and `slot1/a.bak`;
- a pattern with `/` starts at the save folder: `slot1/*.sav`;
- `*` and `?` never cross `/`; `**` does: `slot1/**/*.sav`;
- matching is case-sensitive, and exclude always wins.

```console
$ firekeeper saves set "Lantern Keeper" ~/.local/share/Lantern --exclude '*.bak'
Save locations for "Lantern Keeper":
  <xdgData>/Lantern
  exclude *.bak
Saved. Check the files with `firekeeper saves preview`.
```

### `saves preview <game>`

Lists the files a backup would include, and anything skipped (missing folders, locations that do not apply on this PC, symlinks, leftovers of an interrupted restore, Steam Cloud's `steam_autocloud.vdf`, which is never synced, and files your `--include`/`--exclude` patterns leave out, shown as "excluded by pattern": the first 20 by name, then a count). Read-only.

```console
$ firekeeper saves preview "Lantern Keeper"
         2 B  /home/you/.local/share/Lantern/options.ini
         2 B  /home/you/.local/share/Lantern/slot1/save.dat
2 file(s), 4 B in total.
```

More than 500 MiB gets a warning: that usually means the locations include game data, not just saves.

## Backing up and restoring

### `backup <game> [--dry-run]`

Makes a new version from the current save files. Only files the storage does not have yet are uploaded.

```console
$ firekeeper backup "Lantern Keeper" --dry-run
0 added, 1 changed, 0 removed, 1 unchanged; 1 new blob(s), 2 B.
Dry run: nothing was uploaded.
$ firekeeper backup "Lantern Keeper"
0 added, 1 changed, 0 removed, 1 unchanged; 1 new blob(s), 2 B.
Backed up as version 50cc6100.
```

- Nothing changed since the last backup: nothing is made.
- **The latest backup is newer than what this PC last synced** (another device backed up in the meantime): the backup is refused, so it cannot overwrite that newer version. Restore it first; your current files are copied to the recovery folder before anything changes.

### `history <game>`

```console
$ firekeeper history "Lantern Keeper"
VERSION    CREATED                         DEVICE        FILES       SIZE  NOTES
50cc6100   2026-12-01T15:40:12.565408126Z  this device       2        4 B  latest, synced here
d9780160   2026-12-01T15:40:12.554344673Z  this device       2        4 B
```

`latest` is the newest version; `synced here` is the one this PC last backed up or restored; `pinned` versions are never pruned.

### `restore <game> [version]`

Restores a version: the latest if none is given. The save folders are made to match it exactly.

| Option | Meaning |
| --- | --- |
| `--dry-run` | Show what would change. |
| `--keep-extra` | Keep local files the version does not contain, instead of removing them. |
| `--yes` | Don't ask before replacing changes that were never backed up. |

```console
$ firekeeper restore "Lantern Keeper" d9780160 --dry-run
Restoring version d9780160:
  overwrite /home/you/.local/share/Lantern/slot1/save.dat
  (1 file(s) already match)

1 file(s) changed since your last backup and would be replaced:
  /home/you/.local/share/Lantern/slot1/save.dat
Copies go to a recovery folder in /home/you/.local/share/firekeeper/recovery first; `firekeeper undo` brings them back.
Dry run: nothing was changed.
```

What a restore guarantees:

- **Every file it replaces or removes is copied to a new recovery folder first.** The output ends with the `firekeeper undo …` command for it.
- If local files changed since your last backup, it lists them and asks before going on (on a terminal), or needs `--yes`.
- It only writes inside the game's save locations, never through a symlink, and refuses names Windows cannot store when the game runs on Windows or under Proton or Wine. If anything is wrong, it lists the problems and changes nothing.
- Files are downloaded and checked first, then swapped in. If something fails halfway, everything already changed is put back.

Restoring an **older** version: your next backup makes it the latest version again (on top of the newer ones, which stay in the history).

### `undo <recovery> [--dry-run] [--force]`

Puts back the files a restore replaced, using the recovery folder it printed (its path, or just its name). The undo itself also saves the current files first, so an undo can be undone.

For safety, undo only accepts recovery folders inside the recovery folder root, and only writes where the game's current save locations reach. `--force` overrides both (for example after you changed the save locations on purpose), with a warning. It never writes through a symlink or outside the folder each file was restored into.

## Keeping versions

### `pin <game> <version>` and `unpin <game> <version>`

A pinned version is never deleted by `prune`.

### `prune [game] [--dry-run]`

Deletes old versions and recovery folders, for one game or all of them. It always keeps:

- the latest version and every pinned version;
- the newest `keep_last` versions (default 20);
- the newest version of each day for `keep_daily_days` days (default 30);
- recovery folders among the newest `keep_last` for each game (default 10) or younger than `max_age_days` (default 30), and always each game's newest one.

Then it removes stored files no version uses any more. Pruning only happens when you run this command.

```console
$ firekeeper prune --dry-run
Lantern Keeper: would delete 0 version(s) and 0 recovery folder(s)
Dry run: nothing was deleted.
```

## Steam

### `steam add <game> [--dry-run]`

Adds the game to Steam as a non-Steam shortcut that runs `firekeeper launch <game ID>`, so starting it from Steam (also in Steam Deck Game Mode) syncs its saves around every session. Running it again for the same game updates its shortcut instead of adding a second one.

```console
$ firekeeper steam add "Lantern Keeper" --cover ~/Pictures/lantern-cover.png --dry-run
Add "Lantern Keeper" in /home/you/.local/share/Steam/userdata/12345678/config/shortcuts.vdf (Steam account 12345678):
  Exe            "/home/you/bin/firekeeper"
  Start in       "/home/you/bin"
  Launch options launch 01a23243-797e-7141-b19e-f2bd61892fda
  App ID         3171395219
  artwork        /home/you/Pictures/lantern-cover.png → /home/you/.local/share/Steam/userdata/12345678/config/grid/3171395219p.png
Dry run: nothing was written.
```

| Option | Meaning |
| --- | --- |
| `--steam-dir <DIR>` | Steam's folder (the one holding `userdata`). Found on its own in `~/.steam/steam`, `~/.local/share/Steam` (also the Steam Deck), `~/.steam/debian-installation`, the Flatpak's folder, or `Program Files (x86)\Steam` on Windows. |
| `--steam-user <ID>` | The Steam account's number in `userdata`, when several accounts use this PC. |
| `--cover`, `--wide`, `--hero`, `--logo`, `--icon <FILE>` | Images (`.png`, `.jpg`, `.ico`) copied into Steam's `grid` folder for the shortcut. |
| `--dry-run` | Show the shortcut and the files it would write. |

- **Steam must be closed** (Steam menu → Exit; on a Steam Deck, in Desktop Mode). Steam rewrites `shortcuts.vdf` from memory while it runs, which would undo the change, so `steam add` refuses while it runs.
- Before writing, the old file is copied to `shortcuts.vdf.firekeeper-<time>.bak` next to it. Every other shortcut is left exactly as it was.
- The shortcut runs the `firekeeper` program that ran `steam add`, so use an installed copy, not one in a build folder. A `--home` you used is passed on.
- **Flatpak Steam** runs the shortcut inside its sandbox, so it starts Firekeeper through `flatpak-spawn --host`, which needs `flatpak override --user --talk-name=org.freedesktop.Flatpak com.valvesoftware.Steam` once.

## Files and settings

| What | Where (Linux) | Where (Windows) |
| --- | --- | --- |
| Settings | `~/.config/firekeeper/config.toml` | `%APPDATA%\firekeeper\config.toml` |
| Library | `~/.local/share/firekeeper/library.json` | `%APPDATA%\firekeeper\library.json` |
| Backups | `~/.local/share/firekeeper/storage/` | `%APPDATA%\firekeeper\storage\` |
| Recovery folders | `~/.local/share/firekeeper/recovery/` | `%APPDATA%\firekeeper\recovery\` |
| Manifest cache | `~/.cache/firekeeper/manifest/` | `%LOCALAPPDATA%\firekeeper\manifest\` |

With `--home DIR` or `FIREKEEPER_HOME=DIR`, everything goes under `DIR` instead.

`config.toml` is optional; every setting has a default. Unknown keys are an error, so typos are caught.

```toml
[storage]
backend = "local"                 # the only backend so far
path = "/mnt/backup/firekeeper"   # default: <data folder>/storage

[recovery]
path = "/mnt/backup/recovery"     # default: <data folder>/recovery
keep_last = 10                    # recovery folders kept per game…
max_age_days = 30                 # …plus every one younger than this

[retention]
keep_last = 20                    # versions always kept per game…
keep_daily_days = 30              # …plus the newest of each day for this long
```

## Two devices sharing one game

Until server sync arrives, two PCs can share a storage folder (for example on a network drive) by pointing `[storage] path` at it on both. Give the game the same ID on both:

```sh
# PC 1
firekeeper game add "Ember Quest" --root ~/Games/ember-quest     # prints the ID
# PC 2
firekeeper game add "Ember Quest" --root D:/Games/ember-quest --id <ID from PC 1>
firekeeper restore "Ember Quest"
```

Use the same `saves detect` result or install-relative locations (`<root>/…`) on both, so the templates match. Don't run Firekeeper on both PCs at the same moment against a shared folder: the local storage is meant for one process at a time.
