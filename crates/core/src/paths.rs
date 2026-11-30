//! Path templates: placeholders, per-device folders and resolution.
//!
//! A [`PathTemplate`] such as `<winDocuments>/My Game/Saves` is stored and
//! synced as written. On each device it is resolved against a
//! [`PathContext`], which maps each placeholder to a real folder. The
//! context depends on the device's OS and on how the game runs: under Proton
//! or Wine, Windows placeholders point inside the game's prefix.
//!
//! Paths are always built from components with [`PathBuf`], never by
//! joining strings.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::{Os, PathContext, PathTemplate, RunnerConfig, SaveSpec};

/// A placeholder that can start a [`PathTemplate`].
///
/// Names match the Ludusavi manifest where it has the same placeholder, so
/// manifest paths need little translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Placeholder {
    /// The game's install folder on this device.
    Root,
    /// The user's home folder. Under Proton or Wine, the prefix's user folder.
    Home,
    /// Windows `AppData\Roaming`.
    WinAppData,
    /// Windows `AppData\Local`.
    WinLocalAppData,
    /// Windows `AppData\LocalLow`.
    WinLocalAppDataLow,
    /// Windows `Documents` (follows a relocated Documents folder).
    WinDocuments,
    /// Windows `C:\Users\Public`.
    WinPublic,
    /// Windows `C:\ProgramData`.
    WinProgramData,
    /// Windows `C:\Windows`.
    WinDir,
    /// Linux `$XDG_DATA_HOME`, usually `~/.local/share`.
    XdgData,
    /// Linux `$XDG_CONFIG_HOME`, usually `~/.config`.
    XdgConfig,
}

impl Placeholder {
    /// Every placeholder.
    pub const ALL: [Placeholder; 11] = [
        Self::Root,
        Self::Home,
        Self::WinAppData,
        Self::WinLocalAppData,
        Self::WinLocalAppDataLow,
        Self::WinDocuments,
        Self::WinPublic,
        Self::WinProgramData,
        Self::WinDir,
        Self::XdgData,
        Self::XdgConfig,
    ];

    /// The name used inside angle brackets, such as `winDocuments`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Home => "home",
            Self::WinAppData => "winAppData",
            Self::WinLocalAppData => "winLocalAppData",
            Self::WinLocalAppDataLow => "winLocalAppDataLow",
            Self::WinDocuments => "winDocuments",
            Self::WinPublic => "winPublic",
            Self::WinProgramData => "winProgramData",
            Self::WinDir => "winDir",
            Self::XdgData => "xdgData",
            Self::XdgConfig => "xdgConfig",
        }
    }

    /// Looks a placeholder up by name, without angle brackets.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }
}

impl fmt::Display for Placeholder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{}>", self.name())
    }
}

/// Error returned when a template cannot be resolved or built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TemplateError {
    /// The template is empty.
    #[error("path template is empty")]
    Empty,
    /// `<name>` is not a known placeholder.
    #[error("unknown placeholder <{0}> in {1:?}")]
    UnknownPlaceholder(String, String),
    /// A placeholder appears somewhere other than the very start.
    #[error("placeholders may only start a template: {0:?}")]
    PlaceholderNotAtStart(String),
    /// The placeholder has no value on this device, so the template does not
    /// apply here (for example `<xdgData>` on Windows).
    #[error("{0} has no value on this device")]
    NotAvailable(Placeholder),
    /// A segment is empty, `.`, `..` or contains a backslash.
    #[error("invalid segment {segment:?} in {template:?}")]
    BadSegment {
        /// The offending segment.
        segment: String,
        /// The whole template.
        template: String,
    },
    /// The template is an absolute path for another operating system.
    #[error("{0:?} is an absolute path for another operating system")]
    ForeignPath(String),
    /// A path could not be turned into a template because it is not valid
    /// UTF-8.
    #[error("path {0:?} is not valid UTF-8")]
    NotUtf8(PathBuf),
    /// A path could not be turned into a template because it is relative.
    #[error("path {0:?} is not absolute")]
    NotAbsolute(PathBuf),
}

