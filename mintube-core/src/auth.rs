use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};

use serde_json::{json, Value};
use sha1::{Digest, Sha1};

use crate::innertube::{now_unix_i64, ORIGIN_YTM};

pub const MAX_COOKIE_BYTES: usize = 64 * 1024;
const ROTATE_URL: &str = "https://accounts.google.com/RotateCookies";
const ACCOUNT_MENU_URL: &str = "https://music.youtube.com/youtubei/v1/account/account_menu?prettyPrint=false";
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const ACCOUNTS_LIST_URL: &str = "https://music.youtube.com/youtubei/v1/account/accounts_list?prettyPrint=false";
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const SWITCHER_URL: &str = "https://music.youtube.com/getAccountSwitcherEndpoint";
pub const ROTATE_MIN_INTERVAL_SECS: i64 = 600; // 10 min minimum between RotateCookies calls

static LAST_ROTATE_UNIX: AtomicI64 = AtomicI64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthStatus {
    Guest,
    SignedIn {
        account_name: Option<String>,
        is_premium: bool,
    },
    Expired {
        reason: String,
    },
}

/// One identity inside a signed-in session: the personal channel, a brand channel, or another
/// Google account signed in alongside it.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    pub name: String,
    pub handle: String,
    /// Brand channel id, sent as `onBehalfOfUser`. `None` for a personal channel.
    pub page_id: Option<String>,
    /// Index of the Google account within the session (`X-Goog-AuthUser`).
    pub auth_user: u32,
}

/// Outer `None`: not read from disk yet.
static ACTIVE_PROFILE: std::sync::RwLock<Option<Option<Profile>>> = std::sync::RwLock::new(None);

fn profile_path() -> Option<PathBuf> {
    Some(config_dir()?.join("profile.json"))
}

/// Profile chosen by the user, or `None` for the session's default.
pub fn active_profile() -> Option<Profile> {
    if let Some(p) = &*ACTIVE_PROFILE.read().unwrap_or_else(|e| e.into_inner()) {
        return p.clone();
    }
    let stored = profile_path()
        .filter(|p| !is_symlink(p))
        .and_then(|p| fs::read(p).ok())
        .and_then(|raw| serde_json::from_slice(&raw).ok());
    *ACTIVE_PROFILE.write().unwrap_or_else(|e| e.into_inner()) = Some(stored.clone());
    stored
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn set_active_profile(profile: &Profile) -> Result<(), String> {
    let path = profile_path().ok_or("Could not determine the config directory.")?;
    let raw = serde_json::to_vec(profile).map_err(|e| e.to_string())?;
    write_file_atomic(&path, &raw)?;
    *ACTIVE_PROFILE.write().unwrap_or_else(|e| e.into_inner()) = Some(Some(profile.clone()));
    Ok(())
}

fn clear_active_profile() {
    if let Some(p) = profile_path() {
        let _ = fs::remove_file(p);
    }
    *ACTIVE_PROFILE.write().unwrap_or_else(|e| e.into_inner()) = Some(None);
}

/// Address a signed-in InnerTube request to the active profile.
pub fn act_as_profile(body: &mut Value) {
    if let Some(id) = active_profile().and_then(|p| p.page_id) {
        body["context"]["user"] = json!({ "onBehalfOfUser": id });
    }
}

pub fn auth_user() -> String {
    active_profile().map_or(0, |p| p.auth_user).to_string()
}

fn text_of(v: Option<&Value>) -> String {
    let Some(v) = v else { return String::new() };
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return s.trim().to_owned();
    }
    let runs = v.get("runs").and_then(Value::as_array);
    let text: String = runs.into_iter().flatten().filter_map(|r| r.get("text")?.as_str()).collect();
    text.trim().to_owned()
}

fn find_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    match v {
        Value::Object(map) => map
            .get(key)
            .and_then(Value::as_str)
            .or_else(|| map.values().find_map(|c| find_str(c, key))),
        Value::Array(arr) => arr.iter().find_map(|c| find_str(c, key)),
        _ => None,
    }
}

/// Collect every selectable identity from YouTube's account switcher response.
pub fn parse_profiles(v: &Value, out: &mut Vec<Profile>) {
    match v {
        Value::Object(map) => {
            for key in ["accountItem", "accountItemRenderer"] {
                let Some(item) = map.get(key) else { continue };
                let name = text_of(item.get("accountName"));
                // Entries without an identity endpoint are links such as "Add account".
                let Some(endpoint) = item.get("serviceEndpoint").filter(|_| !name.is_empty()) else { continue };
                let handle = match text_of(item.get("channelHandle")) {
                    h if h.is_empty() => text_of(item.get("accountByline")),
                    h => h,
                };
                let auth_user = find_str(endpoint, "signinUrl")
                    .and_then(|u| u.split("authuser").nth(1))
                    .map(|u| u.trim_start_matches("%253D").trim_start_matches("%3D").trim_start_matches('='))
                    .map(|u| u.chars().take_while(char::is_ascii_digit).collect::<String>())
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                let page_id = find_str(endpoint, "pageId")
                    .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                    .map(str::to_owned);
                if !out.iter().any(|p| p.page_id == page_id && p.auth_user == auth_user) {
                    out.push(Profile { name, handle, page_id, auth_user });
                }
            }
            map.values().for_each(|c| parse_profiles(c, out));
        }
        Value::Array(arr) => arr.iter().for_each(|c| parse_profiles(c, out)),
        _ => {}
    }
}

