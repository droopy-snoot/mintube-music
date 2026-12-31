use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const APP_ID: &str = "mintube-music";
const APP_TITLE: &str = "MinTube Music";
const KONSOLE_PROFILE: &str = "MinTubeMusic";
const BG_HEX: &str = "#131115";
const FG_HEX: &str = "#F2F0F5";
const CURSOR_HEX: &str = "#2DD4BF";

const KONSOLE_COLORSCHEME: &str = "\
[Background]
Color=19,17,21

[BackgroundFaint]
Color=19,17,21

[BackgroundIntense]
Color=28,25,31

[Foreground]
Color=242,240,245

[ForegroundFaint]
Color=164,157,173

[ForegroundIntense]
Color=255,255,255

[General]
Blur=false
ColorRandomization=false
Description=MinTube Music
Opacity=1
";

const KONSOLE_PROFILE_INI: &str = "\
[Appearance]
ColorScheme=MinTubeMusic

[General]
Icon=mintube-music
LocalTabTitleFormat=MinTube Music
Name=MinTubeMusic
ShowTerminalSizeHint=false
TerminalColumns=136
TerminalRows=36
TerminalMargin=0

[Scrolling]
HistoryMode=0
ScrollBarPosition=2

[Terminal Features]
BlinkingCursorEnabled=false
";

fn ensure_konsole_profile() {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|h| h.join(".local").join("share"))
        });
    let Some(dir) = base.map(|b| b.join("konsole")) else {
        return;
    };
    if std::fs::symlink_metadata(&dir)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return;
    }
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for (name, content) in [
        ("MinTubeMusic.colorscheme", KONSOLE_COLORSCHEME),
        ("MinTubeMusic.profile", KONSOLE_PROFILE_INI),
    ] {
        let p = dir.join(name);
        if std::fs::symlink_metadata(&p)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            continue;
        }
        let unchanged = std::fs::read_to_string(&p)
            .map(|cur| cur == content)
            .unwrap_or(false);
        if !unchanged {
            let _ = std::fs::write(&p, content);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    Kitty,
    WezTerm,
    Alacritty,
    Foot,
    Ghostty,
    GnomeTerminal,
    Konsole,
    Xterm,
}

