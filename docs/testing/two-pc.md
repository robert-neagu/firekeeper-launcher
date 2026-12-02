# Gate M2 by hand: two PCs, one server, one real game

Gate M2 is passed when two PCs sync one game through a Firekeeper server using the CLI. The automatic test (`cli/tests/server.rs`) already does this on one machine. This checklist does it for real:

- **Server:** the home server, in Docker, reached through a Cloudflare Tunnel.
- **PCs:** the laptop (Kubuntu) and the gaming PC.
- **Game:** Peggle Deluxe (Steam app 3480, through Proton). It has different progress on each PC and no Steam Cloud, so Firekeeper is the only thing syncing it.

Real save folders are written to in this test: the restore on each PC replaces Peggle's save files. Hand backups come first, and each step says what to check before going on. **If a check fails, stop** and keep everything as it is (see [Something went wrong](#something-went-wrong)).

- [Before you start](#before-you-start)
- [1. Server](#1-server)
- [2. Hand backups on both PCs](#2-hand-backups-on-both-pcs)
- [3. Firekeeper on both PCs](#3-firekeeper-on-both-pcs)
- [4. Pair both PCs](#4-pair-both-pcs)
- [5. Add Peggle on both PCs](#5-add-peggle-on-both-pcs)
- [6. Choose which progress wins](#6-choose-which-progress-wins)
- [7. First sync: the winner's progress to the other PC](#7-first-sync-the-winners-progress-to-the-other-pc)
- [8. And back](#8-and-back)
- [9. The refusal check](#9-the-refusal-check)
- [Something went wrong](#something-went-wrong)
- [Results](#results)

## Before you start

**One build everywhere.** Build the server image and the CLI from the same commit. It needs the server backend and `firekeeper pair` (#14); until that is on `main`, use the top of the server stack (`draft/2.8-zstd-blobs`, #15). Note the commit:

```sh
git -C ~/Apps/firekeeper-launcher rev-parse --short HEAD
```

**Names used below.** Replace them once:

| Name | Meaning |
| --- | --- |
| `saves.example.com` | The server's public hostname on Cloudflare |
| **W** | The PC whose Peggle progress wins at first (chosen in step 6) |
| **L** | The other PC; its progress is replaced (and kept, see step 6) |

**Close Peggle** on both PCs before every Firekeeper command that changes files. Steam can stay open.

## 1. Server

On the home server:

```sh
git clone https://github.com/robert-neagu/firekeeper-launcher.git
cd firekeeper-launcher
git checkout <commit from above>
```

In `server/docker-compose.yml`:

- set `FIREKEEPER_PUBLIC_URL` to `https://saves.example.com`;
- change the port line to `"127.0.0.1:8710:8710"`, so the server is reachable only through the tunnel and not as plain HTTP on the LAN (if `cloudflared` runs on the same host).

Then:

```sh
docker compose -f server/docker-compose.yml up -d --build
docker compose -f server/docker-compose.yml logs | grep -i setup     # the one-time setup link
```

Point the tunnel at it (`~/.cloudflared/config.yml`; `docs/server.md` in the same build has the details):

```yaml
ingress:
  - hostname: saves.example.com
    service: http://localhost:8710
  - service: http_status:404
```

**Checks**, from the laptop:

```sh
curl -fsS https://saves.example.com/api/v1/health
# {"status":"ok","version":"0.1.0"}
```

Open the setup link and choose the owner password. If the page answers **`https_required`**, the tunnel is not sending `X-Forwarded-Proto: https`: stop here, and we fix that first. Do not use `--insecure-local` with a public hostname.

If `curl` gets a Cloudflare HTML page (403 or a challenge) instead of JSON, a Cloudflare security feature is in the way: Cloudflare Access, Bot Fight Mode or a WAF rule. The CLI cannot pass a browser login, so `/api/` must be reachable without one.

## 2. Hand backups on both PCs

On **each** PC, with Peggle closed. Find the Proton prefix first: it is `steamapps/compatdata/3480` in the Steam library that holds Peggle (`~/.steam/debian-installation/steamapps/compatdata/3480` on a Debian-packaged Steam, `~/.local/share/Steam/steamapps/compatdata/3480` on most others).

```sh
export PREFIX="$HOME/.steam/debian-installation/steamapps/compatdata/3480"   # adjust
export SAVE="$PREFIX/pfx/drive_c/ProgramData/Steam/Peggle/userdata"
export BK="$HOME/fk-m2-handbackup"
ls -la "$SAVE"                 # 5 or so small files; stop if the folder is missing

mkdir -p "$BK"
mkdir "$BK/peggle-before" && cp -a "$SAVE/." "$BK/peggle-before"
diff -rq "$SAVE" "$BK/peggle-before" && echo "HAND COPY IDENTICAL"
tar -C "$(dirname "$SAVE")" -czf "$BK/peggle-before.tar.gz" "$(basename "$SAVE")"
```

Stop unless it prints `HAND COPY IDENTICAL`. `mkdir` without `-p` refuses to run twice, so an earlier copy is never overwritten or nested.

**On a Windows gaming PC** the save folder is `C:\ProgramData\Steam\Peggle\userdata`. Copy it with Explorer to a folder of your own, and compare with `fc /b` per file or a tool such as WinMerge. The Firekeeper commands below are the same, without `--proton`.

## 3. Firekeeper on both PCs

Build the CLI from the same commit, and give this test a Firekeeper home of its own, so it does not mix with `~/fk-1.9-home` or a future real one:

```sh
cd ~/Apps/firekeeper-launcher && git checkout <commit> && cargo build --release -p firekeeper-cli
alias firekeeper="$HOME/Apps/firekeeper-launcher/target/release/firekeeper"
export FIREKEEPER_HOME="$HOME/fk-m2-home"
firekeeper game list           # empty
```

Every terminal used for this test needs `PREFIX`, `SAVE`, `BK`, `FIREKEEPER_HOME` and the alias again.

## 4. Pair both PCs

The owner starts one pairing per PC; each code works once, for 10 minutes. From either PC:

```sh
SERVER=https://saves.example.com
read -rs -p "Owner password: " PW; echo
SESSION=$(curl -fsS -X POST "$SERVER/api/v1/owner/login" -H 'content-type: application/json' \
  -d "{\"password\":\"$PW\"}" | jq -r .session); unset PW
curl -fsS -X POST "$SERVER/api/v1/pair/start" -H "authorization: Bearer $SESSION"   # code for W
curl -fsS -X POST "$SERVER/api/v1/pair/start" -H "authorization: Bearer $SESSION"   # code for L
```

On each PC, with its own code:

```sh
firekeeper pair https://saves.example.com <code> --name "laptop" --dry-run   # only checks the server
firekeeper pair https://saves.example.com <code> --name "laptop"             # "gaming-pc" on the other
```

**Check:** "Paired as …", and `cat "$FIREKEEPER_HOME/config.toml"` shows `backend = "server"` with the URL.

If storing the token fails (KWallet's Secret Service is off, or a Steam Deck in Game Mode), pair with a token file instead: add `--token-file "$FIREKEEPER_HOME/token.json"` (owner-only, and every command then prints a note saying so).

## 5. Add Peggle on both PCs

**On W first:**

```sh
firekeeper game add "Peggle Deluxe" --proton "$PREFIX"      # note the ID it prints
firekeeper saves detect "Peggle Deluxe"
```

Detect lists similar titles. **Pick "Peggle", not "Peggle Extreme"** (a different game listed first, as in step 1.9), and say yes only if the save location shown is `<winProgramData>/Steam/Peggle/userdata`.

```sh
firekeeper saves preview "Peggle Deluxe"
```

**Check:** the same files as `ls "$SAVE"`, about 12 KiB, and nothing from the game install.

**On L**, with W's game ID, so both share one history:

```sh
firekeeper game add "Peggle Deluxe" --proton "$PREFIX" --id <ID from W>
firekeeper saves detect "Peggle Deluxe"                      # same pick
firekeeper saves preview "Peggle Deluxe"
```

**Check:** `firekeeper game list` on both shows the same short ID, and `saves detect` printed the same location line on both.

## 6. Choose which progress wins

Both PCs have their own Peggle progress, and after the first sync both have the same. Decide now which one continues:

1. Open Peggle on each PC and note the progress: levels cleared in Adventure, unlocked masters, Challenge results. Quit.
2. The PC with the progress you want to keep is **W**. Usually that is the one with more cleared levels. The other is **L**.

L's progress is not deleted:
- **Kept twice.** It stays in `$BK/peggle-before` on L. The restore in step 7 also copies every file it replaces into a recovery folder, and prints the folder's path.
- **To pick L's progress later instead,** run on L: `firekeeper undo <that recovery folder>`, then `firekeeper backup "Peggle Deluxe"`. L's files come back and become the latest version for both PCs. W's version stays in the history.

## 7. First sync: the winner's progress to the other PC

**On W:**

```sh
firekeeper backup "Peggle Deluxe" --dry-run
firekeeper backup "Peggle Deluxe"                 # note version 1
firekeeper history "Peggle Deluxe"
```

**On L**, first check that L cannot overwrite W's version:

```sh
firekeeper backup "Peggle Deluxe"
```

**Check:** refused, with "the latest backup (…) is newer than what this device last synced". Nothing was uploaded.

Then restore W's version on L. First the dry run:

```sh
firekeeper restore "Peggle Deluxe" --dry-run
```

**Check:** it lists the save files as `overwrite` (or `create`/`remove`), then warns that they "changed since your last backup and would be replaced". That is L's own progress, never backed up, and it is expected here. Nothing was changed.

```sh
firekeeper restore "Peggle Deluxe"                # asks; answer y
```

Write down the recovery folder it prints. Then compare L's save folder with W's hand copy. Copy `$BK/peggle-before` from W to L first, for example with `scp -r`, into `$BK/W-before`:

```sh
diff -rq "$BK/W-before" "$SAVE" && echo "L NOW HAS W'S SAVE"
ls -la "<recovery folder>"     # recovery.json and L's replaced files
```

Open Peggle on L. **Check:** it shows W's progress. Quit without playing.

## 8. And back

**On L:** play one level, so the save changes, and quit. Then:

```sh
mkdir "$BK/L-after-play" && cp -a "$SAVE/." "$BK/L-after-play"
firekeeper backup "Peggle Deluxe" --dry-run       # 1 or 2 changed files
firekeeper backup "Peggle Deluxe"                 # note version 2
```

**On W:**

```sh
firekeeper restore "Peggle Deluxe" --dry-run      # only the changed files, and no "changed since" warning
firekeeper restore "Peggle Deluxe"
```

Copy `$BK/L-after-play` from L to W, then:

```sh
diff -rq "$BK/L-after-play" "$SAVE" && echo "W NOW HAS L'S NEW SAVE"
```

Open Peggle on W. **Check:** the level played on L is cleared. Quit.

`firekeeper history "Peggle Deluxe"` on either PC shows both versions, each marked with the device that made it.

## 9. The refusal check

This checks that two PCs playing without syncing never overwrite each other.

1. **On W:** play a level, quit, `firekeeper backup "Peggle Deluxe"` (version 3).
2. **On L**, without restoring first: play a level, quit, then `firekeeper backup "Peggle Deluxe"`.
   **Check:** refused, with "newer than what this device last synced". Nothing was uploaded.
3. Pick a side, as in step 6:
   - **W's progress wins:** on L, `firekeeper restore "Peggle Deluxe"` (answer y). L's level goes to a recovery folder.
   - **L's progress wins:** on L, `firekeeper restore "Peggle Deluxe"`, then `firekeeper undo <recovery folder>` and `firekeeper backup "Peggle Deluxe"`. W restores it next time.

## Something went wrong

Stop, and do not run more Firekeeper commands on that PC. Keep the evidence and put the hand copy back:

```sh
mv "$SAVE" "$SAVE.broken-$(date +%s)"
mkdir "$SAVE" && cp -a "$BK/peggle-before/." "$SAVE"
diff -rq "$BK/peggle-before" "$SAVE" && echo "BACK TO BEFORE THE TEST"
```

`$FIREKEEPER_HOME/data/recovery/` holds every file a restore replaced. Note the step, the command and its full output for the report.

To end the test: on the server, revoke the two devices (`curl -X DELETE "$SERVER/api/v1/devices/<id>" -H "authorization: Bearer $SESSION"`; the IDs are listed by `GET /api/v1/devices`), and remove `~/fk-m2-home` and the token file on each PC once the results are written down. Keep `~/fk-m2-handbackup` until you are sure.

## Results

| Step | Check | W | L | Notes |
| --- | --- | --- | --- | --- |
| 1 | Health, setup over the tunnel (no `https_required`) | | | |
| 2 | Hand copy identical | | | |
| 4 | Paired; token stored (keychain or file) | | | |
| 5 | Same game ID and save location; preview right | | | |
| 7 | L's backup refused; dry run warned; L has W's save; game shows it | | | |
| 8 | Dry run without warning; W has L's save; game shows it | | | |
| 9 | Backup refused when both played | | | |

Commit: ______  Server image built from: ______  Date: ______

**Gate M2 passes** when every row is ticked on both PCs and no save was lost.
