//! Adding games to Steam as non-Steam shortcuts.
//!
//! Steam keeps each user's non-Steam games in
//! `<steam>/userdata/<user id>/config/shortcuts.vdf` (binary VDF, see
//! [`vdf`]) and their artwork in `…/config/grid/`, named after the
//! shortcut's app ID. A shortcut made here runs `firekeeper launch <game>`,
//! so every launch from Steam, including Steam Deck Game Mode, is wrapped
//! by Firekeeper's save sync.
//!
//! Steam rewrites `shortcuts.vdf` from memory while it runs, so the file is
//! only written while Steam is closed; [`steam_is_running`] checks that.
//! Before writing, the old file is copied next to it
//! (`shortcuts.vdf.firekeeper-<time>.bak`), and the new one is written
//! through a temporary file and a rename.

pub mod vdf;

use std::path::{Path, PathBuf};

use vdf::Value;

/// Errors from reading or writing Steam's files.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SteamError {
    /// A file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
    /// `shortcuts.vdf` is not in the expected format; it is left alone.
    #[error("{path} is not a shortcuts file Firekeeper understands ({source}); it was not changed")]
    Format {
        /// The file.
        path: PathBuf,
        /// What was wrong.
        source: vdf::VdfError,
    },
    /// Some other problem, described for the user.
    #[error("{0}")]
    Invalid(String),
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> SteamError + '_ {
    move |source| SteamError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// A Steam installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamInstall {
    /// The folder holding `userdata` and `steamapps`.
    pub root: PathBuf,
    /// Steam runs as a Flatpak, so shortcuts must leave its sandbox.
    pub flatpak: bool,
}

/// The Steam installations under `home`, most likely first: the native
/// (and Steam Deck) folders, then the Flatpak. On Windows, the default
/// install folder. Links to the same folder are listed once.
pub fn find_installs(home: &Path) -> Vec<SteamInstall> {
    let mut candidates: Vec<(PathBuf, bool)> = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(dir) = std::env::var_os(var) {
                candidates.push((PathBuf::from(dir).join("Steam"), false));
            }
        }
    } else {
        candidates.push((home.join(".steam").join("steam"), false));
        candidates.push((home.join(".local").join("share").join("Steam"), false));
        candidates.push((home.join(".steam").join("debian-installation"), false));
        candidates.push((
            home.join(".var")
                .join("app")
                .join("com.valvesoftware.Steam")
                .join(".local")
                .join("share")
                .join("Steam"),
            true,
        ));
    }
    let mut found: Vec<SteamInstall> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for (root, flatpak) in candidates {
        if !root.join("userdata").is_dir() {
            continue;
        }
        let real = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        if seen.contains(&real) {
            continue;
        }
        seen.push(real);
        found.push(SteamInstall { root, flatpak });
    }
    found
}

/// The Steam accounts that have used this install: the numeric folders in
/// `userdata` (`0` is not an account), sorted.
pub fn users(root: &Path) -> Result<Vec<String>, SteamError> {
    let dir = root.join("userdata");
    let mut users: Vec<String> = std::fs::read_dir(&dir)
        .map_err(io(&dir))?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|name| name != "0" && !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()))
        .collect();
    users.sort();
    Ok(users)
}

/// Whether a Steam client is running on this computer (any install).
pub fn steam_is_running() -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return false;
        };
        entries.filter_map(|e| e.ok()).any(|entry| {
            std::fs::read_to_string(entry.path().join("comm"))
                .is_ok_and(|comm| matches!(comm.trim(), "steam" | "steamwebhelper"))
        })
    }
    #[cfg(windows)]
    {
        std::process::Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq steam.exe", "/NH"])
            .output()
            .is_ok_and(|out| {
                String::from_utf8_lossy(&out.stdout)
                    .to_ascii_lowercase()
                    .contains("steam.exe")
            })
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        false
    }
}

/// Image files to copy into Steam's grid folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Artwork {
    /// Portrait cover (600×900), `<appid>p`.
    pub cover: Option<PathBuf>,
    /// Wide capsule (920×430), `<appid>`.
    pub wide: Option<PathBuf>,
    /// Hero banner, `<appid>_hero`.
    pub hero: Option<PathBuf>,
    /// Logo, `<appid>_logo`.
    pub logo: Option<PathBuf>,
    /// Icon, `<appid>_icon`; also the shortcut's icon.
    pub icon: Option<PathBuf>,
}

