//! Data-only, strictly validated InnerTube client profile overrides (`clients.json`).
//!
//! Security model:
//! - Contains NO URLs or executable data. Endpoints remain hardcoded HTTPS inside `innertube.rs`.
//! - Local override file (`<cache_dir>/clients.json`) is symlink-rejected and size-capped.
//! - Remote fetch hits ONLY the pinned repository `raw.githubusercontent.com` URL and ONLY when
//!   explicitly invoked via `mintube-core heal` or as a throttled last-resort when all local
//!   profiles fail. No idle/background network traffic is ever performed.

use std::fs;
#[cfg(not(target_os = "android"))]
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

use super::{cache_path, ClientProfile, CLIENTS};

#[cfg(not(target_os = "android"))]
pub const CLIENTS_JSON_URL: &str =
    "https://raw.githubusercontent.com/droopy-snoot/mintube-music/main/clients.json";
pub const MAX_CLIENTS_JSON_BYTES: usize = 16 * 1024;
pub const MAX_CLIENT_PROFILES: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicClientProfile {
    pub key: String,
    pub name: String,
    pub client_id: String,
    pub version: String,
    pub user_agent: String,
    #[serde(default)]
    pub device_make: String,
    #[serde(default)]
    pub device_model: String,
    #[serde(default)]
    pub os_name: String,
    #[serde(default)]
    pub os_version: String,
    #[serde(default)]
    pub use_ytm_host: bool,
    #[serde(default)]
    pub send_auth: bool,
    #[serde(default = "default_true")]
    pub prefer_segmented: bool,
}

fn default_true() -> bool {
    true
}