/// The folders behind each placeholder on one device, outside any Wine
/// prefix.
///
/// [`DeviceDirs::detect`] reads them from the running system; tests build
/// them by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceDirs {
    /// The device's operating system.
    pub os: Os,
    /// The user's home folder.
    pub home: PathBuf,
    /// The user's login name. Wine names the prefix's user folder after it.
    pub user_name: String,
    /// `$XDG_DATA_HOME` (Linux).
    pub xdg_data: Option<PathBuf>,
    /// `$XDG_CONFIG_HOME` (Linux).
    pub xdg_config: Option<PathBuf>,
    /// `AppData\Roaming` (Windows).
    pub win_app_data: Option<PathBuf>,
    /// `AppData\Local` (Windows).
    pub win_local_app_data: Option<PathBuf>,
    /// `AppData\LocalLow` (Windows).
    pub win_local_app_data_low: Option<PathBuf>,
    /// `Documents` (Windows).
    pub win_documents: Option<PathBuf>,
    /// `C:\Users\Public` (Windows).
    pub win_public: Option<PathBuf>,
    /// `C:\ProgramData` (Windows).
    pub win_program_data: Option<PathBuf>,
    /// `C:\Windows` (Windows).
    pub win_dir: Option<PathBuf>,
}

impl DeviceDirs {
    /// Reads the folders of the current user on the running system.
    ///
    /// On Windows this uses the known-folder API, so a Documents folder moved
    /// to OneDrive or another drive is found.
    pub fn detect() -> crate::Result<Self> {
        let home = dirs::home_dir()
            .ok_or_else(|| crate::Error::NotFound("the user's home folder".into()))?;
        let user_name = ["USER", "USERNAME", "LOGNAME"]
            .iter()
            .find_map(|var| std::env::var(var).ok().filter(|v| !v.is_empty()))
            .or_else(|| home.file_name().and_then(|n| n.to_str()).map(str::to_owned))
            .unwrap_or_default();
        let os = Os::current();
        let mut out = Self {
            os,
            home,
            user_name,
            xdg_data: None,
            xdg_config: None,
            win_app_data: None,
            win_local_app_data: None,
            win_local_app_data_low: None,
            win_documents: None,
            win_public: None,
            win_program_data: None,
            win_dir: None,
        };
        match os {
            Os::Windows => {
                out.win_app_data = dirs::data_dir();
                out.win_local_app_data = dirs::data_local_dir();
                out.win_local_app_data_low = out
                    .win_local_app_data
                    .as_deref()
                    .and_then(Path::parent)
                    .map(|appdata| appdata.join("LocalLow"));
                out.win_documents = dirs::document_dir();
                out.win_public = dirs::public_dir();
                out.win_program_data = std::env::var_os("PROGRAMDATA").map(PathBuf::from);
                out.win_dir = std::env::var_os("WINDIR")
                    .or_else(|| std::env::var_os("SystemRoot"))
                    .map(PathBuf::from);
            }
            Os::Linux | Os::Other => {
                out.xdg_data = dirs::data_dir();
                out.xdg_config = dirs::config_dir();
            }
        }
        Ok(out)
    }
}

