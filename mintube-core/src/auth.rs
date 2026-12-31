use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};

use crate::innertube::{now_unix_i64, ORIGIN_YTM};

pub const MAX_COOKIE_BYTES: usize = 64 * 1024;
const ROTATE_URL: &str = "https://accounts.google.com/RotateCookies";
const ACCOUNT_MENU_URL: &str = "https://music.youtube.com/youtubei/v1/account/account_menu?prettyPrint=false";
const ACCOUNTS_LIST_URL: &str = "https://music.youtube.com/youtubei/v1/account/accounts_list?prettyPrint=false";
const SWITCHER_URL: &str = "https://music.youtube.com/getAccountSwitcherEndpoint";
pub const ROTATE_MIN_INTERVAL_SECS: i64 = 600; // 10 min minimum between RotateCookies calls

static LAST_ROTATE_UNIX: AtomicI64 = AtomicI64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProfile {
    pub name: String,
    pub byline: String,
    pub handle: String,
    pub page_id: Option<String>,
    pub authuser: String,
    pub is_selected: bool,
}

fn default_authuser() -> String {
    "0".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedProfile {
    pub page_id: Option<String>,
    #[serde(default = "default_authuser")]
    pub authuser: String,
    #[serde(default)]
    pub name: Option<String>,
}

impl Default for SelectedProfile {
    fn default() -> Self {
        Self {
            page_id: None,
            authuser: default_authuser(),
            name: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthStatus {
    Guest,
    SignedIn {
        account_name: Option<String>,
        is_premium: bool,
    },
    /// YouTube refused the session.
    Expired {
        reason: String,
    },
    /// YouTube gave no answer about the session, for example without network.
    Unknown {
        reason: String,
    },
}

impl AuthStatus {
    /// Without an answer, what was known before still stands.
    pub fn or(self, before: &AuthStatus) -> AuthStatus {
        match self {
            AuthStatus::Unknown { .. } => before.clone(),
            answer => answer,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RotateResult {
    Updated { cookie: String, changed: Vec<String> },
    Unchanged,
    Throttled,
    Skipped(String),
    Failed(String),
}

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
        let dir = PathBuf::from(std::env::var_os("APPDATA")?)
            .join("ytm-tui")
            .join("config");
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
        let dir = PathBuf::from(std::env::var_os("HOME")?)
            .join(".config")
            .join("ytm-tui");
        is_allowed_path(&dir).then_some(dir)
    }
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
                if let Some(val) = rest.trim_start().strip_prefix('=') {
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
    let dir = config_dir()?;
    let cfg_path = dir.join("config.toml");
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
    Some(dir.join("cookies.txt"))
}

pub fn normalize_and_validate_cookie(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Cookie header is empty.");
    }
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
    if get_cookie_value(value, "SAPISID").is_none() {
        return Err("Cookie header must contain a non-empty SAPISID= entry.");
    }
    Ok(value.to_owned())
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
    if !is_allowed_path(parent) {
        return Err("Refusing to write to a non-local or relative directory.".to_owned());
    }
    if is_symlink(parent) {
        return Err("Refusing to follow symlinked config directory.".to_owned());
    }
    if !parent.exists() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config directory: {e}"))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }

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

pub fn load_cookie_header() -> Option<String> {
    let path = cookie_file_path()?;
    if is_symlink(&path) {
        return None;
    }
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_COOKIE_BYTES as u64 {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub fn save_cookie(raw: &str) -> Result<String, String> {
    let path = cookie_file_path().ok_or_else(|| "Could not determine cookies.txt path.".to_owned())?;
    let normalized = normalize_and_validate_cookie(raw).map_err(str::to_owned)?;
    let res = write_file_atomic(&path, normalized.as_bytes());
    if res.is_ok() {
        let _ = clear_selected_profile();
    }
    let mut buf = normalized.into_bytes();
    buf.fill(0);
    res?;
    Ok(path.to_string_lossy().into_owned())
}

pub fn delete_cookie() -> Result<(bool, String), String> {
    let path = cookie_file_path().ok_or_else(|| "Could not determine cookies.txt path.".to_owned())?;
    if !is_allowed_path(&path) {
        return Err("Refusing to remove a non-local or relative path.".to_owned());
    }
    if is_symlink(&path) {
        return Err("Refusing to remove symlinked cookies.txt.".to_owned());
    }
    let existed = if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("Failed to remove cookies.txt: {e}"))?;
        true
    } else {
        false
    };
    let _ = clear_selected_profile();
    Ok((existed, path.to_string_lossy().into_owned()))
}

pub fn profile_file_path() -> Option<PathBuf> {
    Some(config_dir()?.join("profile.json"))
}

fn sanitize_numeric_id(raw: &str, max_len: usize) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() || t.len() > max_len || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(t.to_owned())
}

pub fn load_selected_profile() -> SelectedProfile {
    let Some(path) = profile_file_path() else {
        return SelectedProfile::default();
    };
    if is_symlink(&path) {
        return SelectedProfile::default();
    }
    let Ok(meta) = fs::metadata(&path) else {
        return SelectedProfile::default();
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > 8192 {
        return SelectedProfile::default();
    }
    let Ok(text) = fs::read_to_string(&path) else {
        return SelectedProfile::default();
    };
    let Ok(mut p) = serde_json::from_str::<SelectedProfile>(&text) else {
        return SelectedProfile::default();
    };
    p.page_id = p.page_id.as_deref().and_then(|s| sanitize_numeric_id(s, 64));
    p.authuser = sanitize_numeric_id(&p.authuser, 4).unwrap_or_else(default_authuser);
    p
}

pub fn save_selected_profile(profile: &SelectedProfile) -> Result<String, String> {
    let path = profile_file_path().ok_or_else(|| "Could not determine profile.json path.".to_owned())?;
    let clean = SelectedProfile {
        page_id: profile.page_id.as_deref().and_then(|s| sanitize_numeric_id(s, 64)),
        authuser: sanitize_numeric_id(&profile.authuser, 4).unwrap_or_else(default_authuser),
        name: profile.name.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
    };
    let bytes = serde_json::to_vec_pretty(&clean).map_err(|e| format!("encode profile: {e}"))?;
    write_file_atomic(&path, &bytes)?;
    Ok(path.to_string_lossy().into_owned())
}

pub fn clear_selected_profile() -> Result<(), String> {
    let Some(path) = profile_file_path() else {
        return Ok(());
    };
    if !is_allowed_path(&path) || is_symlink(&path) {
        return Ok(());
    }
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("Failed to remove profile.json: {e}"))?;
    }
    Ok(())
}

pub fn profile_headers(profile: &SelectedProfile) -> (String, Option<String>) {
    let au = sanitize_numeric_id(&profile.authuser, 4).unwrap_or_else(default_authuser);
    let pid = profile.page_id.as_deref().and_then(|s| sanitize_numeric_id(s, 64));
    (au, pid)
}

pub fn apply_profile_context(context: &mut Value, profile: &SelectedProfile) {
    if let Some(pid) = profile.page_id.as_deref().and_then(|s| sanitize_numeric_id(s, 64)) {
        if let Some(obj) = context.as_object_mut() {
            let user = obj.entry("user").or_insert_with(|| json!({}));
            if let Some(uobj) = user.as_object_mut() {
                uobj.insert("onBehalfOfUser".to_owned(), json!(pid));
            }
        }
    }
}

pub fn get_cookie_value<'a>(cookie_header: &'a str, name: &str) -> Option<&'a str> {
    cookie_header.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        (k.trim() == name && !v.trim().is_empty()).then_some(v.trim())
    })
}

