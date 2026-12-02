# Emulator profiles

Each `.toml` file here tells Firekeeper where one emulator keeps every game's saves. Profiles are data: adding one needs no Rust change (the build picks up every file in this folder), and a user can drop their own into the `profiles` folder next to their `config.toml`. A profile there with a built-in profile's `id` replaces it.

```toml
id = "duckstation"                 # lower-case letters, digits and -
name = "DuckStation"
notes = "Shown when no saves are found; explain the game key here."

# Where the emulator keeps its data, tried in order. Each starts with a
# placeholder: <home>, <xdgConfig>, <xdgData>, <winAppData>,
# <winDocuments>, … or <root> (the folder from `game add --root`, for
# portable installs).
roots = ["<xdgData>/duckstation", "<winDocuments>/DuckStation", "<root>"]

[key]                              # how a game is identified
kind = "serial"                    # rom_name, game_id, serial, save_id, …
description = "the disc serial"
example = "SLUS-00594"
length = 10                        # optional: exact length
charset = "alnum"                  # optional: "alnum" or "hex"

[saves]                            # one game's saves, relative to a root
paths = ["memcards/{key}_*.mcd"]

[states]                           # optional; synced only with --with-states
paths = ["savestates/{key}_*.sav"]

[fallback]                         # the whole save folder (--whole-folder)
paths = ["memcards"]
```

In paths, `/` separates folders, and `*`, `?` and `**` are globs. `{key}` is the game key; filters change it: `{key|stem}` drops a file extension, `{key|upper}`, `{key|lower}`, `{key|first4}` keeps the first four characters, and `{key|hex}` writes each byte as two hex digits (Dolphin's Wii title folders). The key is escaped, so `Game [!].sfc` is matched literally. Keys never contain `/`, `\` or `..`.

When an emulator keeps all games in one file (a shared memory card), do not list that file under `[saves]`: restoring one game would overwrite the others. Put the folder under `[fallback]`, where it is synced as one library entry for the whole emulator.

Every profile needs a test in `crates/emulators/tests/profiles.rs` with a made-up folder holding two games' saves, showing that only one game's files are found.