impl PathContext {
    /// Builds the placeholder values for one game on one device.
    ///
    /// `root` is the game's install folder, if it has one. With a Proton or
    /// Wine runner, `<home>` and every Windows placeholder point inside the
    /// prefix, and the XDG placeholders are not set, because the game sees a
    /// Windows system.
    pub fn for_game(dirs: &DeviceDirs, root: Option<&Path>, runner: &RunnerConfig) -> Self {
        let mut ctx = PathContext::new();
        if let Some(root) = root {
            ctx.set(Placeholder::Root.name(), root);
        }
        let mut set = |placeholder: Placeholder, value: Option<&Path>| {
            if let Some(value) = value {
                ctx.set(placeholder.name(), value);
            }
        };
        match runner {
            RunnerConfig::Proton { prefix, .. } => {
                let drive_c = prefix.join("pfx").join("drive_c");
                set_prefix(&mut set, &drive_c, "steamuser");
            }
            RunnerConfig::Wine { prefix, .. } => {
                let drive_c = prefix.join("drive_c");
                set_prefix(&mut set, &drive_c, &dirs.user_name);
            }
            RunnerConfig::Native => {
                set(Placeholder::Home, Some(&dirs.home));
                set(Placeholder::XdgData, dirs.xdg_data.as_deref());
                set(Placeholder::XdgConfig, dirs.xdg_config.as_deref());
                set(Placeholder::WinAppData, dirs.win_app_data.as_deref());
                set(
                    Placeholder::WinLocalAppData,
                    dirs.win_local_app_data.as_deref(),
                );
                set(
                    Placeholder::WinLocalAppDataLow,
                    dirs.win_local_app_data_low.as_deref(),
                );
                set(Placeholder::WinDocuments, dirs.win_documents.as_deref());
                set(Placeholder::WinPublic, dirs.win_public.as_deref());
                set(
                    Placeholder::WinProgramData,
                    dirs.win_program_data.as_deref(),
                );
                set(Placeholder::WinDir, dirs.win_dir.as_deref());
            }
        }
        ctx
    }

    /// The value of a placeholder, if it is set.
    pub fn placeholder(&self, placeholder: Placeholder) -> Option<&Path> {
        self.get(placeholder.name())
    }
}

/// Sets `<home>` and the Windows placeholders to their places inside a Wine
/// prefix's `drive_c`.
fn set_prefix(set: &mut impl FnMut(Placeholder, Option<&Path>), drive_c: &Path, user: &str) {
    let users = drive_c.join("users");
    let home = users.join(user);
    let app_data = home.join("AppData");
    set(Placeholder::Home, Some(&home));
    set(Placeholder::WinAppData, Some(&app_data.join("Roaming")));
    set(Placeholder::WinLocalAppData, Some(&app_data.join("Local")));
    set(
        Placeholder::WinLocalAppDataLow,
        Some(&app_data.join("LocalLow")),
    );
    set(Placeholder::WinDocuments, Some(&home.join("Documents")));
    set(Placeholder::WinPublic, Some(&users.join("Public")));
    set(
        Placeholder::WinProgramData,
        Some(&drive_c.join("ProgramData")),
    );
    set(Placeholder::WinDir, Some(&drive_c.join("windows")));
}

/// How a template starts.
enum Base<'a> {
    /// A placeholder.
    Placeholder(Placeholder),
    /// `/` (an absolute Unix path).
    UnixRoot,
    /// `X:` (an absolute Windows path).
    WindowsDrive(&'a str),
}

impl PathTemplate {
    /// Resolves the template to a real path on this device.
    ///
    /// The template must start with a placeholder or be an absolute path for
    /// this device's OS. Later segments are copied as written (glob
    /// characters included) and may not be empty, `.` or `..`, or contain a
    /// backslash or a placeholder. Returns [`TemplateError::NotAvailable`]
    /// when the template uses a placeholder this device does not have; the
    /// caller should treat that template as not applying here.
    pub fn resolve(&self, ctx: &PathContext) -> Result<PathBuf, TemplateError> {
        self.resolve_for(ctx, Os::current())
    }

    /// Like [`Self::resolve`], but for a given OS. Lets tests check both
    /// platforms on one machine.
    pub fn resolve_for(&self, ctx: &PathContext, os: Os) -> Result<PathBuf, TemplateError> {
        let text = self.as_str();
        if text.is_empty() {
            return Err(TemplateError::Empty);
        }
        let trimmed = match text.strip_suffix('/') {
            Some(t) if !t.is_empty() => t,
            _ => text,
        };
        let (base, rest) = split_base(trimmed)?;
        let mut path = match base {
            Base::Placeholder(p) => ctx
                .placeholder(p)
                .ok_or(TemplateError::NotAvailable(p))?
                .to_path_buf(),
            Base::UnixRoot if os != Os::Windows => PathBuf::from("/"),
            Base::WindowsDrive(drive) if os == Os::Windows => PathBuf::from(format!("{drive}\\")),
            _ => return Err(TemplateError::ForeignPath(text.to_owned())),
        };
        for segment in rest {
            check_segment(segment, text)?;
            path.push(segment);
        }
        Ok(path)
    }