fn sha1_hex(input: &str) -> String {
    let mut h = Sha1::new();
    h.update(input.as_bytes());
    let mut hex = String::with_capacity(40);
    for b in h.finalize() {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

#[cfg(test)]
pub fn make_sapisidhash(sapisid: &str, origin: &str, now_secs: u64) -> String {
    let hex = sha1_hex(&format!("{now_secs} {sapisid} {origin}"));
    format!("SAPISIDHASH {now_secs}_{hex}")
}

/// Build the full YouTube Music `Authorization` header (`SAPISIDHASH`, `SAPISID1PHASH`, `SAPISID3PHASH`).
pub fn build_auth_header(cookie_header: &str, origin: &str, now_secs: u64) -> Option<String> {
    let mut parts = Vec::with_capacity(3);
    for (scheme, key) in [
        ("SAPISIDHASH", "SAPISID"),
        ("SAPISID1PHASH", "__Secure-1PAPISID"),
        ("SAPISID3PHASH", "__Secure-3PAPISID"),
    ] {
        if let Some(secret) = get_cookie_value(cookie_header, key) {
            let hex = sha1_hex(&format!("{now_secs} {secret} {origin}"));
            parts.push(format!("{scheme} {now_secs}_{hex}"));
        }
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn parse_cookie_pairs(header: &str) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for part in header.split(';') {
        let trimmed = part.trim();
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key.is_empty() || val.is_empty() {
            continue;
        }
        if let Some(existing) = pairs.iter_mut().find(|(ek, _)| ek == key) {
            existing.1 = val.to_owned();
        } else {
            pairs.push((key.to_owned(), val.to_owned()));
        }
    }
    pairs
}

fn is_safe_cookie_piece(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(|c| c == ';' || c == '\r' || c == '\n' || c.is_control())
}

/// Merge HTTP `Set-Cookie` response headers into an existing single-line `Cookie` header.
/// Returns `(merged_header, changed_cookie_names)`. Never includes secret values in the name list.
pub fn merge_set_cookies(existing: &str, set_cookies: &[String]) -> (String, Vec<String>) {
    let mut pairs = parse_cookie_pairs(existing);
    let mut changed = Vec::new();

    for raw_sc in set_cookies {
        let mut iter = raw_sc.split(';');
        let Some(first) = iter.next() else {
            continue;
        };
        let Some((raw_k, raw_v)) = first.trim().split_once('=') else {
            continue;
        };
        let key = raw_k.trim();
        let val = raw_v.trim();
        // Skip deleted/expired cookies so we never wipe a working session token blindly.
        let is_deleted = val.is_empty()
            || val.eq_ignore_ascii_case("deleted")
            || iter.any(|attr| {
                let a = attr.trim().to_ascii_lowercase();
                a == "max-age=0" || a.starts_with("max-age=-")
            });
        if is_deleted || !is_safe_cookie_piece(key) || !is_safe_cookie_piece(val) {
            continue;
        }
        if let Some(slot) = pairs.iter_mut().find(|(ek, _)| ek == key) {
            if slot.1 != val {
                slot.1 = val.to_owned();
                if !changed.iter().any(|n| n == key) {
                    changed.push(key.to_owned());
                }
            }
        } else {
            pairs.push((key.to_owned(), val.to_owned()));
            if !changed.iter().any(|n| n == key) {
                changed.push(key.to_owned());
            }
        }
    }

    let merged = pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    (merged, changed)
}

/// Persist any rotated `Set-Cookie` tokens returned by Google/YouTube Music back to `cookies.txt`.
/// Returns `Some((merged_cookie, changed_names))` only if at least one cookie changed and saved cleanly.
pub fn persist_set_cookies(existing: &str, set_cookies: &[String]) -> Option<(String, Vec<String>)> {
    if set_cookies.is_empty() {
        return None;
    }
    let (merged, changed) = merge_set_cookies(existing, set_cookies);
    if changed.is_empty() || merged.len() > MAX_COOKIE_BYTES {
        return None;
    }
    if normalize_and_validate_cookie(&merged).is_err() {
        return None;
    }
    if let Some(path) = cookie_file_path() {
        if write_file_atomic(&path, merged.as_bytes()).is_ok() {
            return Some((merged, changed));
        }
    }
    None
}

/// Pure-Rust, zero-WebView cookie rotation against Google's `RotateCookies` endpoint.
/// Keeps `__Secure-1PSIDTS` / `__Secure-3PSIDTS` / `SIDCC` fresh for signed-in / Premium users.
pub fn rotate_cookies(
    agent: &crate::http::Client,
    current_cookie: &str,
    user_agent: &str,
    force: bool,
) -> RotateResult {
    let now = now_unix_i64();
    let prev = LAST_ROTATE_UNIX.load(Ordering::Relaxed);
    if !force && prev > 0 && now.saturating_sub(prev) < ROTATE_MIN_INTERVAL_SECS {
        return RotateResult::Throttled;
    }
    LAST_ROTATE_UNIX.store(now, Ordering::Relaxed);

    let resp = match agent
        .post(ROTATE_URL)
        .set("User-Agent", user_agent)
        .set("Origin", "https://accounts.google.com")
        .set("Referer", "https://accounts.google.com/")
        .set("Content-Type", "application/json")
        .set("Cookie", current_cookie)
        .send_json(json!([0, "-0000000000000000000"]))
    {
        Ok(r) => r,
        Err(e) => return RotateResult::Failed(e),
    };

    let status = resp.status();
    if status == 401 || status == 403 {
        // cookies.txt exported from music.youtube.com only carries .youtube.com cookies, not
        // accounts.google.com host-only cookies (__Host-1PLSID). Fall back to refreshing
        // directly from music.youtube.com Set-Cookie headers; account_menu determines validity.
        if let Ok(ytm_resp) = agent
            .get(ORIGIN_YTM)
            .set("User-Agent", user_agent)
            .set("Accept-Language", "en-US,en;q=0.9")
            .set("Cookie", current_cookie)
            .call()
        {
            if let Some((cookie, changed)) =
                persist_set_cookies(current_cookie, &ytm_resp.set_cookies())
            {
                return RotateResult::Updated { cookie, changed };
            }
        }
        return RotateResult::Skipped(format!(
            "RotateCookies HTTP {status} (expected without accounts.google.com LSID cookies)"
        ));
    }
    if status >= 400 {
        return RotateResult::Failed(format!("RotateCookies HTTP {status}"));
    }

    let set_cookies = resp.set_cookies();
    match persist_set_cookies(current_cookie, &set_cookies) {
        Some((cookie, changed)) => RotateResult::Updated { cookie, changed },
        None => RotateResult::Unchanged,
    }
}

fn find_account_name(v: &Value) -> Option<String> {
    match v {
        Value::Object(map) => {
            if let Some(hdr) = map.get("activeAccountHeaderRenderer") {
                if let Some(s) = hdr
                    .get("accountName")
                    .and_then(|a| a.get("runs"))
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|r| r.get("text"))
                    .and_then(Value::as_str)
                {
                    let t = s.trim();
                    if !t.is_empty() {
                        return Some(t.to_owned());
                    }
                }
                if let Some(s) = hdr
                    .get("accountName")
                    .and_then(|a| a.get("simpleText"))
                    .and_then(Value::as_str)
                {
                    let t = s.trim();
                    if !t.is_empty() {
                        return Some(t.to_owned());
                    }
                }
            }
            map.values().find_map(find_account_name)
        }
        Value::Array(arr) => arr.iter().find_map(find_account_name),
        _ => None,
    }
}

fn contains_premium_marker(v: &Value) -> bool {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if k == "iconType" {
                    if let Some(s) = val.as_str() {
                        if s.contains("PREMIUM") || s.contains("UNLIMITED") {
                            return true;
                        }
                    }
                }
                if k == "text" || k == "simpleText" {
                    if let Some(s) = val.as_str() {
                        let lower = s.to_ascii_lowercase();
                        if lower.contains("your premium")
                            || lower.contains("music premium")
                            || lower.contains("youtube premium")
                            || lower.contains("paid memberships")
                        {
                            // "Get Music Premium" is an upsell for free accounts, not an active subscription.
                            if !lower.starts_with("get ") && !lower.contains("try ") && !lower.contains("upgrade") {
                                if lower.contains("your premium") || lower.contains("music premium") {
                                    return true;
                                }
                            }
                        }
                    }
                }
                if contains_premium_marker(val) {
                    return true;
                }
            }
            false
        }
        Value::Array(arr) => arr.iter().any(contains_premium_marker),
        _ => false,
    }
}