/// List the identities this session can switch between.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn fetch_profiles(
    agent: &crate::http::Client,
    cookie: &str,
    user_agent: &str,
    client_version: &str,
) -> Result<Vec<Profile>, String> {
    // Always asked as the default identity, so the answer does not depend on the active profile.
    let auth = build_auth_header(cookie, ORIGIN_YTM, now_unix_i64().max(0) as u64).ok_or("not signed in")?;
    let headers = [
        ("User-Agent", user_agent),
        ("Origin", ORIGIN_YTM),
        ("X-Origin", ORIGIN_YTM),
        ("Referer", "https://music.youtube.com/"),
        ("X-Goog-AuthUser", "0"),
        ("Cookie", cookie),
        ("Authorization", &auth),
    ];
    let mut out = Vec::new();
    let mut problem = String::new();
    // The switcher behind the web menu lists brand channels too; its JSON follows an
    // anti-hijacking prefix.
    match headers.iter().fold(agent.get(SWITCHER_URL), |r, (k, v)| r.set(k, v)).call() {
        Ok(r) if r.status() < 400 => {
            let raw = r.into_string()?;
            match raw.find('{').map(|i| serde_json::from_str::<Value>(&raw[i..])) {
                Some(Ok(v)) => parse_profiles(&v, &mut out),
                _ => problem = "switcher: not JSON".to_owned(),
            }
        }
        Ok(r) => problem = format!("switcher HTTP {}", r.status()),
        Err(e) => problem = format!("switcher: {e}"),
    }
    if out.is_empty() {
        let body = json!({
            "context": { "client": { "clientName": "WEB_REMIX", "clientVersion": client_version, "hl": "en", "gl": "US" } },
            "requestType": "ACCOUNTS_LIST_REQUEST_TYPE_CHANNEL_SWITCHER",
            "callCircumstance": "SWITCHING_USERS_FULL",
        });
        let list = headers.iter().fold(agent.post(ACCOUNTS_LIST_URL), |r, (k, v)| r.set(k, v));
        match list.set("Content-Type", "application/json").send_json(body) {
            Ok(r) if r.status() < 400 => match r.into_json::<Value>() {
                Ok(v) => parse_profiles(&v, &mut out),
                Err(e) => problem += &format!(" | accounts_list: {e}"),
            },
            Ok(r) => problem += &format!(" | accounts_list HTTP {}", r.status()),
            Err(e) => problem += &format!(" | accounts_list: {e}"),
        }
    }
    if out.is_empty() {
        return Err(if problem.is_empty() { "no profiles in response".to_owned() } else { problem });
    }
    Ok(out)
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
        clear_active_profile(); // It may belong to a different account.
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
    clear_active_profile();
    let existed = if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("Failed to remove cookies.txt: {e}"))?;
        true
    } else {
        false
    };
    Ok((existed, path.to_string_lossy().into_owned()))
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
    let mut client_json = json!({
        "clientName": "WEB_REMIX",
        "clientVersion": client_version,
        "hl": "en",
        "gl": "US",
    });
    if let Some(vd) = visitor_data {
        client_json["visitorData"] = json!(vd);
    }
    let mut body = json!({ "context": { "client": client_json } });
    act_as_profile(&mut body);
    let mut req = agent
        .post(ACCOUNT_MENU_URL)
        .set("User-Agent", user_agent)
        .set("X-YouTube-Client-Name", client_id)
        .set("X-YouTube-Client-Version", client_version)
        .set("Origin", ORIGIN_YTM)
        .set("X-Origin", ORIGIN_YTM)
        .set("Referer", "https://music.youtube.com/")
        .set("X-Goog-AuthUser", &auth_user())
        .set("Content-Type", "application/json")
        .set("Cookie", cookie_hdr);
    if let Some(auth) = build_auth_header(cookie_hdr, ORIGIN_YTM, now_unix_i64().max(0) as u64) {
        req = req.set("Authorization", &auth);
    }

    let resp = match req.send_json(body) {
        Ok(r) => r,
        Err(e) => {
            return (AuthStatus::Expired { reason: e }, None);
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
            AuthStatus::Expired {
                reason: format!("HTTP {status}"),
            },
            rotated,
        );
    }
    match resp.into_json::<Value>() {
        Ok(val) => (parse_account_menu_status(&val), rotated),
        Err(e) => (AuthStatus::Expired { reason: e }, rotated),
    }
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
    fn parses_personal_and_brand_profiles() {
        let item = |name: &str, url: &str, page: Value| {
            json!({ "accountItem": {
                "accountName": { "simpleText": name },
                "accountByline": { "runs": [{ "text": "@" }, { "text": name }] },
                "serviceEndpoint": { "selectActiveIdentityEndpoint": { "supportedTokens": [
                    { "accountSigninToken": { "signinUrl": url } }, page
                ] } }
            } })
        };
        let v = json!({ "contents": [
            item("Me", "https://x/signin?authuser=0&next=%2F", json!({})),
            item("Music", "https://x/signin?pageid=1&authuser=0", json!({ "pageIdToken": { "pageId": "112233" } })),
            item("Other", "https://x/signin?next=a%3Fauthuser%3D1", json!({})),
            { "accountItem": { "accountName": { "simpleText": "Add account" } } }
        ] });
        let mut out = Vec::new();
        parse_profiles(&v, &mut out);
        let got: Vec<_> = out.iter().map(|p| (p.name.as_str(), p.page_id.as_deref(), p.auth_user)).collect();
        assert_eq!(got, [("Me", None, 0), ("Music", Some("112233"), 0), ("Other", None, 1)]);
        assert_eq!(out[1].handle, "@Music");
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
}
