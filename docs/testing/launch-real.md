# Testing `firekeeper launch` with real games

Steps 3.1 to 3.3 (runners, the launch wrap, pending saves) are tested automatically with fake games. This checklist tries them with two real games on the laptop (Kubuntu), using the **local backend** (no server):

| Game | Runner | Why |
| --- | --- | --- |
| Stardew Valley (Steam, native Linux) | native | A launcher script that starts the real game, so the process tree matters |
| Peggle Deluxe (Steam app 3480) | Proton | `wineserver` and Wine's services linger after the game closes |

What is checked:

1. `launch` waits for the whole game and only then backs up, and it does not wait for Wine's leftovers.
2. A session makes exactly one new version; a session that saves nothing makes none.
3. Playing **outside** Firekeeper (from Steam) becomes a pending save, which `launch` asks about before starting.
4. While a game runs through `launch`, `watch` does not mistake it for an outside change.

On one PC with the local backend there is never a newer backup from elsewhere, so `launch` never restores over the real saves in these steps. The only choices made on pending saves here are the safe ones (overwrite cloud, keep both), which keep the files on disk as they are. **If a check fails, stop** and see [Something went wrong](#something-went-wrong).

## Before you start

**Build.** `launch`, `pending` and `watch` are not on `main` yet. Build the CLI from the top of their stack, `draft/3.3-pending` (#20), and note the commit:

```sh
cd ~/Apps/firekeeper-launcher
git checkout draft/3.3-pending && git pull
git rev-parse --short HEAD
cargo build --release -p firekeeper-cli
alias firekeeper="$HOME/Apps/firekeeper-launcher/target/release/firekeeper"
```

**A Firekeeper home for this test only**, so nothing mixes with `~/fk-1.9-home`. The local backend is the default, so no `config.toml` is needed:

```sh
export FIREKEEPER_HOME="$HOME/fk-launch-home"
export BK="$HOME/fk-launch-handbackup"
export STEAM="$HOME/.steam/debian-installation"
firekeeper game list           # empty
```

Every terminal used for the test needs these lines and the alias again.

**Steam Cloud and Stardew.** Stardew Valley syncs through Steam Cloud. A session started by Firekeeper does not go through Steam, so the next start from Steam may show a cloud conflict dialog. For the length of the test, turn it off: Steam → Stardew Valley → Properties → General → *Keep game saves in the Steam Cloud* off. Turn it back on afterwards. Peggle has no Steam Cloud.

**Steam stays running.** Peggle's copy checks for Steam, and Proton expects Steam's files. Firekeeper reads nothing from Steam except the Proton build and the Steam folder path, and writes nothing there.

## 1. Hand backups

With both games closed:

```sh
export SDV="$HOME/.config/StardewValley/Saves"
export PEG="$STEAM/steamapps/compatdata/3480/pfx/drive_c/ProgramData/Steam/Peggle/userdata"
ls -la "$SDV" "$PEG"           # stop if either is missing

mkdir -p "$BK"
mkdir "$BK/stardew-before" && cp -a "$SDV/." "$BK/stardew-before"
mkdir "$BK/peggle-before" && cp -a "$PEG/." "$BK/peggle-before"
diff -rq "$SDV" "$BK/stardew-before" && echo "STARDEW COPY IDENTICAL"
diff -rq "$PEG" "$BK/peggle-before" && echo "PEGGLE COPY IDENTICAL"
tar -C "$(dirname "$SDV")" -czf "$BK/stardew-before.tar.gz" "$(basename "$SDV")"
tar -C "$(dirname "$PEG")" -czf "$BK/peggle-before.tar.gz" "$(basename "$PEG")"
```

Stop unless both print IDENTICAL. `mkdir` without `-p` refuses to run twice, so these copies are never overwritten.

## 2. Add the games

**Stardew Valley.** Steam starts it with the `StardewValley` script in the install folder:

```sh
ls "$STEAM/steamapps/common/Stardew Valley/StardewValley"
firekeeper game add "Stardew Valley" --exe "$STEAM/steamapps/common/Stardew Valley/StardewValley"
firekeeper saves detect "Stardew Valley"          # exact match, <xdgConfig>/StardewValley/Saves
firekeeper saves preview "Stardew Valley"         # the farm folders; no steam_autocloud.vdf
```

**Peggle Deluxe.** Find the Proton build Steam uses for it. Steam records it in the prefix:

```sh
head -n 5 "$STEAM/steamapps/compatdata/3480/config_info"     # a line ends in .../Proton <version>/files/...
ls "$STEAM/steamapps/common/" | grep -i proton
export PROTON="$STEAM/steamapps/common/Proton <version>"    # the folder holding the `proton` script
ls "$PROTON/proton"
ls "$STEAM/steamapps/common/Peggle Deluxe/"                 # find the .exe (Peggle.exe)

firekeeper game add "Peggle Deluxe" \
  --proton "$STEAM/steamapps/compatdata/3480" \
  --proton-build "$PROTON" \
  --exe "$STEAM/steamapps/common/Peggle Deluxe/Peggle.exe"
firekeeper saves detect "Peggle Deluxe"           # pick "Peggle", not "Peggle Extreme"
firekeeper saves preview "Peggle Deluxe"          # about 5 files, 12 KiB
```

**Check:** `firekeeper game list` shows both, with runners `native` and `proton`.

## 3. Dry runs

```sh
firekeeper launch "Stardew Valley" --dry-run
firekeeper launch "Peggle Deluxe" --dry-run
```

**Check:** each says "Saves are up to date" (there are no backups yet), then "Would start … with the native/proton runner" and "Dry run: nothing was changed or started". Nothing starts.

## 4. First real launch: Stardew Valley

```sh
time firekeeper launch "Stardew Valley"
```

1. The game opens. Load the farm, sleep one day (the game saves), and quit to the desktop.
2. While it runs, in a second terminal (same exports and alias):

   ```sh
   ls "$FIREKEEPER_HOME/data/running/"      # one file: the game's ID
   firekeeper watch --once                  # prints nothing about Stardew
   ```

3. After quitting, the first terminal should say within a second or two "Stardew Valley exited", then "Backed up as version …".

**Checks:**
- **The game was not reported as exited while still open.** If "exited" appears while the game is running, the launcher script handed the game to a process outside the tree (for example by restarting through Steam). Note it and stop.
- `firekeeper history "Stardew Valley"` shows one version.
- `ls "$FIREKEEPER_HOME/data/running/"` is empty again.

Now launch again, and quit **from the title screen without loading** a save:

```sh
firekeeper launch "Stardew Valley"
```

**Check:** "Nothing to back up: the saves match the latest backup." `history` still shows one version.

## 5. Peggle through Proton: the wineserver check

```sh
time firekeeper launch "Peggle Deluxe"
```

Play one level, quit Peggle from its menu, and as soon as the window closes, in the second terminal:

```sh
pgrep -a wineserver; pgrep -af 'services.exe|winedevice|explorer.exe'
```

**Checks:**
- The first terminal reports "Peggle Deluxe exited" within about a second of the window closing, **even while `wineserver` or Wine's services are still listed** (they usually go away within a few seconds). Note how long `time` says the whole launch took, compared with how long you played.
- Then "Backed up as version …", and `history "Peggle Deluxe"` shows one version.
- If `launch` instead waits until `wineserver` is gone (or forever), note the `pgrep` output: there is a helper process the list does not know yet.
- Also note: did the game start at all through `proton run` with Steam running? If Peggle complains about Steam or refuses to start, stop and note the message.

## 6. Pending saves: playing outside Firekeeper

**Stardew Valley, from Steam.** Start Stardew from the Steam library (not through Firekeeper), sleep one day, quit. Then:

```sh
firekeeper watch --once        # "Pending save: Stardew Valley changed outside Firekeeper."
firekeeper pending             # lists it
firekeeper launch "Stardew Valley"
```

`launch` shows the choice before starting the game. **Pick 1, overwrite cloud.** Your files on disk stay as they are and are backed up as the latest version. Then the game starts. Quit from the title screen.

**Checks:** the prompt appeared before the game started; after choosing, "Backed up as version …"; `firekeeper pending` says "No pending saves"; `history` shows a new version.

**Peggle, from Steam, then keep both.** Start Peggle from Steam, play a level, quit. Then:

```sh
firekeeper pending                         # notices Peggle
firekeeper pending resolve "Peggle Deluxe" keep-both --dry-run
firekeeper pending resolve "Peggle Deluxe" keep-both
firekeeper history "Peggle Deluxe"
```

**Checks:** the dry run changes nothing. The real one says it pinned the earlier version and backed up this PC's files; `history` shows the older version as `pinned` and the new one as `latest`; `pending` is empty.

**Cancel.** Play Peggle from Steam once more, quit, then:

```sh
firekeeper launch "Peggle Deluxe"          # press Enter at the prompt
```

**Check:** "cancelled", the game does not start, and `firekeeper pending` still lists Peggle. Resolve it with `firekeeper pending resolve "Peggle Deluxe" overwrite-cloud`.

**The save files on disk were never changed by Firekeeper in this section:**

```sh
mkdir "$BK/peggle-end" && cp -a "$PEG/." "$BK/peggle-end"
firekeeper restore "Peggle Deluxe" --dry-run      # "Nothing to change" or only "already match"
```

## 7. Firekeeper stopped mid-game (optional)

Start `firekeeper launch "Peggle Deluxe"` and play a level. While the game is still open, stop **only Firekeeper** from the second terminal (closing the terminal window could also hang up the game while it writes its save):

```sh
pkill -f 'release/firekeeper launch'
```

Quit the game normally. Then:

```sh
firekeeper pending       # Peggle is pending: the session's backup never ran
firekeeper pending resolve "Peggle Deluxe" overwrite-cloud
```

This is the known gap from the last report: the changes are not lost, they come back as a pending save.

## Something went wrong

Stop and run no more Firekeeper commands. Keep the evidence, then put the hand copy back (game closed):

```sh
mv "$SDV" "$SDV.broken-$(date +%s)" && mkdir "$SDV" && cp -a "$BK/stardew-before/." "$SDV"
mv "$PEG" "$PEG.broken-$(date +%s)" && mkdir "$PEG" && cp -a "$BK/peggle-before/." "$PEG"
```

Only the game you were testing needs this. Every file Firekeeper replaced is also in `$FIREKEEPER_HOME/data/recovery/`, and files kept by "keep both" are in `$FIREKEEPER_HOME/data/pending/`.

## Afterwards

- Turn Steam Cloud back on for Stardew Valley.
- Keep `~/fk-launch-handbackup` until you are sure; remove `~/fk-launch-home` when the results are written down.

## Results

| Step | Check | Stardew | Peggle | Notes |
| --- | --- | --- | --- | --- |
| 3 | Dry run starts nothing | | | |
| 4 / 5 | Not reported as exited while open | | | |
| 5 | Exit reported despite lingering `wineserver` | — | | `time`: |
| 4 / 5 | One version per session; none for a session without saving | | | |
| 4 | `watch` ignores a game running through `launch` | | — | |
| 6 | Outside play becomes pending; prompt before starting | | | |
| 6 | overwrite cloud / keep both / cancel behave as described | | | |
| 6 | Save files on disk untouched by Firekeeper | | | |

Commit: ______  Proton build: ______  Date: ______