impl Terminal {
    pub fn binary(self) -> &'static str {
        match self {
            Self::Kitty => "kitty",
            Self::WezTerm => "wezterm",
            Self::Alacritty => "alacritty",
            Self::Foot => "foot",
            Self::Ghostty => "ghostty",
            Self::GnomeTerminal => "gnome-terminal",
            Self::Konsole => "konsole",
            Self::Xterm => "xterm",
        }
    }

    pub fn build_args(self, ytm_bin: &str) -> Vec<String> {
        let mut a: Vec<String> = Vec::new();
        match self {
            Self::Kitty => {
                a.extend([
                    "--class".into(),
                    APP_ID.into(),
                    "--title".into(),
                    APP_TITLE.into(),
                    "-o".into(),
                    "hide_window_decorations=yes".into(),
                    "-o".into(),
                    "remember_window_size=no".into(),
                    "-o".into(),
                    "initial_window_width=960".into(),
                    "-o".into(),
                    "initial_window_height=560".into(),
                    "-o".into(),
                    "font_size=9.0".into(),
                    "-o".into(),
                    "window_padding_width=4".into(),
                    "-o".into(),
                    format!("background={BG_HEX}"),
                    "-o".into(),
                    format!("foreground={FG_HEX}"),
                    "-o".into(),
                    format!("cursor={CURSOR_HEX}"),
                    "-o".into(),
                    "tab_bar_style=hidden".into(),
                    "-o".into(),
                    "confirm_os_window_close=0".into(),
                    "--".into(),
                    ytm_bin.into(),
                ]);
            }
            Self::WezTerm => {
                a.extend([
                    "start".into(),
                    "--class".into(),
                    APP_ID.into(),
                    "--".into(),
                    ytm_bin.into(),
                ]);
            }
            Self::Alacritty => {
                a.extend([
                    "--class".into(),
                    APP_ID.into(),
                    "--title".into(),
                    APP_TITLE.into(),
                    "-o".into(),
                    "window.decorations=\"None\"".into(),
                    "-o".into(),
                    "window.padding={x=4,y=4}".into(),
                    "-o".into(),
                    "font.size=8.5".into(),
                    "-o".into(),
                    format!("colors.primary.background=\"{BG_HEX}\""),
                    "-o".into(),
                    format!("colors.primary.foreground=\"{FG_HEX}\""),
                    "-e".into(),
                    ytm_bin.into(),
                ]);
            }
            Self::Foot => {
                a.extend([
                    format!("--app-id={APP_ID}"),
                    format!("--title={APP_TITLE}"),
                    "--window-size-pixels=960x560".into(),
                    "--pad=4x4".into(),
                    "--font=monospace:size=8.5".into(),
                    "-o".into(),
                    format!("colors.background={}", BG_HEX.trim_start_matches('#')),
                    "-o".into(),
                    format!("colors.foreground={}", FG_HEX.trim_start_matches('#')),
                    "-e".into(),
                    ytm_bin.into(),
                ]);
            }
            Self::Ghostty => {
                a.extend([
                    format!("--class={APP_ID}"),
                    format!("--title={APP_TITLE}"),
                    "--window-decoration=false".into(),
                    "--font-size=9".into(),
                    format!("--background={BG_HEX}"),
                    format!("--foreground={FG_HEX}"),
                    "-e".into(),
                    ytm_bin.into(),
                ]);
            }
            Self::GnomeTerminal => {
                a.extend([
                    "--title".into(),
                    APP_TITLE.into(),
                    "--".into(),
                    ytm_bin.into(),
                ]);
            }
            Self::Konsole => {
                a.extend([
                    "--nofork".into(),
                    "--desktopfile".into(),
                    APP_ID.into(),
                    "--hide-menubar".into(),
                    "--hide-tabbar".into(),
                    "--hide-toolbars".into(),
                    "--profile".into(),
                    KONSOLE_PROFILE.into(),
                    "-p".into(),
                    "ScrollBarPosition=2".into(),
                    "-p".into(),
                    "HistoryMode=0".into(),
                    "-p".into(),
                    "TerminalMargin=0".into(),
                    "-p".into(),
                    "ShowTerminalSizeHint=false".into(),
                    "-p".into(),
                    "BorderWhenActive=false".into(),
                    "-p".into(),
                    format!("Icon={APP_ID}"),
                    "-p".into(),
                    format!("ColorScheme={KONSOLE_PROFILE}"),
                    "-e".into(),
                    ytm_bin.into(),
                ]);
            }
            Self::Xterm => {
                a.extend([
                    "-class".into(),
                    APP_ID.into(),
                    "-T".into(),
                    APP_TITLE.into(),
                    "-bg".into(),
                    BG_HEX.into(),
                    "-fg".into(),
                    FG_HEX.into(),
                    "-e".into(),
                    ytm_bin.into(),
                ]);
            }
        }
        a
    }
}

const PREFERRED: [Terminal; 8] = [
    Terminal::Kitty,
    Terminal::Ghostty,
    Terminal::Foot,
    Terminal::WezTerm,
    Terminal::Alacritty,
    Terminal::Konsole,
    Terminal::GnomeTerminal,
    Terminal::Xterm,
];

fn is_safe_exec_mode(mode: u32) -> bool {
    // Executable by someone, and NEVER world-writable (prevents multi-user local tampering).
    (mode & 0o111) != 0 && (mode & 0o002) == 0
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.is_file() && is_safe_exec_mode(meta.permissions().mode())
}

fn sanitize_for_stderr(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect()
}

fn is_safe_linux_bin_str(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('-')
        && Path::new(path).is_absolute()
        && !path.chars().any(|c| c == '\0' || c.is_control())
}