    /// Builds a portable template from a real path, using the placeholder
    /// whose folder is the longest prefix of `path`.
    ///
    /// `<root>` wins over other placeholders of the same length. If no
    /// placeholder matches, the result is an absolute template that only
    /// works on this OS.
    ///
    /// Templates are glob patterns, so glob characters in folder and file
    /// names (`*`, `?`, `[`, `]`, `{`, `}`) are escaped as one-character
    /// classes, such as `[[]`. A Windows drive (`D:`) is never escaped.
    pub fn from_path(path: &Path, ctx: &PathContext) -> Result<Self, TemplateError> {
        let best = Placeholder::ALL
            .into_iter()
            .filter_map(|p| {
                let base = ctx.placeholder(p)?;
                let rest = path.strip_prefix(base).ok()?;
                Some((base.components().count(), p, rest))
            })
            .max_by_key(|(depth, p, _)| (*depth, *p == Placeholder::Root));

        let mut parts: Vec<String> = Vec::new();
        let rest = match best {
            Some((_, placeholder, rest)) => {
                parts.push(placeholder.to_string());
                rest
            }
            None => path,
        };
        for component in rest.components() {
            let part = match component {
                Component::Normal(part) => {
                    let part = part
                        .to_str()
                        .ok_or_else(|| TemplateError::NotUtf8(path.to_path_buf()))?;
                    parts.push(escape_glob(part));
                    continue;
                }
                Component::Prefix(prefix) => prefix
                    .as_os_str()
                    .to_str()
                    .ok_or_else(|| TemplateError::NotUtf8(path.to_path_buf()))?,
                Component::RootDir => {
                    if parts.is_empty() {
                        parts.push(String::new());
                    }
                    continue;
                }
                Component::CurDir | Component::ParentDir => {
                    return Err(TemplateError::BadSegment {
                        segment: component.as_os_str().to_string_lossy().into_owned(),
                        template: path.to_string_lossy().into_owned(),
                    });
                }
            };
            parts.push(part.to_owned());
        }
        if best.is_none() && !path.is_absolute() {
            return Err(TemplateError::NotAbsolute(path.to_path_buf()));
        }
        // A Unix root becomes a leading empty part, so the join starts with `/`.
        if parts.len() == 1 && parts[0].is_empty() {
            return Ok(PathTemplate::new("/"));
        }
        Ok(PathTemplate::new(parts.join("/")))
    }
}

/// The result of resolving every path in a [`SaveSpec`] on one device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedPaths {
    /// Paths that resolved, in spec order. They may still contain glob
    /// characters and may not exist.
    pub paths: Vec<PathBuf>,
    /// Templates whose placeholder has no value on this device. Normal: a
    /// Windows path does not apply to a native Linux game.
    pub not_applicable: Vec<PathTemplate>,
    /// Templates that are malformed, with the reason.
    pub invalid: Vec<(PathTemplate, TemplateError)>,
}

impl SaveSpec {
    /// Resolves every path in the spec. Paths that do not apply here or are
    /// malformed are reported, not fatal, so one bad entry never hides the
    /// rest.
    pub fn resolve_paths(&self, ctx: &PathContext) -> ResolvedPaths {
        let mut out = ResolvedPaths::default();
        for template in &self.paths {
            match template.resolve(ctx) {
                Ok(path) => out.paths.push(path),
                Err(TemplateError::NotAvailable(_)) => out.not_applicable.push(template.clone()),
                Err(err) => out.invalid.push((template.clone(), err)),
            }
        }
        out
    }
}