impl From<ClientProfile> for DynamicClientProfile {
    fn from(p: ClientProfile) -> Self {
        Self {
            key: p.key.to_owned(),
            name: p.name.to_owned(),
            client_id: p.client_id.to_owned(),
            version: p.version.to_owned(),
            user_agent: p.user_agent.to_owned(),
            device_make: p.device_make.to_owned(),
            device_model: p.device_model.to_owned(),
            os_name: p.os_name.to_owned(),
            os_version: p.os_version.to_owned(),
            use_ytm_host: p.use_ytm_host,
            send_auth: p.send_auth,
            prefer_segmented: true,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ClientsFile {
    schema: u32,
    profiles: Vec<DynamicClientProfile>,
}

fn is_safe_key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn is_safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn is_safe_digits(s: &str, max_len: usize) -> bool {
    !s.is_empty() && s.len() <= max_len && s.bytes().all(|b| b.is_ascii_digit())
}

pub fn is_safe_version(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && !s.starts_with('.')
        && !s.ends_with('.')
        && !s.contains("..")
}

fn is_safe_header_str(s: &str, max_len: usize) -> bool {
    s.len() <= max_len && s.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

pub fn validate_clients_json(raw: &str) -> Result<Vec<DynamicClientProfile>, String> {
    if raw.len() > MAX_CLIENTS_JSON_BYTES {
        return Err("clients.json exceeds 16 KiB limit".to_owned());
    }
    let parsed: ClientsFile =
        serde_json::from_str(raw).map_err(|e| format!("invalid clients.json: {e}"))?;
    if parsed.schema != 1 {
        return Err(format!("unsupported clients.json schema {}", parsed.schema));
    }
    if parsed.profiles.is_empty() || parsed.profiles.len() > MAX_CLIENT_PROFILES {
        return Err(format!(
            "clients.json must contain 1..={MAX_CLIENT_PROFILES} profiles"
        ));
    }
    for p in &parsed.profiles {
        if !is_safe_key(&p.key) {
            return Err(format!("invalid profile key: {}", p.key));
        }
        if !is_safe_name(&p.name) {
            return Err(format!("invalid profile name: {}", p.name));
        }
        if !is_safe_digits(&p.client_id, 6) {
            return Err(format!("invalid client_id for {}", p.key));
        }
        if !is_safe_version(&p.version) {
            return Err(format!("invalid version for {}", p.key));
        }
        if p.user_agent.is_empty() || !is_safe_header_str(&p.user_agent, 256) {
            return Err(format!("invalid user_agent for {}", p.key));
        }
        for field in [&p.device_make, &p.device_model, &p.os_name, &p.os_version] {
            if !is_safe_header_str(field, 64) {
                return Err(format!("invalid device field for {}", p.key));
            }
        }
    }
    Ok(parsed.profiles)
}

pub fn clients_override_path() -> PathBuf {
    cache_path().with_file_name("clients.json")
}

pub fn builtin_clients() -> Vec<DynamicClientProfile> {
    let mut out = vec![
        DynamicClientProfile::from(CLIENTS[0]), // visionos
        DynamicClientProfile {
            key: "ios".to_owned(),
            name: "IOS".to_owned(),
            client_id: "5".to_owned(),
            version: "20.10.4".to_owned(),
            user_agent: "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)"
                .to_owned(),
            device_make: "Apple".to_owned(),
            device_model: "iPhone16,2".to_owned(),
            os_name: "iPhone".to_owned(),
            os_version: "18.3.2.22D82".to_owned(),
            use_ytm_host: false,
            send_auth: false,
            prefer_segmented: true,
        },
        DynamicClientProfile::from(CLIENTS[2]), // android_vr
        DynamicClientProfile::from(CLIENTS[1]), // tv_embedded
        DynamicClientProfile::from(CLIENTS[3]), // web_remix
    ];
    // Preserve any future compiled-in additions.
    for p in CLIENTS {
        if !out.iter().any(|x| x.key == p.key) {
            out.push(DynamicClientProfile::from(*p));
        }
    }
    out
}

fn load_override_from_disk() -> Option<Vec<DynamicClientProfile>> {
    let path = clients_override_path();
    let is_link = fs::symlink_metadata(&path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(true);
    if is_link {
        return None;
    }
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_CLIENTS_JSON_BYTES as u64 {
        return None;
    }
    let raw = fs::read_to_string(&path).ok()?;
    validate_clients_json(&raw).ok()
}

static ACTIVE_CLIENTS: OnceLock<RwLock<Vec<DynamicClientProfile>>> = OnceLock::new();
static LIVE_WEB_REMIX_VER: OnceLock<RwLock<Option<String>>> = OnceLock::new();

pub fn set_live_web_remix_version(ver: &str) {
    if is_safe_version(ver) {
        *LIVE_WEB_REMIX_VER
            .get_or_init(|| RwLock::new(None))
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(ver.to_owned());
    }
}

pub fn live_web_remix_version() -> Option<String> {
    LIVE_WEB_REMIX_VER
        .get_or_init(|| RwLock::new(None))
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn active_slot() -> &'static RwLock<Vec<DynamicClientProfile>> {
    ACTIVE_CLIENTS.get_or_init(|| {
        RwLock::new(load_override_from_disk().unwrap_or_else(builtin_clients))
    })
}

pub fn active_clients(live_web_remix_ver: Option<&str>) -> Vec<DynamicClientProfile> {
    let mut list = active_slot()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(ver) = live_web_remix_ver.filter(|v| is_safe_version(v)) {
        for p in &mut list {
            if p.key == "web_remix" {
                p.version = ver.to_owned();
            }
        }
    }
    list
}

#[cfg(not(target_os = "android"))]
fn save_override_atomic(raw: &str) -> Result<PathBuf, String> {
    let path = clients_override_path();
    let is_link = fs::symlink_metadata(&path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if is_link {
        return Err("refusing to overwrite symlinked clients.json".to_owned());
    }
    if let Some(dir) = path.parent() {
        let dir_link = fs::symlink_metadata(dir)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if dir_link {
            return Err("refusing to write symlinked cache directory".to_owned());
        }
        fs::create_dir_all(dir).map_err(|e| format!("mkdir failed: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
    }
    let tmp = path.with_file_name(format!("clients.{}.tmp", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp)?;
        f.write_all(raw.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, &path)?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("save clients.json failed: {e}"));
    }
    Ok(path)
}

/// Fetch the pinned, data-only `clients.json` from the repository, validate it strictly,
/// save it atomically to `<cache_dir>/clients.json`, and swap it into memory immediately.
#[cfg(not(target_os = "android"))]
pub fn fetch_and_save_remote_clients(agent: &crate::http::Client) -> Result<(usize, PathBuf), String> {
    let resp = agent
        .get(CLIENTS_JSON_URL)
        .set("User-Agent", "mintube-core/self-heal")
        .call()
        .map_err(|e| format!("remote clients fetch failed: {e}"))?;
    let status = resp.status();
    if status >= 400 {
        return Err(format!("remote clients HTTP {status}"));
    }
    let mut buf = Vec::new();
    resp.into_reader()
        .take((MAX_CLIENTS_JSON_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("remote clients read failed: {e}"))?;
    if buf.len() > MAX_CLIENTS_JSON_BYTES {
        return Err("remote clients.json exceeds 16 KiB limit".to_owned());
    }
    let raw = String::from_utf8(buf).map_err(|_| "remote clients.json is not valid UTF-8".to_owned())?;
    let profiles = validate_clients_json(&raw)?;
    let count = profiles.len();
    let path = save_override_atomic(&raw)?;
    *active_slot().write().unwrap_or_else(|e| e.into_inner()) = profiles;
    Ok((count, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_repo_clients_json_is_valid() {
        let raw = include_str!("../../clients.json");
        let profiles = validate_clients_json(raw).expect("shipped clients.json must validate");
        assert!(profiles.len() >= 4);
        assert!(profiles.iter().any(|p| p.key == "visionos"));
        assert!(profiles.iter().any(|p| p.key == "ios"));
        assert!(profiles.iter().any(|p| p.key == "web_remix"));
    }

    #[test]
    fn rejects_unsafe_or_malformed_client_profiles() {
        assert!(validate_clients_json("{}").is_err());
        assert!(validate_clients_json(r#"{"schema":2,"profiles":[]}"#).is_err());
        assert!(validate_clients_json(r#"{"schema":1,"profiles":[]}"#).is_err());
        // Non-numeric client_id rejected
        let bad_id = r#"{"schema":1,"profiles":[{"key":"x","name":"X","client_id":"1a","version":"1.0","user_agent":"ua"}]}"#;
        assert!(validate_clients_json(bad_id).is_err());
        // Control char in user_agent rejected
        let bad_ua = "{\"schema\":1,\"profiles\":[{\"key\":\"x\",\"name\":\"X\",\"client_id\":\"1\",\"version\":\"1.0\",\"user_agent\":\"ua\\r\\nX-Bad: 1\"}]}";
        assert!(validate_clients_json(bad_ua).is_err());
        // Invalid version rejected
        let bad_ver = r#"{"schema":1,"profiles":[{"key":"x","name":"X","client_id":"1","version":"1.0/evil","user_agent":"ua"}]}"#;
        assert!(validate_clients_json(bad_ver).is_err());
        // Oversized payload rejected
        let huge = " ".repeat(MAX_CLIENTS_JSON_BYTES + 1);
        assert!(validate_clients_json(&huge).is_err());
    }
}
