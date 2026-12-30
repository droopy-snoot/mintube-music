use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const MAX_COOKIE_BYTES: usize = 64 * 1024;

#[cfg(windows)]
fn is_allowed_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    if !path.is_absolute() {
        return false;
    }
    matches!(
        path.components().next(),
        Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    )
}

#[cfg(not(windows))]
fn is_allowed_path(path: &Path) -> bool {
    path.is_absolute()
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        #[cfg(windows)]
        let home = std::env::var_os("USERPROFILE");
        #[cfg(not(windows))]
        let home = std::env::var_os("HOME");
        if let Some(h) = home {
            return PathBuf::from(h).join(rest);
        }
    }
    PathBuf::from(raw)
}

pub fn config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let appdata = std::env::var_os("APPDATA")?;
        let dir = PathBuf::from(appdata).join("ytm-tui").join("config");
        is_allowed_path(&dir).then_some(dir)
    }
    #[cfg(not(windows))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            let dir = PathBuf::from(xdg).join("ytm-tui");
            if is_allowed_path(&dir) {
                return Some(dir);
            }
        }
        let home = std::env::var_os("HOME")?;
        let dir = PathBuf::from(home).join(".config").join("ytm-tui");
        is_allowed_path(&dir).then_some(dir)
    }
}

pub fn config_file_path() -> Option<PathBuf> {
    Some(config_dir()?.join("config.toml"))
}

fn parse_cookie_file_from_toml(toml_text: &str) -> Option<String> {
    let mut in_auth = false;
    for line in toml_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_auth = trimmed == "[auth]";
            continue;
        }
        if in_auth {
            if let Some(rest) = trimmed.strip_prefix("cookie_file") {
                let rest = rest.trim_start();
                if let Some(val) = rest.strip_prefix('=') {
                    let val = val.trim();
                    let unquoted = val
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))?;
                    if !unquoted.is_empty() {
                        return Some(unquoted.to_owned());
                    }
                }
            }
        }
    }
    None
}

pub fn cookie_file_path() -> Option<PathBuf> {
    if let Some(cfg_path) = config_file_path() {
        if !is_symlink(&cfg_path) {
            if let Ok(text) = fs::read_to_string(&cfg_path) {
                if let Some(raw) = parse_cookie_file_from_toml(&text) {
                    let p = expand_tilde(&raw);
                    if is_allowed_path(&p) {
                        return Some(p);
                    }
                }
            }
        }
    }
    Some(config_dir()?.join("cookies.txt"))
}

pub fn normalize_and_validate_cookie(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Cookie header is empty.");
    }

    // Strip an optional leading "Cookie:" header name (case-insensitive).
    let value = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("cookie:") {
        trimmed[7..].trim()
    } else {
        trimmed
    };

    if value.is_empty() {
        return Err("Cookie header is empty after stripping 'Cookie:'.");
    }
    if value.len() > MAX_COOKIE_BYTES {
        return Err("Cookie header is too large (max 64 KB).");
    }
    if value.starts_with("# Netscape") || value.contains('\t') {
        return Err("Netscape cookies.txt format is not supported. Paste the raw Cookie header value instead.");
    }
    if value.chars().any(|c| c == '\r' || c == '\n' || c.is_control()) {
        return Err("Cookie header must be a single line with no control characters.");
    }

    let has_sapisid = value.split(';').any(|part| {
        part.trim()
            .strip_prefix("SAPISID=")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    });
    if !has_sapisid {
        return Err("Cookie header must contain a non-empty SAPISID= entry.");
    }

    Ok(value.to_owned())
}