pub fn parse_account_menu_status(json: &Value) -> AuthStatus {
    let logged_in = json
        .get("responseContext")
        .and_then(|rc| rc.get("serviceTrackingParams"))
        .and_then(Value::as_array)
        .map(|params| {
            params.iter().any(|p| {
                p.get("params")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter().any(|kv| {
                            kv.get("key").and_then(Value::as_str) == Some("logged_in")
                                && kv.get("value").and_then(Value::as_str) == Some("1")
                        })
                    })
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);

    let account_name = find_account_name(json);
    if logged_in || account_name.is_some() {
        AuthStatus::SignedIn {
            account_name,
            is_premium: contains_premium_marker(json),
        }
    } else {
        AuthStatus::Expired {
            reason: "session rejected (logged out)".to_owned(),
        }
    }
}

/// Check live YouTube Music session health and detect YouTube/Music Premium status.
pub fn check_auth_status(
    agent: &crate::http::Client,
    cookie: Option<&str>,
    visitor_data: Option<&str>,
    user_agent: &str,
    client_id: &str,
    client_version: &str,
) -> (AuthStatus, Option<(String, Vec<String>)>) {
    let Some(cookie_hdr) = cookie else {
        return (AuthStatus::Guest, None);
    };
    let profile = load_selected_profile();
    let mut client_json = json!({
        "clientName": "WEB_REMIX",
        "clientVersion": client_version,
        "hl": "en",
        "gl": "US",
    });
    if let Some(vd) = visitor_data {
        client_json["visitorData"] = json!(vd);
    }
    let mut context = json!({ "client": client_json });
    apply_profile_context(&mut context, &profile);
    let body = json!({ "context": context });
    let mut req = agent
        .post(ACCOUNT_MENU_URL)
        .set("User-Agent", user_agent)
        .set("X-YouTube-Client-Name", client_id)
        .set("X-YouTube-Client-Version", client_version)
        .set("Origin", ORIGIN_YTM)
        .set("X-Origin", ORIGIN_YTM)
        .set("Referer", "https://music.youtube.com/")
        .set("Content-Type", "application/json")
        .set("Cookie", cookie_hdr);
    let (au, pid) = profile_headers(&profile);
    req = req.set("X-Goog-AuthUser", &au);
    if let Some(ref p) = pid {
        req = req.set("X-Goog-PageId", p);
    }
    if let Some(auth) = build_auth_header(cookie_hdr, ORIGIN_YTM, now_unix_i64().max(0) as u64) {
        req = req.set("Authorization", &auth);
    }

    let resp = match req.send_json(body) {
        Ok(r) => r,
        Err(e) => {
            return (AuthStatus::Unknown { reason: e }, None);
        }
    };
    let rotated = persist_set_cookies(cookie_hdr, &resp.set_cookies());
    let status = resp.status();
    if status == 401 || status == 403 {
        return (
            AuthStatus::Expired {
                reason: format!("HTTP {status}"),
            },
            rotated,
        );
    }
    if status >= 400 {
        return (
            AuthStatus::Unknown {
                reason: format!("HTTP {status}"),
            },
            rotated,
        );
    }
    match resp.into_json::<Value>() {
        Ok(val) => (parse_account_menu_status(&val), rotated),
        Err(e) => (AuthStatus::Unknown { reason: e }, rotated),
    }
}

fn extract_text_field(v: Option<&Value>) -> String {
    let Some(v) = v else {
        return String::new();
    };
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return s.trim().to_owned();
    }
    if let Some(runs) = v.get("runs").and_then(Value::as_array) {
        let mut out = String::new();
        for r in runs {
            if let Some(t) = r.get("text").and_then(Value::as_str) {
                out.push_str(t);
            }
        }
        return out.trim().to_owned();
    }
    String::new()
}