/// What the shortcut should run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutRequest {
    /// The name shown in Steam.
    pub title: String,
    /// The `firekeeper` program.
    pub program: PathBuf,
    /// Its arguments, such as `launch <game id>`.
    pub args: Vec<String>,
    /// Text that identifies this game's shortcut in an existing file (the
    /// game ID), so adding it again updates it instead of duplicating it.
    pub match_key: String,
    /// Steam is a Flatpak: run the program on the host through
    /// `flatpak-spawn --host`.
    pub flatpak: bool,
    /// Artwork to copy.
    pub artwork: Artwork,
}

/// What [`plan`] decided; [`apply`] carries it out.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The `shortcuts.vdf` that is written.
    pub shortcuts_file: PathBuf,
    /// Its entries after the change.
    pub entries: Vec<(String, Value)>,
    /// The shortcut's app ID (also names its artwork).
    pub appid: u32,
    /// The shortcut's `Exe` field.
    pub exe: String,
    /// Its `StartDir` field.
    pub start_dir: String,
    /// Its `LaunchOptions` field.
    pub launch_options: String,
    /// An existing shortcut for this game is updated (its index), instead
    /// of a new one being added.
    pub updates: Option<String>,
    /// Artwork copies: from, to.
    pub artwork: Vec<(PathBuf, PathBuf)>,
}

/// Steam's app ID for a non-Steam shortcut: CRC-32 of the `Exe` field and
/// the name, with the top bit set.
pub fn appid(exe: &str, name: &str) -> u32 {
    crc32(format!("{exe}{name}").as_bytes()) | 0x8000_0000
}

/// CRC-32 (IEEE, as zlib).
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Quotes an argument for Steam's launch options when it has spaces or
/// quotes.
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '"', '\t']) {
        return arg.to_owned();
    }
    format!("\"{}\"", arg.replace('"', "\\\""))
}

/// Works out the new `shortcuts.vdf` for `user_config` (the
/// `userdata/<user>/config` folder) without writing anything.
pub fn plan(user_config: &Path, request: &ShortcutRequest) -> Result<Plan, SteamError> {
    let shortcuts_file = user_config.join("shortcuts.vdf");
    let mut entries = match std::fs::read(&shortcuts_file) {
        Ok(bytes) => vdf::parse(&bytes).map_err(|source| SteamError::Format {
            path: shortcuts_file.clone(),
            source,
        })?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            vec![("shortcuts".to_owned(), Value::Map(Vec::new()))]
        }
        Err(err) => return Err(io(&shortcuts_file)(err)),
    };
    let program = request.program.display().to_string();
    let start = request
        .program
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let mut args: Vec<String> = request.args.iter().map(|a| quote(a)).collect();
    let exe = if request.flatpak {
        args.splice(0..0, ["--host".to_owned(), quote(&program)]);
        "\"flatpak-spawn\"".to_owned()
    } else {
        format!("\"{program}\"")
    };
    let launch_options = args.join(" ");
    let start_dir = format!("\"{start}\"");
    let appid = appid(&exe, &request.title);
    let grid = user_config.join("grid");
    let mut artwork = Vec::new();
    let mut icon_field = String::new();
    let art = &request.artwork;
    for (source, stem) in [
        (&art.cover, format!("{appid}p")),
        (&art.wide, format!("{appid}")),
        (&art.hero, format!("{appid}_hero")),
        (&art.logo, format!("{appid}_logo")),
        (&art.icon, format!("{appid}_icon")),
    ] {
        let Some(source) = source else { continue };
        let ext = source
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "ico"))
            .ok_or_else(|| {
                SteamError::Invalid(format!(
                    "{} must be a .png, .jpg or .ico image",
                    source.display()
                ))
            })?;
        if !source.is_file() {
            return Err(SteamError::Invalid(format!(
                "{} does not exist",
                source.display()
            )));
        }
        let target = grid.join(format!("{stem}.{ext}"));
        if stem.ends_with("_icon") {
            icon_field = target.display().to_string();
        }
        artwork.push((source.clone(), target));
    }

    let Some((_, Value::Map(shortcuts))) = entries.iter_mut().find(|(k, _)| k == "shortcuts")
    else {
        return Err(SteamError::Format {
            path: shortcuts_file,
            source: vdf::VdfError {
                offset: 0,
                reason: "no shortcuts list",
            },
        });
    };
    let existing = shortcuts.iter().position(|(_, value)| {
        value.as_map().is_some_and(|fields| {
            field(fields, "LaunchOptions").is_some_and(|o| o.contains(&request.match_key))
        })
    });
    let updates = existing.map(|i| shortcuts[i].0.clone());
    let fields = shortcut_fields(
        appid,
        &request.title,
        &exe,
        &start_dir,
        &icon_field,
        &launch_options,
    );
    match existing {
        Some(i) => {
            if let Value::Map(old) = &mut shortcuts[i].1 {
                for (name, value) in fields {
                    // Keep the icon the user set in Steam if none is given.
                    if name == "icon" && icon_field.is_empty() {
                        continue;
                    }
                    set_field(old, &name, value);
                }
            }
        }
        None => {
            let next = shortcuts
                .iter()
                .filter_map(|(k, _)| k.parse::<u32>().ok())
                .max()
                .map_or(0, |n| n + 1);
            shortcuts.push((next.to_string(), Value::Map(fields)));
        }
    }
    Ok(Plan {
        shortcuts_file,
        entries,
        appid,
        exe,
        start_dir,
        launch_options,
        updates,
        artwork,
    })
}