#[cfg(windows)]
pub fn is_signed_in() -> bool {
    let Some(path) = cookie_file_path() else {
        return false;
    };
    if is_symlink(&path) {
        return false;
    }
    let Ok(meta) = fs::metadata(&path) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_COOKIE_BYTES as u64 {
        return false;
    }
    fs::read_to_string(&path)
        .map(|s| normalize_and_validate_cookie(&s).is_ok())
        .unwrap_or(false)
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    if !is_allowed_path(dir) {
        return Err("Refusing to write to a non-local or relative path.".to_owned());
    }
    if is_symlink(dir) {
        return Err("Refusing to follow symlinked config directory.".to_owned());
    }
    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|e| format!("Failed to create config directory: {e}"))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_file_atomic(target: &Path, content: &[u8]) -> Result<(), String> {
    if !is_allowed_path(target) {
        return Err("Refusing to write to a non-local or relative path.".to_owned());
    }
    if is_symlink(target) {
        return Err("Refusing to overwrite symlinked file.".to_owned());
    }
    let parent = target
        .parent()
        .ok_or_else(|| "Target path has no parent directory.".to_owned())?;
    ensure_private_dir(parent)?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid target filename.".to_owned())?;
    let tmp = parent.join(format!("{file_name}.mintube.tmp"));
    if is_symlink(&tmp) {
        return Err("Refusing to overwrite symlinked temp file.".to_owned());
    }

    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let mut file: File = opts
        .open(&tmp)
        .map_err(|e| format!("Failed to create temp file: {e}"))?;
    if let Err(e) = file.write_all(content).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed to write file: {e}"));
    }
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }

    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed to finalize file: {e}"));
    }
    Ok(())
}

fn replace_start_pane(toml_text: &str, from_pane: &str, to_pane: &str) -> Option<String> {
    let mut in_ui = false;
    let mut changed = false;
    let mut out = Vec::new();
    let needle = format!("start_pane = \"{from_pane}\"");
    let replacement = format!("start_pane = \"{to_pane}\"");

    for line in toml_text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_ui = trimmed == "[ui]";
            out.push(line.to_owned());
            continue;
        }
        if in_ui && trimmed == needle {
            let eol = if line.ends_with("\r\n") {
                "\r\n"
            } else if line.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            let leading: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            out.push(format!("{leading}{replacement}{eol}"));
            changed = true;
        } else {
            out.push(line.to_owned());
        }
    }

    changed.then(|| out.concat())
}

fn update_start_pane_on_disk(cfg_path: &Path, from_pane: &str, to_pane: &str) {
    if is_symlink(cfg_path) || !cfg_path.is_file() {
        return;
    }
    if let Ok(text) = fs::read_to_string(cfg_path) {
        if let Some(updated) = replace_start_pane(&text, from_pane, to_pane) {
            let _ = write_file_atomic(cfg_path, updated.as_bytes());
        }
    }
}

pub fn save_cookie_to(cookie_path: &Path, cfg_path: Option<&Path>, raw: &str) -> Result<String, String> {
    let normalized = normalize_and_validate_cookie(raw).map_err(str::to_owned)?;
    let res = write_file_atomic(cookie_path, normalized.as_bytes());
    // Best-effort clear of the in-memory copy before returning.
    let mut buf = normalized.into_bytes();
    buf.fill(0);
    res?;
    if let Some(cfg) = cfg_path {
        update_start_pane_on_disk(cfg, "search", "home");
    }
    Ok(cookie_path.to_string_lossy().into_owned())
}

pub fn save_cookie(raw: &str) -> Result<String, String> {
    let cookie_path = cookie_file_path()
        .ok_or_else(|| "Could not determine ytm-tui cookies.txt path.".to_owned())?;
    let cfg_path = config_file_path();
    save_cookie_to(&cookie_path, cfg_path.as_deref(), raw)
}

pub fn delete_cookie_at(cookie_path: &Path, cfg_path: Option<&Path>) -> Result<bool, String> {
    if !is_allowed_path(cookie_path) {
        return Err("Refusing to remove a non-local or relative path.".to_owned());
    }
    if is_symlink(cookie_path) {
        return Err("Refusing to remove symlinked cookies.txt.".to_owned());
    }
    let existed = if cookie_path.exists() {
        fs::remove_file(cookie_path)
            .map_err(|e| format!("Failed to remove cookies.txt: {e}"))?;
        true
    } else {
        false
    };
    if let Some(cfg) = cfg_path {
        update_start_pane_on_disk(cfg, "home", "search");
    }
    Ok(existed)
}