/// Escapes glob metacharacters so a literal name matches only itself.
pub fn escape_glob(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if matches!(ch, '*' | '?' | '[' | ']' | '{' | '}') {
            out.push('[');
            out.push(ch);
            out.push(']');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Splits a template into its base and the remaining segments.
fn split_base(text: &str) -> Result<(Base<'_>, std::str::Split<'_, char>), TemplateError> {
    if let Some(after) = text.strip_prefix('/') {
        return Ok((Base::UnixRoot, segments_or_empty(after)));
    }
    let mut parts = text.split('/');
    let first = parts.next().unwrap_or_default();
    if let Some(name) = first.strip_prefix('<').and_then(|n| n.strip_suffix('>')) {
        let placeholder = Placeholder::from_name(name)
            .ok_or_else(|| TemplateError::UnknownPlaceholder(name.to_owned(), text.to_owned()))?;
        return Ok((Base::Placeholder(placeholder), parts));
    }
    let bytes = first.as_bytes();
    if first.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Ok((Base::WindowsDrive(first), parts));
    }
    if first.contains('<') {
        return Err(TemplateError::PlaceholderNotAtStart(text.to_owned()));
    }
    Err(TemplateError::BadSegment {
        segment: first.to_owned(),
        template: text.to_owned(),
    })
}

/// Splits `rest` on `/`, yielding nothing for an empty string.
fn segments_or_empty(rest: &str) -> std::str::Split<'_, char> {
    // `"".split('/')` yields one empty segment, which would be rejected.
    // `split_terminator` is not used so that `a//b` still yields an empty
    // segment and is rejected.
    let mut split = rest.split('/');
    if rest.is_empty() {
        split.next();
    }
    split
}

