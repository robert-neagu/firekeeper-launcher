# The `firekeeper` command-line tool

`firekeeper` backs up and restores game saves, either in a local storage folder or on your own Firekeeper server, which lets several PCs share a game's saves.

Every command that changes files has `--dry-run`, and a restore always copies the files it replaces to a recovery folder first, so it can be undone.

- [Quick start](#quick-start)
- [Naming games and versions](#naming-games-and-versions)
- [Games](#games): `game add`, `game list`, `game remove`
- [Save locations](#save-locations): `saves detect`, `saves set`, `saves preview`
- [Backing up and restoring](#backing-up-and-restoring): `backup`, `history`, `restore`, `undo`
- [Playing](#playing): `launch`
- [Pending saves](#pending-saves): `pending`, `pending resolve`, `watch`
- [Keeping versions](#keeping-versions): `pin`, `unpin`, `prune`
- [Using a Firekeeper server](#using-a-firekeeper-server): `pair`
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
| `--exe <FILE>` | The program `launch` starts (for Proton and Wine, the Windows `.exe`). |
| `--proton-build <DIR>`, `--wine-binary <FILE>` | The Proton build folder (with the `proton` script), or the `wine` to use instead of the one on `PATH`. |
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

Lists the files a backup would include, and anything skipped (missing folders, locations that do not apply on this PC, symlinks, leftovers of an interrupted restore, and Steam Cloud's `steam_autocloud.vdf`, which is never synced). Read-only.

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

## Playing

### `launch <game> [--offline] [--dry-run] [-- <game arguments>]`

Plays a game with its saves synced around it, so you never have to remember `restore` and `backup`:

1. **Before:** compares the save files with the latest backup.
   - Nothing new anywhere: the game starts.
   - Another PC backed up since this one last synced, and nothing changed here: that backup is restored first (your current files go to a recovery folder, as with `restore`).
   - Your files changed **outside Firekeeper** (you played without it, or copied files in), or changed here *and* another PC backed up: that is a [pending save](#pending-saves), and `launch` asks what to do first. Without a terminal (from a Steam shortcut, for example) it plays anyway, which keeps both: nothing is lost and you decide later. `--pending <choice>` answers in advance.
   - Changes Firekeeper made itself but could not upload (an offline session): the game starts, and they are included in the backup afterwards.
2. **Plays:** starts the game with its runner (native, Proton or Wine) and waits until it *and every process it started* have exited, so launchers that start the game and quit are handled. On Linux, Wine's helper processes (`wineserver` and others) that linger after the game closes are not waited for.
3. **After:** backs up the save files, as `backup` would.

```console
$ firekeeper launch "Lantern Keeper"
A newer backup (50cc6100, made 2026-12-01T15:40:12Z) is restored first.
Restoring version 50cc6100:
  overwrite /home/you/.local/share/Lantern/slot1/save.dat
  ...
Starting Lantern Keeper. Keep this window open: the saves are backed up when it exits.
Lantern Keeper exited (code 0).
0 added, 1 changed, 0 removed, 1 unchanged; 1 new blob(s), 2 B.
Backed up as version 7c1e9a02.
```

**Another PC playing.** With a server, `launch` marks the game as being played on this PC until the backup is done. If another PC is marked as playing it, you get a warning naming that PC, and the game starts anyway: that PC may have crashed. Quit the game there first if it is really running, or both sessions' saves will conflict.

**Offline.** If the server cannot be reached, the game starts anyway ("Playing offline") and the backup is tried again when it exits; if the server is still away, the saves stay on this PC and the next `launch` or `backup` uploads them. `--offline` skips the server entirely, before and after.

Arguments after `--` go to the game. `--dry-run` shows what would be restored and what would be started, without doing either. A game without save locations still launches, without syncing.

## Pending saves

A save is *pending* when its files on this PC changed outside Firekeeper: they differ from the latest backup this PC synced *and* from how Firekeeper last left them. Firekeeper never decides what happens to it on its own. The choices:

| Choice | What happens |
| --- | --- |
| `overwrite-cloud` | This PC's files are backed up as the latest version. The previous one stays in the history. |
| `overwrite-local` | The latest backup is restored; this PC's files go to a recovery folder first (`undo` brings them back). |
| `keep-both` | Nothing is lost and nothing is decided. If no other PC backed up meanwhile, this PC's files are backed up on top and the previous backup is **pinned**. Otherwise the latest backup is restored and this PC's files are **kept aside** in the data folder's `pending/` (never pruned); the save stays pending until you choose again. |
| `cancel` | Nothing changes. |

`overwrite-cloud` on a save kept aside first puts those files back (your current ones go to a recovery folder), then backs them up. `overwrite-local` on it moves the kept files to the recovery folder, where `undo` can still bring them back.

### `pending`

Lists pending saves, after checking every game for new ones.

```console
$ firekeeper pending
Lantern Keeper (noticed 2026-12-02T18:20:11Z)
  The save files on this PC changed outside Firekeeper.

Decide with `firekeeper pending resolve <game> overwrite-cloud|overwrite-local|keep-both`.
```

### `pending resolve <game> <choice> [--dry-run]`

Carries out one of the choices above.

### `watch [--interval SECONDS] [--once]`

Watches every game's save files for changes made outside Firekeeper and records them as pending saves. A change counts once the files have stayed the same for one whole interval (default 30 seconds), so a game still writing is not interrupted. Games being played through `firekeeper launch` are skipped. `--once` looks a single time and exits, for scripts and timers. Watching works by reading the save folders at each interval, not by file system events.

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

## Using a Firekeeper server

With a [Firekeeper server](server.md), every PC backs up to and restores from the same place. Pair each PC once.

### `pair <url> <code> [--name NAME] [--token-file FILE] [--insecure] [--dry-run]`

The server's owner starts pairing (see [the server guide](server.md#pair-a-device)) and gets a 6-digit code, valid for 10 minutes. On the PC:

```console
$ firekeeper pair https://saves.example.com 123456 --dry-run
https://saves.example.com is reachable.
Would pair this device as "deck" with code 123456, store its token
in the OS keychain, and make config.toml use this server:
  writes [storage] to /home/you/.config/firekeeper/config.toml
Dry run: the code was not used and nothing was changed.
$ firekeeper pair https://saves.example.com 123456
Paired as "deck". The device token is in the OS keychain.
config.toml now uses https://saves.example.com.
```

- The device's name on the server defaults to its hostname; choose another with `--name`.
- The token is kept in the OS keychain (Secret Service on Linux, Credential Manager on Windows), never in `config.toml`.
- **No keychain?** A Steam Deck in Game Mode, for example, may have no unlocked keychain. Use `--token-file FILE` (an absolute path, such as `~/.config/firekeeper/token.json`) to keep the token in that file instead; it is saved as `[storage] token_file`. On Linux the file is readable by you only (mode 0600) and is set back to that whenever Firekeeper writes it; on Windows it inherits your user folder's permissions. Anyone who can read the file can use the token, so keep it out of shared and synced folders. Every command that uses it prints a note saying so.
- **HTTPS only**, except to this computer: `http://` is accepted for `localhost`, `127.x.x.x` and `[::1]`. For any other plain `http://` address, `pair` refuses unless you add `--insecure`, and then prints a warning: the code and token cross the network unencrypted. The server has the same rule (`--insecure-local`).
- `config.toml` gets `[storage] backend = "server"` and the `url`. If the file already has a `[storage]` section, it is left as it is and the lines to set are printed instead.
- A dry run only checks that the server answers; the code stays unused.

Then use the same commands as before. To share a game between PCs, give it the same ID on each (`game add --id`, see [below](#two-devices-sharing-one-game)). A backup is refused when another PC backed up a newer version this PC has not restored yet, so one PC can never overwrite another's progress by accident.

If the server's owner revokes a PC, or the server is reset, its commands fail with "This device is no longer paired"; pair it again with a new code.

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
backend = "local"                 # "local" (default) or "server"
path = "/mnt/backup/firekeeper"   # local: default <data folder>/storage
# url = "https://saves.example.com"  # server: set by `firekeeper pair`
# token_file = "/home/deck/.config/firekeeper/token.json"  # server: instead of the keychain

[recovery]
path = "/mnt/backup/recovery"     # default: <data folder>/recovery
keep_last = 10                    # recovery folders kept per game…
max_age_days = 30                 # …plus every one younger than this

[retention]
keep_last = 20                    # versions always kept per game…
keep_daily_days = 30              # …plus the newest of each day for this long
```

## Two devices sharing one game

Pair both PCs with the same server, or (without a server) point `[storage] path` at one shared folder, for example on a network drive. Give the game the same ID on both:

```sh
# PC 1
firekeeper game add "Ember Quest" --root ~/Games/ember-quest     # prints the ID
# PC 2
firekeeper game add "Ember Quest" --root D:/Games/ember-quest --id <ID from PC 1>
firekeeper restore "Ember Quest"
```

Use the same `saves detect` result or install-relative locations (`<root>/…`) on both, so the templates match. With a shared folder, don't run Firekeeper on both PCs at the same moment: the local storage is meant for one process at a time. A server has no such limit.
