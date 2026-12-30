use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::innertube::ORIGIN_YTM;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowserKind {
    Edge,
    Chromium,
    Firefox,
}

impl BrowserKind {
    fn private_flag(self) -> &'static str {
        match self {
            Self::Edge => "--inprivate",
            Self::Chromium => "--incognito",
            Self::Firefox => "--private-window",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Edge => "Edge (InPrivate)",
            Self::Firefox => "Firefox (Private)",
            Self::Chromium => "Browser (Incognito)",
        }
    }
}

fn find_browsers() -> Vec<(PathBuf, BrowserKind)> {
    let mut out: Vec<(PathBuf, BrowserKind)> = Vec::new();
    let mut push_unique = |p: PathBuf, kind: BrowserKind| {
        if p.is_file() && !out.iter().any(|(existing, _)| existing == &p) {
            out.push((p, kind));
        }
    };

    #[cfg(windows)]
    {
        for env_key in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(env_key) {
                let b = PathBuf::from(base);
                push_unique(
                    b.join("Google").join("Chrome").join("Application").join("chrome.exe"),
                    BrowserKind::Chromium,
                );
                push_unique(
                    b.join("Microsoft").join("Edge").join("Application").join("msedge.exe"),
                    BrowserKind::Edge,
                );
                push_unique(
                    b.join("BraveSoftware").join("Brave-Browser").join("Application").join("brave.exe"),
                    BrowserKind::Chromium,
                );
                push_unique(
                    b.join("Chromium").join("Application").join("chrome.exe"),
                    BrowserKind::Chromium,
                );
                push_unique(
                    b.join("Mozilla Firefox").join("firefox.exe"),
                    BrowserKind::Firefox,
                );
            }
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                if !dir.is_absolute() {
                    continue;
                }
                for (bin, kind) in [
                    ("chrome.exe", BrowserKind::Chromium),
                    ("msedge.exe", BrowserKind::Edge),
                    ("brave.exe", BrowserKind::Chromium),
                    ("chromium.exe", BrowserKind::Chromium),
                    ("firefox.exe", BrowserKind::Firefox),
                ] {
                    push_unique(dir.join(bin), kind);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(path_var) = std::env::var_os("PATH") {
            for (bin, kind) in [
                ("google-chrome", BrowserKind::Chromium),
                ("google-chrome-stable", BrowserKind::Chromium),
                ("chromium", BrowserKind::Chromium),
                ("chromium-browser", BrowserKind::Chromium),
                ("brave-browser", BrowserKind::Chromium),
                ("brave", BrowserKind::Chromium),
                ("microsoft-edge", BrowserKind::Edge),
                ("microsoft-edge-stable", BrowserKind::Edge),
                ("firefox", BrowserKind::Firefox),
            ] {
                for dir in std::env::split_paths(&path_var) {
                    if !dir.is_absolute() {
                        continue;
                    }
                    push_unique(dir.join(bin), kind);
                }
            }
        }
    }
    out
}

fn spawn_private(browser: &Path, kind: BrowserKind) -> Result<(), String> {
    let mut child = Command::new(browser)
        .args([kind.private_flag(), ORIGIN_YTM])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: failed to spawn: {e}", browser.display()))?;

    // Watch briefly for immediate startup crashes (e.g. broken shared libraries like missing libsimdutf.so).
    // Valid browsers either keep running or exit 0 when handing off to an existing window.
    let deadline = Instant::now() + Duration::from_millis(350);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let mut err_buf = String::new();
                if let Some(stderr) = child.stderr.take() {
                    let _ = stderr.take(512).read_to_string(&mut err_buf);
                }
                let reason = err_buf.lines().next().unwrap_or("exited immediately").trim();
                return Err(format!("{}: {status} ({reason})", browser.display()));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    // Close our pipe handle? Drop stderr so the detached browser never hits SIGPIPE later.
                    drop(child.stderr.take());
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(35));
            }
            Err(e) => {
                drop(child.stderr.take());
                return Err(format!("{}: wait failed: {e}", browser.display()));
            }
        }
    }
}

/// Opens YouTube Music in a normal incognito/private browser window (zero WebView, zero debugging flags).
/// Automatically falls back to the next installed browser if the first fails to start.
pub fn open_incognito_music() -> Result<&'static str, String> {
    let candidates = find_browsers();
    if candidates.is_empty() {
        return Err(
            "No supported browser (Chrome, Edge, Brave, Chromium, Firefox) found.".to_owned(),
        );
    }
    let mut errors = Vec::new();
    for (path, kind) in candidates {
        match spawn_private(&path, kind) {
            Ok(()) => return Ok(kind.label()),
            Err(e) => errors.push(e),
        }
    }
    Err(format!(
        "All browsers failed to launch:\n  {}",
        errors.join("\n  ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_private_flags_match_vendor() {
        assert_eq!(BrowserKind::Edge.private_flag(), "--inprivate");
        assert_eq!(BrowserKind::Chromium.private_flag(), "--incognito");
        assert_eq!(BrowserKind::Firefox.private_flag(), "--private-window");
    }

    #[cfg(not(windows))]
    #[test]
    fn spawn_private_detects_immediate_nonzero_exit() {
        let res = spawn_private(Path::new("/usr/bin/false"), BrowserKind::Firefox);
        assert!(res.is_err());
    }
}