fn field<'a>(fields: &'a [(String, Value)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| v.as_str())
}

fn set_field(fields: &mut Vec<(String, Value)>, name: &str, value: Value) {
    match fields
        .iter_mut()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
    {
        Some(slot) => slot.1 = value,
        None => fields.push((name.to_owned(), value)),
    }
}

fn shortcut_fields(
    appid: u32,
    title: &str,
    exe: &str,
    start_dir: &str,
    icon: &str,
    launch_options: &str,
) -> Vec<(String, Value)> {
    let s = |v: &str| Value::Str(v.to_owned());
    vec![
        (
            "appid".into(),
            Value::Int(i32::from_le_bytes(appid.to_le_bytes())),
        ),
        ("AppName".into(), s(title)),
        ("Exe".into(), s(exe)),
        ("StartDir".into(), s(start_dir)),
        ("icon".into(), s(icon)),
        ("ShortcutPath".into(), s("")),
        ("LaunchOptions".into(), s(launch_options)),
        ("IsHidden".into(), Value::Int(0)),
        ("AllowDesktopConfig".into(), Value::Int(1)),
        ("AllowOverlay".into(), Value::Int(1)),
        ("OpenVR".into(), Value::Int(0)),
        ("Devkit".into(), Value::Int(0)),
        ("DevkitGameID".into(), s("")),
        ("DevkitOverrideAppID".into(), Value::Int(0)),
        ("LastPlayTime".into(), Value::Int(0)),
        ("FlatpakAppID".into(), s("")),
        ("tags".into(), Value::Map(Vec::new())),
    ]
}

/// What [`apply`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// The copy of the old `shortcuts.vdf`, if there was one.
    pub backup: Option<PathBuf>,
}

/// Writes the plan: a backup of the old file, the new file (through a
/// temporary file and a rename), then the artwork. `stamp` names the
/// backup (such as the current time). Never call this while Steam runs.
pub fn apply(plan: &Plan, stamp: &str) -> Result<Applied, SteamError> {
    let file = &plan.shortcuts_file;
    let dir = file
        .parent()
        .ok_or_else(|| SteamError::Invalid(format!("{} has no folder", file.display())))?;
    std::fs::create_dir_all(dir).map_err(io(dir))?;
    let backup = if file.exists() {
        let backup = dir.join(format!("shortcuts.vdf.firekeeper-{stamp}.bak"));
        std::fs::copy(file, &backup).map_err(io(&backup))?;
        Some(backup)
    } else {
        None
    };
    let temp = dir.join("shortcuts.vdf.firekeeper-tmp");
    std::fs::write(&temp, vdf::write(&plan.entries)).map_err(io(&temp))?;
    std::fs::rename(&temp, file).map_err(io(file))?;
    for (from, to) in &plan.artwork {
        if let Some(grid) = to.parent() {
            std::fs::create_dir_all(grid).map_err(io(grid))?;
        }
        std::fs::copy(from, to).map_err(io(to))?;
    }
    Ok(Applied { backup })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn launch_options_quote_spaces() {
        assert_eq!(quote("launch"), "launch");
        assert_eq!(quote("/home/a b/fk"), "\"/home/a b/fk\"");
        assert_eq!(quote(""), "\"\"");
    }
}