fn in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        // Ignore empty or relative PATH entries to prevent CWD binary hijacking.
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn find_backend_by_name(bin: &str) -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(bin);
            if is_executable_file(&sibling) {
                return Some(sibling);
            }
        }
    }
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        let p = PathBuf::from(data_home).join("mintube-music").join(bin);
        if is_executable_file(&p) {
            return Some(p);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home_path = Path::new(&home);
        if home_path.is_absolute() {
            let app_bin = home_path
                .join(".local")
                .join("share")
                .join("mintube-music")
                .join(bin);
            if is_executable_file(&app_bin) {
                return Some(app_bin);
            }
            let local_bin = home_path.join(".local").join("bin").join(bin);
            if is_executable_file(&local_bin) {
                return Some(local_bin);
            }
        }
    }
    in_path(bin)
}

fn find_player_bin() -> Option<PathBuf> {
    find_backend_by_name("mintube-core")
}

fn detect_terminal() -> Result<(Terminal, PathBuf), String> {
    if let Ok(forced) = std::env::var("MINTUBE_TERMINAL") {
        let f = forced.trim().to_ascii_lowercase();
        if !f.is_empty() {
            let Some(t) = PREFERRED.iter().copied().find(|t| t.binary() == f) else {
                let safe = sanitize_for_stderr(&f);
                return Err(format!(
                    "mintube-music: unsupported MINTUBE_TERMINAL value '{safe}'.\n\
                     Supported: kitty, ghostty, foot, wezterm, alacritty, konsole, gnome-terminal, xterm."
                ));
            };
            return in_path(t.binary()).map(|p| (t, p)).ok_or_else(|| {
                format!(
                    "mintube-music: requested terminal '{}' was not found as an executable in PATH.",
                    t.binary()
                )
            });
        }
    }
    for term in PREFERRED {
        if let Some(path) = in_path(term.binary()) {
            return Ok((term, path));
        }
    }
    Err(
        "mintube-music: no supported terminal found in PATH.\n\
         Install one of: kitty, ghostty, foot, wezterm, alacritty, konsole, gnome-terminal, xterm."
            .to_owned(),
    )
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:,@#".contains(&b))
    {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

pub fn run() -> ExitCode {
    if std::env::args().any(|a| a == "--logout") {
        return match crate::auth::delete_cookie() {
            Ok((true, path)) => {
                println!("mintube-music: signed out (removed {path}).");
                ExitCode::SUCCESS
            }
            Ok((false, _)) => {
                println!("mintube-music: already signed out.");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("mintube-music: {err}");
                ExitCode::from(1)
            }
        };
    }
    if std::env::args().any(|a| a == "--login") {
        if !std::env::args().any(|a| a == "--manual") {
            let _ = crate::browser_login::open_incognito_music();
        }
        eprintln!("MinTube Music — Sign In");
        eprintln!("1. Sign in to https://music.youtube.com in the private/incognito window.");
        eprintln!("2. Press F12 -> Network -> reload -> click a request -> copy the raw 'Cookie:' value.");
        eprintln!("3. Close that private window WITHOUT signing out.");
        eprintln!("Paste the Cookie header below and press Enter (must contain SAPISID=):");
        let mut line = String::new();
        if let Err(err) = std::io::stdin().read_line(&mut line) {
            eprintln!("mintube-music: failed to read input: {err}");
            return ExitCode::from(1);
        }
        let res = crate::auth::save_cookie(&line);
        // Best-effort clear of the raw cookie line in memory.
        let mut bytes = line.into_bytes();
        bytes.fill(0);
        return match res {
            Ok(path) => {
                println!("mintube-music: signed in! Saved cookies to {path}.");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("mintube-music: {err}");
                ExitCode::from(1)
            }
        };
    }

    let print_only = std::env::args().any(|a| a == "--print-cmd");
    let (term, term_path) = match detect_terminal() {
        Ok(found) => found,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::from(1);
        }
    };

    let Some(player_path) = find_player_bin() else {
        eprintln!(
            "mintube-music: mintube-core executable not found.\n\
             Re-run ./install.sh from the MinTube Music release archive."
        );
        return ExitCode::from(1);
    };
    let ytm_bin = player_path.to_string_lossy();
    if !is_safe_linux_bin_str(&ytm_bin) {
        eprintln!("mintube-music: refusing unsafe player executable path.");
        return ExitCode::from(1);
    }

    if !print_only && term == Terminal::Konsole {
        ensure_konsole_profile();
    }

    let args = term.build_args(&ytm_bin);

    if print_only {
        let mut parts = Vec::with_capacity(args.len() + 1);
        parts.push(shell_quote(&term_path.to_string_lossy()));
        parts.extend(args.iter().map(|a| shell_quote(a)));
        println!("{}", parts.join(" "));
        return ExitCode::SUCCESS;
    }

    match Command::new(&term_path).args(&args).status() {
        Ok(status) => ExitCode::from(status.code().unwrap_or(0) as u8),
        Err(err) => {
            let safe_path = sanitize_for_stderr(&term_path.to_string_lossy());
            eprintln!("mintube-music: failed to launch {safe_path}: {err}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kitty_args_are_borderless_dark_and_compact() {
        let args = Terminal::Kitty.build_args("/usr/local/bin/mintube-core");
        assert!(args.contains(&"hide_window_decorations=yes".to_owned()));
        assert!(args.contains(&format!("background={BG_HEX}")));
        assert!(args.contains(&format!("cursor={CURSOR_HEX}")));
        assert_eq!(args.get(args.len() - 2).map(String::as_str), Some("--"));
        assert_eq!(args.last().map(String::as_str), Some("/usr/local/bin/mintube-core"));
    }

    #[test]
    fn alacritty_and_foot_and_ghostty_include_target_binary() {
        for term in [Terminal::Alacritty, Terminal::Foot, Terminal::Ghostty] {
            let args = term.build_args("/usr/local/bin/mintube-core");
            assert_eq!(args.last().map(String::as_str), Some("/usr/local/bin/mintube-core"));
            assert!(args.iter().any(|a| a.contains("mintube-music")));
        }
    }

    #[test]
    fn konsole_args_use_valid_chrome_hiding_flags() {
        let args = Terminal::Konsole.build_args("/usr/local/bin/mintube-core");
        assert!(!args.iter().any(|a| a == "--frameless"));
        assert!(args.contains(&"--nofork".to_owned()));
        assert!(args.contains(&"--desktopfile".to_owned()));
        assert!(args.contains(&APP_ID.to_owned()));
        assert!(args.contains(&"--hide-menubar".to_owned()));
        assert!(args.contains(&"--hide-tabbar".to_owned()));
        assert!(args.contains(&"--hide-toolbars".to_owned()));
        assert!(args.contains(&"ScrollBarPosition=2".to_owned()));
        assert!(args.contains(&"HistoryMode=0".to_owned()));
        assert!(args.contains(&"TerminalMargin=0".to_owned()));
        assert!(args.contains(&format!("Icon={APP_ID}")));
        assert_eq!(args.get(args.len() - 2).map(String::as_str), Some("-e"));
        assert_eq!(args.last().map(String::as_str), Some("/usr/local/bin/mintube-core"));
    }

    #[test]
    fn linux_bin_path_validator_and_shell_quote_are_safe() {
        assert!(is_safe_linux_bin_str("/usr/local/bin/mintube-core"));
        assert!(!is_safe_linux_bin_str("mintube-core"));
        assert!(!is_safe_linux_bin_str("-e"));
        assert!(!is_safe_linux_bin_str("/tmp/bad\npath"));
        assert!(!is_safe_linux_bin_str("/tmp/bad\0path"));
        assert_eq!(shell_quote("/usr/bin/kitty"), "/usr/bin/kitty");
        assert_eq!(shell_quote("a'b;rm -rf /"), "'a'\\''b;rm -rf /'");
    }

    #[test]
    fn exec_mode_rejects_world_writable_and_stderr_strips_ansi() {
        assert!(is_safe_exec_mode(0o755));
        assert!(is_safe_exec_mode(0o700));
        assert!(is_safe_exec_mode(0o555));
        assert!(!is_safe_exec_mode(0o644));
        assert!(!is_safe_exec_mode(0o777));
        assert!(!is_safe_exec_mode(0o757));
        assert_eq!(sanitize_for_stderr("kitty\x1b]0;pwn\x07"), "kitty]0;pwn");
    }
}