fn find_str_recursive<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    match v {
        Value::Object(map) => map
            .get(key)
            .and_then(Value::as_str)
            .or_else(|| map.values().find_map(|c| find_str_recursive(c, key))),
        Value::Array(arr) => arr.iter().find_map(|c| find_str_recursive(c, key)),
        _ => None,
    }
}

fn collect_account_items(v: &Value, default_authuser: &str, out: &mut Vec<AccountProfile>) {
    match v {
        Value::Object(map) => {
            for key in ["accountItem", "accountItemRenderer"] {
                let Some(item) = map.get(key) else {
                    continue;
                };
                let name = extract_text_field(item.get("accountName"));
                let Some(endpoint) = item.get("serviceEndpoint").filter(|_| !name.is_empty()) else {
                    continue;
                };
                let byline = extract_text_field(item.get("accountByline"));
                let handle = extract_text_field(item.get("channelHandle"));
                let is_selected = item.get("isSelected").and_then(Value::as_bool).unwrap_or(false);

                let mut page_id: Option<String> = find_str_recursive(endpoint, "pageId")
                    .and_then(|s| sanitize_numeric_id(s, 64));
                let mut authuser = find_str_recursive(endpoint, "signinUrl")
                    .and_then(|u| u.split("authuser").nth(1))
                    .map(|u| {
                        u.trim_start_matches("%253D")
                            .trim_start_matches("%3D")
                            .trim_start_matches('=')
                    })
                    .map(|u| u.chars().take_while(char::is_ascii_digit).collect::<String>())
                    .and_then(|s| sanitize_numeric_id(&s, 4))
                    .unwrap_or_else(|| default_authuser.to_owned());

                if let Some(tokens) = endpoint
                    .pointer("/selectActiveIdentityEndpoint/supportedTokens")
                    .and_then(Value::as_array)
                {
                    for tok in tokens {
                        if let Some(au) = tok.pointer("/accountSigninInfo/authuser") {
                            if let Some(s) = au.as_str().and_then(|s| sanitize_numeric_id(s, 4)) {
                                authuser = s;
                            } else if let Some(n) = au.as_u64() {
                                authuser = n.to_string();
                            }
                        }
                        if page_id.is_none() {
                            if let Some(ds) = tok
                                .pointer("/datasyncIdToken/datasyncIdToken")
                                .and_then(Value::as_str)
                            {
                                // Brand accounts look like "<brandPageId>||<gaiaId>"; primary accounts look like "<gaiaId>||"
                                if let Some((left, right)) = ds.split_once("||") {
                                    if !right.is_empty() {
                                        if let Some(pid) = sanitize_numeric_id(left, 64) {
                                            page_id = Some(pid);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                let dup = out
                    .iter()
                    .any(|p| p.page_id == page_id && p.authuser == authuser && p.name == name);
                if !dup {
                    out.push(AccountProfile {
                        name,
                        byline,
                        handle,
                        page_id,
                        authuser,
                        is_selected,
                    });
                }
            }
            for child in map.values() {
                collect_account_items(child, default_authuser, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_account_items(child, default_authuser, out);
            }
        }
        _ => {}
    }
}

pub fn parse_account_profiles(json: &Value, default_authuser: &str) -> Vec<AccountProfile> {
    let mut out = Vec::new();
    collect_account_items(json, default_authuser, &mut out);
    out
}

/// Fetch all YouTube Music profiles / Brand Accounts available on the signed-in Google session.
pub fn fetch_account_profiles(
    agent: &crate::http::Client,
    cookie: &str,
    visitor_data: Option<&str>,
    user_agent: &str,
    client_id: &str,
    client_version: &str,
) -> Result<Vec<AccountProfile>, String> {
    let selected = load_selected_profile();
    let auth = build_auth_header(cookie, ORIGIN_YTM, now_unix_i64().max(0) as u64);
    let mut profiles = Vec::new();
    let mut err_notes = Vec::new();

    // 1. Try YouTube Music's web account switcher endpoint (lists all personal & Brand Accounts;
    //    JSON payload follows an anti-XSSI prefix like `)]}'`).
    let mut sw_req = agent
        .get(SWITCHER_URL)
        .set("User-Agent", user_agent)
        .set("Origin", ORIGIN_YTM)
        .set("X-Origin", ORIGIN_YTM)
        .set("Referer", "https://music.youtube.com/")
        .set("X-Goog-AuthUser", "0")
        .set("Cookie", cookie);
    if let Some(ref a) = auth {
        sw_req = sw_req.set("Authorization", a);
    }
    match sw_req.call() {
        Ok(resp) if resp.status() < 400 => {
            let _ = persist_set_cookies(cookie, &resp.set_cookies());
            if let Ok(raw) = resp.into_string() {
                if let Some(val) = raw
                    .find('{')
                    .and_then(|i| serde_json::from_str::<Value>(&raw[i..]).ok())
                {
                    profiles = parse_account_profiles(&val, "0");
                } else {
                    err_notes.push("switcher: invalid JSON".to_owned());
                }
            }
        }
        Ok(resp) => err_notes.push(format!("switcher HTTP {}", resp.status())),
        Err(e) => err_notes.push(format!("switcher: {e}")),
    }

    // 2. Fallback to InnerTube `account/accounts_list` when switcher returned nothing.
    if profiles.is_empty() {
        let mut client_json = json!({
            "clientName": "WEB_REMIX",
            "clientVersion": client_version,
            "hl": "en",
            "gl": "US",
        });
        if let Some(vd) = visitor_data {
            client_json["visitorData"] = json!(vd);
        }
        let body = json!({
            "context": { "client": client_json },
            "requestType": "ACCOUNTS_LIST_REQUEST_TYPE_CHANNEL_SWITCHER",
            "callCircumstance": "SWITCHING_USERS_FULL",
        });
        let mut req = agent
            .post(ACCOUNTS_LIST_URL)
            .set("User-Agent", user_agent)
            .set("X-YouTube-Client-Name", client_id)
            .set("X-YouTube-Client-Version", client_version)
            .set("Origin", ORIGIN_YTM)
            .set("X-Origin", ORIGIN_YTM)
            .set("Referer", "https://music.youtube.com/")
            .set("X-Goog-AuthUser", "0")
            .set("Content-Type", "application/json")
            .set("Cookie", cookie);
        if let Some(ref a) = auth {
            req = req.set("Authorization", a);
        }
        match req.send_json(body) {
            Ok(resp) if resp.status() < 400 => {
                let _ = persist_set_cookies(cookie, &resp.set_cookies());
                match resp.into_json::<Value>() {
                    Ok(val) => profiles = parse_account_profiles(&val, "0"),
                    Err(e) => err_notes.push(format!("accounts_list: {e}")),
                }
            }
            Ok(resp) => err_notes.push(format!("accounts_list HTTP {}", resp.status())),
            Err(e) => err_notes.push(format!("accounts_list: {e}")),
        }
    }

    if profiles.is_empty() && !err_notes.is_empty() {
        return Err(err_notes.join(" | "));
    }
    for p in &mut profiles {
        if selected.page_id.is_some() || selected.authuser != "0" {
            p.is_selected = p.page_id == selected.page_id && p.authuser == selected.authuser;
        }
    }
    Ok(profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_full_sapisid_authorization_header() {
        let cookie = "SID=a; SAPISID=one; __Secure-1PAPISID=two; __Secure-3PAPISID=three";
        let hdr = build_auth_header(cookie, ORIGIN_YTM, 1700000000).expect("auth header");
        assert!(hdr.starts_with("SAPISIDHASH 1700000000_"));
        assert!(hdr.contains(" SAPISID1PHASH 1700000000_"));
        assert!(hdr.contains(" SAPISID3PHASH 1700000000_"));
        assert_eq!(hdr.split(' ').count(), 6);
    }

    #[test]
    fn merges_set_cookies_without_dropping_existing_or_applying_deletes() {
        let existing = "SID=keep; SAPISID=orig; __Secure-1PSIDTS=oldts; SIDCC=oldcc";
        let incoming = vec![
            "__Secure-1PSIDTS=newts; Path=/; Secure; HttpOnly; SameSite=Lax".to_owned(),
            "SIDCC=oldcc; Path=/".to_owned(), // unchanged
            "__Secure-3PSIDTS=brandnew; Path=/; Secure".to_owned(),
            "SAPISID=deleted; Max-Age=0; Path=/".to_owned(), // must NOT wipe
            "BAD=val\r\nEvil: 1; Path=/".to_owned(), // must reject CRLF
        ];
        let (merged, changed) = merge_set_cookies(existing, &incoming);
        assert_eq!(get_cookie_value(&merged, "SID"), Some("keep"));
        assert_eq!(get_cookie_value(&merged, "SAPISID"), Some("orig"));
        assert_eq!(get_cookie_value(&merged, "__Secure-1PSIDTS"), Some("newts"));
        assert_eq!(get_cookie_value(&merged, "__Secure-3PSIDTS"), Some("brandnew"));
        assert_eq!(changed, vec!["__Secure-1PSIDTS", "__Secure-3PSIDTS"]);
    }

    #[test]
    fn validates_cookie_header_strictly() {
        assert_eq!(
            normalize_and_validate_cookie("Cookie: SID=1; SAPISID=ok").unwrap(),
            "SID=1; SAPISID=ok"
        );
        assert!(normalize_and_validate_cookie("SID=1").is_err());
        assert!(normalize_and_validate_cookie("# Netscape HTTP Cookie File\nx").is_err());
        assert!(normalize_and_validate_cookie("SAPISID=ok\r\nInjected: 1").is_err());
    }

    #[test]
    fn parses_account_menu_signed_in_premium_and_logged_out() {
        let premium_json = json!({
            "responseContext": {
                "serviceTrackingParams": [
                    { "params": [{ "key": "logged_in", "value": "1" }] }
                ]
            },
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Lucas" }] }
                                }
                            },
                            "sections": [{
                                "multiPageMenuSectionRenderer": {
                                    "items": [{
                                        "compactLinkRenderer": {
                                            "title": { "runs": [{ "text": "Your Premium benefits" }] }
                                        }
                                    }]
                                }
                            }]
                        }
                    }
                }
            }]
        });
        assert_eq!(
            parse_account_menu_status(&premium_json),
            AuthStatus::SignedIn {
                account_name: Some("Lucas".to_owned()),
                is_premium: true,
            }
        );

        let free_json = json!({
            "responseContext": {
                "serviceTrackingParams": [
                    { "params": [{ "key": "logged_in", "value": "1" }] }
                ]
            },
            "text": "Get Music Premium"
        });
        assert_eq!(
            parse_account_menu_status(&free_json),
            AuthStatus::SignedIn {
                account_name: None,
                is_premium: false,
            }
        );

        let guest_json = json!({
            "responseContext": {
                "serviceTrackingParams": [
                    { "params": [{ "key": "logged_in", "value": "0" }] }
                ]
            }
        });
        assert!(matches!(
            parse_account_menu_status(&guest_json),
            AuthStatus::Expired { .. }
        ));
    }

    #[test]
    fn no_answer_keeps_what_was_known() {
        let signed_in = AuthStatus::SignedIn { account_name: None, is_premium: true };
        let expired = AuthStatus::Expired { reason: "HTTP 401".to_owned() };
        let unknown = AuthStatus::Unknown { reason: "offline".to_owned() };
        assert_eq!(unknown.clone().or(&signed_in), signed_in);
        assert_eq!(unknown.or(&expired), expired);
        assert_eq!(expired.clone().or(&signed_in), expired);
        assert_eq!(signed_in.clone().or(&expired), signed_in);
    }

    #[test]
    fn parses_multiple_profiles_and_brand_accounts() {
        let accounts_json = json!({
            "actions": [{
                "getMultiPageMenuAction": {
                    "menu": {
                        "multiPageMenuRenderer": {
                            "sections": [{
                                "accountSectionListRenderer": {
                                    "contents": [{
                                        "accountItemSectionRenderer": {
                                            "contents": [
                                                {
                                                    "accountItemRenderer": {
                                                        "accountName": { "simpleText": "Personal" },
                                                        "accountByline": { "simpleText": "No subscribers" },
                                                        "isSelected": true,
                                                        "serviceEndpoint": {
                                                            "selectActiveIdentityEndpoint": {
                                                                "supportedTokens": [
                                                                    { "datasyncIdToken": { "datasyncIdToken": "111222333444||" } }
                                                                ]
                                                            }
                                                        }
                                                    }
                                                },
                                                {
                                                    "accountItemRenderer": {
                                                        "accountName": { "runs": [{ "text": "Gaming Channel" }] },
                                                        "channelHandle": { "simpleText": "@gaming" },
                                                        "isSelected": false,
                                                        "serviceEndpoint": {
                                                            "selectActiveIdentityEndpoint": {
                                                                "supportedTokens": [
                                                                    { "pageIdToken": { "pageId": "101234567890123456789" } }
                                                                ]
                                                            }
                                                        }
                                                    }
                                                },
                                                {
                                                    "accountItemRenderer": {
                                                        "accountName": { "simpleText": "Real Music" },
                                                        "channelHandle": { "simpleText": "@realmusic" },
                                                        "accountByline": { "simpleText": "42 playlists" },
                                                        "isSelected": false,
                                                        "serviceEndpoint": {
                                                            "selectActiveIdentityEndpoint": {
                                                                "supportedTokens": [
                                                                    { "datasyncIdToken": { "datasyncIdToken": "109876543210987654321||111222333444" } }
                                                                ]
                                                            }
                                                        }
                                                    }
                                                }
                                            ]
                                        }
                                    }]
                                }
                            }]
                        }
                    }
                }
            }]
        });
        let profiles = parse_account_profiles(&accounts_json, "0");
        assert_eq!(profiles.len(), 3);
        assert_eq!(profiles[0].name, "Personal");
        assert_eq!(profiles[0].page_id, None);
        assert!(profiles[0].is_selected);
        assert_eq!(profiles[1].name, "Gaming Channel");
        assert_eq!(profiles[1].page_id.as_deref(), Some("101234567890123456789"));
        assert_eq!(profiles[2].name, "Real Music");
        assert_eq!(profiles[2].handle, "@realmusic");
        assert_eq!(profiles[2].page_id.as_deref(), Some("109876543210987654321"));

        let mut ctx = json!({ "client": { "clientName": "WEB_REMIX" } });
        let sel = SelectedProfile {
            page_id: profiles[2].page_id.clone(),
            authuser: "0".to_owned(),
            name: Some(profiles[2].name.clone()),
        };
        apply_profile_context(&mut ctx, &sel);
        assert_eq!(
            ctx.pointer("/user/onBehalfOfUser").and_then(Value::as_str),
            Some("109876543210987654321")
        );
    }
}