pub fn delete_cookie() -> Result<(bool, String), String> {
    let cookie_path = cookie_file_path()
        .ok_or_else(|| "Could not determine ytm-tui cookies.txt path.".to_owned())?;
    let cfg_path = config_file_path();
    let existed = delete_cookie_at(&cookie_path, cfg_path.as_deref())?;
    Ok((existed, cookie_path.to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_strips_cookie_prefix() {
        let ok = normalize_and_validate_cookie("  Cookie: SID=abc; SAPISID=xyz123; HSID=def \r\n")
            .expect("valid cookie");
        assert_eq!(ok, "SID=abc; SAPISID=xyz123; HSID=def");

        let ok_lower = normalize_and_validate_cookie("cookie: __Secure-1PAPISID=1; SAPISID=abc")
            .expect("valid lowercase prefix");
        assert_eq!(ok_lower, "__Secure-1PAPISID=1; SAPISID=abc");
    }

    #[test]
    fn rejects_invalid_or_unsafe_cookie_inputs() {
        assert!(normalize_and_validate_cookie("").is_err());
        assert!(normalize_and_validate_cookie("Cookie:   ").is_err());
        assert!(normalize_and_validate_cookie("SID=abc; HSID=def").is_err());
        assert!(normalize_and_validate_cookie("NOTSAPISID=xyz").is_err());
        assert!(normalize_and_validate_cookie("SAPISID=; SID=abc").is_err());
        assert!(normalize_and_validate_cookie("# Netscape HTTP Cookie File\nfoo").is_err());
        assert!(normalize_and_validate_cookie(".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tabc").is_err());
        assert!(normalize_and_validate_cookie("SAPISID=abc\r\nX-Evil: 1").is_err());
        assert!(normalize_and_validate_cookie("SAPISID=abc\0def").is_err());
        let huge = format!("SAPISID={}", "a".repeat(MAX_COOKIE_BYTES + 10));
        assert!(normalize_and_validate_cookie(&huge).is_err());
    }

    #[test]
    fn parses_cookie_file_and_updates_start_pane_only_in_ui_section() {
        let toml = "# comment\n[auth]\nkind = \"cookie\"\ncookie_file = \"~/custom/cookies.txt\"\n\n[ui]\nstart_pane = \"search\"\n";
        assert_eq!(
            parse_cookie_file_from_toml(toml).as_deref(),
            Some("~/custom/cookies.txt")
        );
        let updated = replace_start_pane(toml, "search", "home").expect("updated");
        assert!(updated.contains("start_pane = \"home\""));
        assert!(updated.contains("cookie_file = \"~/custom/cookies.txt\""));
        assert!(replace_start_pane(toml, "home", "search").is_none());
    }

    #[test]
    fn save_and_delete_cookie_atomically_in_temp_dir() {
        let dir = std::env::temp_dir().join(format!("mintube-auth-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cookie_path = dir.join("cookies.txt");
        let cfg_path = dir.join("config.toml");
        fs::write(&cfg_path, "[ui]\nstart_pane = \"search\"\n").unwrap();

        save_cookie_to(&cookie_path, Some(&cfg_path), "Cookie: SID=1; SAPISID=tok").unwrap();
        assert_eq!(fs::read_to_string(&cookie_path).unwrap(), "SID=1; SAPISID=tok");
        assert!(fs::read_to_string(&cfg_path).unwrap().contains("start_pane = \"home\""));

        let existed = delete_cookie_at(&cookie_path, Some(&cfg_path)).unwrap();
        assert!(existed);
        assert!(!cookie_path.exists());
        assert!(fs::read_to_string(&cfg_path).unwrap().contains("start_pane = \"search\""));
        assert!(!delete_cookie_at(&cookie_path, Some(&cfg_path)).unwrap());

        let _ = fs::remove_dir_all(&dir);
    }
}