fn check_segment(segment: &str, template: &str) -> Result<(), TemplateError> {
    let bad = segment.is_empty()
        || segment == "."
        || segment == ".."
        || segment.contains('\\')
        || segment.contains('\0');
    if bad {
        return Err(TemplateError::BadSegment {
            segment: segment.to_owned(),
            template: template.to_owned(),
        });
    }
    if segment.contains('<') || segment.contains('>') {
        return Err(TemplateError::PlaceholderNotAtStart(template.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux_dirs() -> DeviceDirs {
        let home = PathBuf::from("/home/deck");
        DeviceDirs {
            os: Os::Linux,
            user_name: "deck".into(),
            xdg_data: Some(home.join(".local").join("share")),
            xdg_config: Some(home.join(".config")),
            home,
            win_app_data: None,
            win_local_app_data: None,
            win_local_app_data_low: None,
            win_documents: None,
            win_public: None,
            win_program_data: None,
            win_dir: None,
        }
    }

    fn windows_dirs() -> DeviceDirs {
        let home = PathBuf::from("C:\\Users\\robert");
        let app_data = home.join("AppData");
        DeviceDirs {
            os: Os::Windows,
            user_name: "robert".into(),
            xdg_data: None,
            xdg_config: None,
            win_app_data: Some(app_data.join("Roaming")),
            win_local_app_data: Some(app_data.join("Local")),
            win_local_app_data_low: Some(app_data.join("LocalLow")),
            // Relocated to OneDrive, as on many real machines.
            win_documents: Some(home.join("OneDrive").join("Documents")),
            win_public: Some(PathBuf::from("C:\\Users\\Public")),
            win_program_data: Some(PathBuf::from("C:\\ProgramData")),
            win_dir: Some(PathBuf::from("C:\\Windows")),
            home,
        }
    }

    fn resolve(template: &str, ctx: &PathContext, os: Os) -> Result<PathBuf, TemplateError> {
        PathTemplate::new(template).resolve_for(ctx, os)
    }

    #[test]
    fn placeholder_names_round_trip() {
        for p in Placeholder::ALL {
            assert_eq!(Placeholder::from_name(p.name()), Some(p));
        }
        assert_eq!(Placeholder::from_name("nope"), None);
    }

    #[test]
    fn linux_native_resolves_every_linux_placeholder() {
        let dirs = linux_dirs();
        let root = PathBuf::from("/games/celeste");
        let ctx = PathContext::for_game(&dirs, Some(&root), &RunnerConfig::Native);
        let os = Os::Linux;
        assert_eq!(resolve("<root>/Saves", &ctx, os), Ok(root.join("Saves")));
        assert_eq!(
            resolve("<home>/.celeste", &ctx, os),
            Ok(dirs.home.join(".celeste"))
        );
        assert_eq!(
            resolve("<xdgData>/Celeste/Saves", &ctx, os),
            Ok(dirs
                .home
                .join(".local")
                .join("share")
                .join("Celeste")
                .join("Saves"))
        );
        assert_eq!(
            resolve("<xdgConfig>/celeste", &ctx, os),
            Ok(dirs.home.join(".config").join("celeste"))
        );
        for p in Placeholder::ALL
            .into_iter()
            .filter(|p| p.name().starts_with("win"))
        {
            let template = format!("{p}/x");
            assert_eq!(
                resolve(&template, &ctx, os),
                Err(TemplateError::NotAvailable(p))
            );
        }
    }

    #[test]
    fn windows_native_resolves_every_windows_placeholder() {
        let dirs = windows_dirs();
        let ctx = PathContext::for_game(&dirs, None, &RunnerConfig::Native);
        let os = Os::Windows;
        let cases = [
            ("<home>/Saved Games", dirs.home.join("Saved Games")),
            (
                "<winAppData>/Game",
                dirs.home.join("AppData").join("Roaming").join("Game"),
            ),
            (
                "<winLocalAppData>/Game",
                dirs.home.join("AppData").join("Local").join("Game"),
            ),
            (
                "<winLocalAppDataLow>/Game",
                dirs.home.join("AppData").join("LocalLow").join("Game"),
            ),
            (
                "<winDocuments>/My Games/Game",
                dirs.home
                    .join("OneDrive")
                    .join("Documents")
                    .join("My Games")
                    .join("Game"),
            ),
            (
                "<winPublic>/Game",
                PathBuf::from("C:\\Users\\Public").join("Game"),
            ),
            (
                "<winProgramData>/Game",
                PathBuf::from("C:\\ProgramData").join("Game"),
            ),
            (
                "<winDir>/game.ini",
                PathBuf::from("C:\\Windows").join("game.ini"),
            ),
        ];
        for (template, expected) in cases {
            assert_eq!(resolve(template, &ctx, os), Ok(expected), "{template}");
        }
        assert_eq!(
            resolve("<xdgData>/x", &ctx, os),
            Err(TemplateError::NotAvailable(Placeholder::XdgData))
        );
        assert_eq!(
            resolve("<root>/x", &ctx, os),
            Err(TemplateError::NotAvailable(Placeholder::Root))
        );
    }

    #[test]
    fn proton_points_windows_placeholders_into_the_prefix() {
        let dirs = linux_dirs();
        let prefix = PathBuf::from("/home/deck/.steam/steamapps/compatdata/123");
        let runner = RunnerConfig::Proton {
            proton: PathBuf::from("/proton"),
            prefix: prefix.clone(),
        };
        let ctx = PathContext::for_game(&dirs, None, &runner);
        let drive_c = prefix.join("pfx").join("drive_c");
        let user = drive_c.join("users").join("steamuser");
        let os = Os::Linux;
        let cases = [
            ("<home>/x", user.join("x")),
            ("<winDocuments>/x", user.join("Documents").join("x")),
            (
                "<winAppData>/x",
                user.join("AppData").join("Roaming").join("x"),
            ),
            (
                "<winLocalAppData>/x",
                user.join("AppData").join("Local").join("x"),
            ),
            (
                "<winLocalAppDataLow>/x",
                user.join("AppData").join("LocalLow").join("x"),
            ),
            (
                "<winPublic>/x",
                drive_c.join("users").join("Public").join("x"),
            ),
            ("<winProgramData>/x", drive_c.join("ProgramData").join("x")),
            ("<winDir>/x", drive_c.join("windows").join("x")),
        ];
        for (template, expected) in cases {
            assert_eq!(resolve(template, &ctx, os), Ok(expected), "{template}");
        }
        // The game sees Windows, so Linux placeholders do not apply.
        assert_eq!(
            resolve("<xdgData>/x", &ctx, os),
            Err(TemplateError::NotAvailable(Placeholder::XdgData))
        );
    }

    #[test]
    fn wine_uses_the_login_name_for_the_prefix_user() {
        let dirs = linux_dirs();
        let prefix = PathBuf::from("/home/deck/.wine");
        let runner = RunnerConfig::Wine {
            wine: None,
            prefix: prefix.clone(),
        };
        let ctx = PathContext::for_game(&dirs, None, &runner);
        assert_eq!(
            resolve("<winDocuments>/Game", &ctx, Os::Linux),
            Ok(prefix
                .join("drive_c")
                .join("users")
                .join("deck")
                .join("Documents")
                .join("Game"))
        );
    }

    #[test]
    fn absolute_templates_only_resolve_on_their_own_os() {
        let ctx = PathContext::new();
        assert_eq!(
            resolve("/opt/game/saves", &ctx, Os::Linux),
            Ok(PathBuf::from("/").join("opt").join("game").join("saves"))
        );
        assert!(matches!(
            resolve("/opt/game", &ctx, Os::Windows),
            Err(TemplateError::ForeignPath(_))
        ));
        assert_eq!(
            resolve("D:/Games/saves", &ctx, Os::Windows),
            Ok(PathBuf::from("D:\\").join("Games").join("saves"))
        );
        assert!(matches!(
            resolve("D:/Games", &ctx, Os::Linux),
            Err(TemplateError::ForeignPath(_))
        ));
    }

    #[test]
    fn rejects_bad_templates() {
        let ctx = PathContext::new().with("home", "/home/deck");
        let os = Os::Linux;
        assert_eq!(resolve("", &ctx, os), Err(TemplateError::Empty));
        assert!(matches!(
            resolve("<nope>/x", &ctx, os),
            Err(TemplateError::UnknownPlaceholder(..))
        ));
        assert!(matches!(
            resolve("<home>/<storeUserId>/x", &ctx, os),
            Err(TemplateError::PlaceholderNotAtStart(_))
        ));
        for bad in [
            "<home>/../etc",
            "<home>/./x",
            "<home>//x",
            "<home>/a\\b",
            "relative/x",
        ] {
            assert!(
                matches!(
                    resolve(bad, &ctx, os),
                    Err(TemplateError::BadSegment { .. })
                ),
                "{bad} should be rejected"
            );
        }
    }

    #[test]
    fn keeps_glob_characters_and_ignores_a_trailing_slash() {
        let ctx = PathContext::new().with("home", "/home/deck");
        assert_eq!(
            resolve("<home>/saves/*.sav", &ctx, Os::Linux),
            Ok(PathBuf::from("/home/deck").join("saves").join("*.sav"))
        );
        assert_eq!(
            resolve("<home>/saves/", &ctx, Os::Linux),
            Ok(PathBuf::from("/home/deck").join("saves"))
        );
        assert_eq!(
            resolve("<home>", &ctx, Os::Linux),
            Ok(PathBuf::from("/home/deck"))
        );
        assert_eq!(resolve("/", &ctx, Os::Linux), Ok(PathBuf::from("/")));
    }

    #[test]
    fn from_path_picks_the_deepest_placeholder() {
        let dirs = linux_dirs();
        let root = dirs.home.join("Games").join("celeste");
        let ctx = PathContext::for_game(&dirs, Some(&root), &RunnerConfig::Native);

        let in_xdg = dirs.home.join(".local").join("share").join("Celeste");
        assert_eq!(
            PathTemplate::from_path(&in_xdg, &ctx).unwrap().as_str(),
            "<xdgData>/Celeste"
        );
        let in_root = root.join("Saves");
        assert_eq!(
            PathTemplate::from_path(&in_root, &ctx).unwrap().as_str(),
            "<root>/Saves"
        );
        let in_home = dirs.home.join(".celeste");
        assert_eq!(
            PathTemplate::from_path(&in_home, &ctx).unwrap().as_str(),
            "<home>/.celeste"
        );
    }

    #[test]
    fn from_path_round_trips_through_resolve() {
        let dirs = linux_dirs();
        let ctx = PathContext::for_game(&dirs, None, &RunnerConfig::Native);
        for path in [
            dirs.home.join(".config").join("game"),
            dirs.home.join("saves").join("slot 1"),
        ] {
            let template = PathTemplate::from_path(&path, &ctx).unwrap();
            assert_eq!(template.resolve_for(&ctx, Os::Linux).unwrap(), path);
        }
    }

    #[test]
    fn from_path_escapes_glob_characters() {
        let ctx = PathContext::new().with("home", "/home/deck");
        let path = PathBuf::from("/home/deck")
            .join("Saves [old]")
            .join("a{1}*?");
        assert_eq!(
            PathTemplate::from_path(&path, &ctx).unwrap().as_str(),
            "<home>/Saves [[]old[]]/a[{]1[}][*][?]"
        );
        assert_eq!(escape_glob("plain name"), "plain name");
    }

    #[test]
    fn from_path_rejects_relative_paths_without_a_placeholder() {
        let ctx = PathContext::new();
        assert!(matches!(
            PathTemplate::from_path(Path::new("saves/x"), &ctx),
            Err(TemplateError::NotAbsolute(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn from_path_falls_back_to_an_absolute_template() {
        let ctx = PathContext::new();
        let template = PathTemplate::from_path(Path::new("/opt/game/saves"), &ctx).unwrap();
        assert_eq!(template.as_str(), "/opt/game/saves");
        assert_eq!(
            template.resolve(&ctx).unwrap(),
            PathBuf::from("/opt/game/saves")
        );
    }

    #[cfg(windows)]
    #[test]
    fn from_path_falls_back_to_an_absolute_template() {
        let ctx = PathContext::new();
        let template = PathTemplate::from_path(Path::new("D:\\Games\\saves"), &ctx).unwrap();
        assert_eq!(template.as_str(), "D:/Games/saves");
        assert_eq!(
            template.resolve(&ctx).unwrap(),
            PathBuf::from("D:\\Games\\saves")
        );
    }

    #[test]
    fn resolve_paths_sorts_results() {
        let ctx = PathContext::new().with("home", "/home/deck");
        let spec = SaveSpec {
            source: crate::SaveSource::Manual,
            paths: vec![
                PathTemplate::new("<home>/a"),
                PathTemplate::new("<winDocuments>/b"),
                PathTemplate::new("<home>/../c"),
            ],
            include: vec![],
            exclude: vec![],
            registry: vec![],
        };
        let resolved = spec.resolve_paths(&ctx);
        assert_eq!(resolved.paths.len(), 1);
        assert_eq!(
            resolved.not_applicable,
            [PathTemplate::new("<winDocuments>/b")]
        );
        assert_eq!(resolved.invalid.len(), 1);
    }

    #[test]
    fn detect_finds_the_home_folder_and_matches_the_os() {
        let dirs = DeviceDirs::detect().unwrap();
        assert!(dirs.home.is_absolute());
        assert_eq!(dirs.os, Os::current());
        if cfg!(target_os = "linux") {
            assert!(dirs.xdg_data.is_some() && dirs.xdg_config.is_some());
            assert!(dirs.win_documents.is_none());
        }
        if cfg!(windows) {
            assert!(dirs.win_app_data.is_some());
            assert!(dirs.win_local_app_data_low.is_some());
            assert!(dirs.win_documents.is_some());
            assert!(dirs.xdg_data.is_none());
        }
    }
}
