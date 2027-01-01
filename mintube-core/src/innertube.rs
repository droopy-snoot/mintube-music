use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub use crate::auth::load_cookie_header;

#[path = "profiles.rs"]
pub mod profiles;

pub const ORIGIN_YTM: &str = "https://music.youtube.com";
const ORIGIN_YT: &str = "https://www.youtube.com";
const PLAYER_URL_YT: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
const PLAYER_URL_YTM: &str = "https://music.youtube.com/youtubei/v1/player?prettyPrint=false";
const SEARCH_URL_YTM: &str = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
const BROWSE_URL_YTM: &str = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";
const SUGGEST_URL_YTM: &str = "https://music.youtube.com/youtubei/v1/music/get_search_suggestions?prettyPrint=false";
const LIKE_URL_YTM: &str = "https://music.youtube.com/youtubei/v1/like/like?prettyPrint=false";
const UNLIKE_URL_YTM: &str = "https://music.youtube.com/youtubei/v1/like/removelike?prettyPrint=false";
const NEXT_URL_YTM: &str = "https://music.youtube.com/youtubei/v1/next?prettyPrint=false";
const PROBE_BYTES: usize = 16 * 1024;
const URL_SAFETY_MARGIN_SECS: i64 = 300;
const COOLDOWN_SECS: i64 = 300;

#[derive(Debug, Clone, Copy)]
pub struct ClientProfile {
    pub key: &'static str,
    pub name: &'static str,
    pub client_id: &'static str,
    pub version: &'static str,
    pub user_agent: &'static str,
    pub device_make: &'static str,
    pub device_model: &'static str,
    pub os_name: &'static str,
    pub os_version: &'static str,
    pub use_ytm_host: bool,
    pub send_auth: bool,
}

// shortcut: client versions pinned here; promote to disk config if YouTube rotates them.
pub const CLIENTS: &[ClientProfile] = &[
    ClientProfile {
        key: "visionos",
        name: "VISIONOS",
        client_id: "101",
        version: "1.02",
        user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
        device_make: "Apple",
        device_model: "RealityDevice17,1",
        os_name: "visionOS",
        os_version: "26.5.23O471",
        use_ytm_host: false,
        send_auth: false,
    },
    ClientProfile {
        key: "tv_embedded",
        name: "TVHTML5_SIMPLY_EMBEDDED_PLAYER",
        client_id: "85",
        version: "2.0",
        user_agent: "Mozilla/5.0 (SMART-TV; Linux; Tizen 5.0) AppleWebKit/538.1 (KHTML, like Gecko) Version/5.0 NativeTV Check",
        device_make: "",
        device_model: "",
        os_name: "",
        os_version: "",
        use_ytm_host: false,
        send_auth: false,
    },
    ClientProfile {
        key: "android_vr",
        name: "ANDROID_VR",
        client_id: "28",
        version: "1.60.19",
        user_agent: "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
        device_make: "Oculus",
        device_model: "Quest 3",
        os_name: "Android",
        os_version: "12L",
        use_ytm_host: false,
        send_auth: false,
    },
    ClientProfile {
        key: "web_remix",
        name: "WEB_REMIX",
        client_id: "67",
        version: "1.20261213.16.00",
        user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/149.0.0.0 Safari/537.36",
        device_make: "",
        device_model: "",
        os_name: "",
        os_version: "",
        use_ytm_host: true,
        send_auth: true,
    },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration: String,
    pub thumb_url: Option<String>,
    pub local_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Collection {
    pub browse_id: String,
    pub title: String,
    pub subtitle: String,
    pub thumb_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ListRow {
    Track(Track),
    Collection(Collection),
}

impl ListRow {
    pub fn title(&self) -> &str {
        match self {
            Self::Track(t) => &t.title,
            Self::Collection(c) => &c.title,
        }
    }
    pub fn subtitle(&self) -> &str {
        match self {
            Self::Track(t) => &t.artist,
            Self::Collection(c) => &c.subtitle,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedUrl {
    pub url: String,
    pub user_agent: String,
    pub client: String,
    pub itag: i64,
    pub mime: String,
    pub content_length: Option<u64>,
    pub expire_unix: i64,
    #[serde(default)]
    pub hls_url: Option<String>,
    #[serde(default)]
    pub duration_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HlsSegment {
    pub url: String,
    pub duration_secs: f64,
}

pub fn strip_id3v2(data: &[u8]) -> &[u8] {
    if data.len() >= 10 && &data[..3] == b"ID3" {
        let size = ((data[6] as usize & 0x7f) << 21)
            | ((data[7] as usize & 0x7f) << 14)
            | ((data[8] as usize & 0x7f) << 7)
            | (data[9] as usize & 0x7f);
        let total = 10 + size;
        if total < data.len() {
            return &data[total..];
        }
    }
    data
}

fn extract_m3u8_attr<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let start = line.find(&needle)? + needle.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

/// Pick the highest-quality audio-only HLS sub-playlist from a master m3u8 manifest.
/// Prefers itag 234 (128 kbps AAC-LC) over 233 (48 kbps HE-AAC).
pub fn pick_best_hls_audio_playlist(master_m3u8: &str) -> Option<(i64, String)> {
    let mut best: Option<(i32, i64, String)> = None;
    for line in master_m3u8.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("#EXT-X-MEDIA:") || !trimmed.contains("TYPE=AUDIO") {
            continue;
        }
        let Some(uri) = extract_m3u8_attr(trimmed, "URI") else {
            continue;
        };
        if !uri.starts_with("https://") {
            continue;
        }
        let group = extract_m3u8_attr(trimmed, "GROUP-ID").unwrap_or("");
        let itag = group.parse::<i64>().unwrap_or(0);
        let is_default = trimmed.contains("DEFAULT=YES");
        let score = match itag {
            234 => 1000,
            233 => 500,
            n if n > 0 => 600 + (n as i32).min(300),
            _ => 400,
        } + if is_default { 10 } else { 0 };
        if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
            best = Some((score, if itag > 0 { itag } else { 234 }, uri.to_owned()));
        }
    }
    best.map(|(_, itag, uri)| (itag, uri))
}

/// Parse `#EXTINF` durations and HTTPS segment URLs from an HLS media playlist.
pub fn parse_hls_segments(playlist_m3u8: &str) -> Vec<HlsSegment> {
    let mut out = Vec::new();
    let mut pending_dur = 7.0_f64;
    for raw in playlist_m3u8.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let num = rest.split(',').next().unwrap_or("").trim();
            if let Ok(d) = num.parse::<f64>() {
                if d.is_finite() && d > 0.0 {
                    pending_dur = d;
                }
            }
        } else if !line.starts_with('#') && line.starts_with("https://") {
            out.push(HlsSegment {
                url: line.to_owned(),
                duration_secs: pending_dur,
            });
            pending_dur = 7.0;
        }
    }
    out
}

pub fn fetch_hls_segments(
    agent: &crate::http::Client,
    playlist_url: &str,
    user_agent: &str,
) -> Result<Vec<HlsSegment>, String> {
    let resp = agent
        .get(playlist_url)
        .set("User-Agent", user_agent)
        .call()
        .map_err(|e| format!("HLS playlist failed: {e}"))?;
    let status = resp.status();
    if status >= 400 {
        return Err(format!("HLS playlist HTTP {status}"));
    }
    let text = resp.into_string()?;
    let segs = parse_hls_segments(&text);
    if segs.is_empty() {
        return Err("HLS playlist had no segments".to_owned());
    }
    Ok(segs)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ClientHealth {
    ok: u32,
    fail: u32,
    #[serde(default)]
    consec_fail: u32,
    #[serde(default)]
    last_ok_unix: i64,
    cooldown_until: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ResolverCache {
    pub visitor_data: Option<String>,
    #[serde(default)]
    pub web_remix_version: Option<String>,
    #[serde(default)]
    last_meta_refresh_unix: i64,
    #[serde(default)]
    last_remote_heal_unix: i64,
    pub urls: HashMap<String, CachedUrl>,
    #[serde(default)]
    health: HashMap<String, ClientHealth>,
}

pub fn make_agent() -> crate::http::Client {
    crate::http::Client::new()
}

pub fn cache_path() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("mintube-core").join("cache.json")
}

pub fn download_dir() -> PathBuf {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.unwrap_or_else(std::env::temp_dir)
        .join("Music")
        .join("mintube")
}

pub fn load_volume_pct() -> u32 {
    let p = cache_path().with_file_name("volume");
    fs::read_to_string(p)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .map(|v| v.min(100))
        .unwrap_or(75)
}

pub fn save_volume_pct(pct: u32) {
    let p = cache_path().with_file_name("volume");
    if let Some(dir) = p.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(p, pct.min(100).to_string());
}

pub fn load_cache() -> ResolverCache {
    let cache: ResolverCache = fs::read_to_string(cache_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if let Some(ref ver) = cache.web_remix_version {
        profiles::set_live_web_remix_version(ver);
    }
    cache
}

pub fn save_cache(cache: &ResolverCache) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let p = cache_path();
    let is_link = fs::symlink_metadata(&p)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if is_link {
        return;
    }
    if let Some(dir) = p.parent() {
        let dir_link = fs::symlink_metadata(dir)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if dir_link {
            return;
        }
        let _ = fs::create_dir_all(dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
    }

    // Prune expired signed URLs and cap size so startup parsing stays fast.
    let now = now_unix_i64();
    let mut pruned = ResolverCache {
        visitor_data: cache.visitor_data.clone(),
        web_remix_version: cache.web_remix_version.clone(),
        last_meta_refresh_unix: cache.last_meta_refresh_unix,
        last_remote_heal_unix: cache.last_remote_heal_unix,
        urls: cache
            .urls
            .iter()
            .filter(|(_, v)| v.expire_unix - URL_SAFETY_MARGIN_SECS > now)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        health: cache.health.clone(),
    };
    const MAX_CACHED_URLS: usize = 200;
    if pruned.urls.len() > MAX_CACHED_URLS {
        let mut by_exp: Vec<(String, i64)> = pruned
            .urls
            .iter()
            .map(|(k, v)| (k.clone(), v.expire_unix))
            .collect();
        by_exp.sort_by_key(|(_, exp)| *exp);
        let drop_n = by_exp.len() - MAX_CACHED_URLS;
        for (k, _) in by_exp.into_iter().take(drop_n) {
            pruned.urls.remove(&k);
        }
    }

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = p.with_file_name(format!("cache.{}.{seq}.tmp", std::process::id()));
    let Ok(json) = serde_json::to_string(&pruned) else {
        return;
    };
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_ok = opts.open(&tmp).and_then(|mut f| f.write_all(json.as_bytes())).is_ok();
    if write_ok {
        if fs::rename(&tmp, &p).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

#[cfg(test)]
pub fn extract_sapisid(cookie_header: &str) -> Option<&str> {
    crate::auth::get_cookie_value(cookie_header, "SAPISID")
}

#[cfg(test)]
pub fn make_sapisidhash(sapisid: &str, origin: &str, now_secs: u64) -> String {
    crate::auth::make_sapisidhash(sapisid, origin, now_secs)
}

pub fn now_unix_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn parse_expire_param(url: &str) -> Option<i64> {
    if let Some((_, q)) = url.split_once('?') {
        if let Some(exp) = q
            .split('&')
            .find_map(|pair| pair.strip_prefix("expire=")?.parse::<i64>().ok())
        {
            return Some(exp);
        }
    }
    if let Some((_, rest)) = url.split_once("/expire/") {
        if let Some(exp) = rest.split('/').next().and_then(|s| s.parse::<i64>().ok()) {
            return Some(exp);
        }
    }
    None
}

pub fn extract_visitor_data_from_html(html: &str) -> Option<String> {
    let marker = "\"VISITOR_DATA\":\"";
    let start = html.find(marker)? + marker.len();
    let end = html[start..].find('"')?;
    let val = &html[start..start + end];
    (!val.is_empty()).then(|| val.to_owned())
}

pub fn extract_client_version_from_html(html: &str) -> Option<String> {
    for marker in [
        "\"INNERTUBE_CLIENT_VERSION\":\"",
        "\"INNERTUBE_CONTEXT_CLIENT_VERSION\":\"",
    ] {
        if let Some(idx) = html.find(marker) {
            let start = idx + marker.len();
            if let Some(end) = html[start..].find('"') {
                let val = &html[start..start + end];
                if profiles::is_safe_version(val) {
                    return Some(val.to_owned());
                }
            }
        }
    }
    None
}

const META_REFRESH_MIN_INTERVAL_SECS: i64 = 120;
const REMOTE_HEAL_MIN_INTERVAL_SECS: i64 = 6 * 3600;

/// Refresh `visitorData` and live `WEB_REMIX` `clientVersion` directly from `music.youtube.com`
/// HTML (zero extra requests when called during initial visitor discovery).
pub fn refresh_session_metadata(
    agent: &crate::http::Client,
    cache: &mut ResolverCache,
    cookie: Option<&str>,
    force: bool,
) -> bool {
    let now = now_unix_i64();
    if force
        && cache.last_meta_refresh_unix > 0
        && now - cache.last_meta_refresh_unix < META_REFRESH_MIN_INTERVAL_SECS
    {
        return false;
    }
    let mut req = agent
        .get(ORIGIN_YTM)
        .set("User-Agent", CLIENTS[3].user_agent)
        .set("Accept-Language", "en-US,en;q=0.9");
    if let Some(c) = cookie {
        req = req.set("Cookie", c);
    }
    let mut updated = false;
    if let Ok(resp) = req.call() {
        if let Some(c) = cookie {
            let _ = crate::auth::persist_set_cookies(c, &resp.set_cookies());
        }
        if let Ok(body) = resp.into_string() {
            if let Some(vd) = extract_visitor_data_from_html(&body) {
                cache.visitor_data = Some(vd);
                updated = true;
            }
            if let Some(ver) = extract_client_version_from_html(&body) {
                profiles::set_live_web_remix_version(&ver);
                cache.web_remix_version = Some(ver);
                updated = true;
            }
            cache.last_meta_refresh_unix = now;
            if updated {
                save_cache(cache);
            }
        }
    }
    updated
}

pub fn ensure_visitor_data(
    agent: &crate::http::Client,
    cache: &mut ResolverCache,
    cookie: Option<&str>,
) -> bool {
    if cache.visitor_data.is_some() && cache.web_remix_version.is_some() {
        return true;
    }
    if cache.visitor_data.is_some() {
        return true;
    }
    refresh_session_metadata(agent, cache, cookie, false)
}

fn build_client_json_dyn(profile: &profiles::DynamicClientProfile, visitor_data: Option<&str>) -> Value {
    let mut client = json!({
        "clientName": profile.name,
        "clientVersion": profile.version,
        "hl": "en",
        "gl": "US",
    });
    if !profile.device_make.is_empty() {
        client["deviceMake"] = json!(profile.device_make);
        client["deviceModel"] = json!(profile.device_model);
        client["osName"] = json!(profile.os_name);
        client["osVersion"] = json!(profile.os_version);
    }
    if let Some(vd) = visitor_data {
        client["visitorData"] = json!(vd);
    }
    json!({ "client": client })
}

fn build_client_json(profile: ClientProfile, visitor_data: Option<&str>) -> Value {
    build_client_json_dyn(&profiles::DynamicClientProfile::from(profile), visitor_data)
}

fn pick_best_pure_rust_audio(resp: &Value) -> Option<(i64, String, Option<u64>, Option<String>)> {
    let formats = resp.get("streamingData")?.get("adaptiveFormats")?.as_array()?;
    let mut best: Option<(i32, i64, String, Option<u64>, Option<String>)> = None;
    for f in formats {
        let mime = f.get("mimeType").and_then(Value::as_str).unwrap_or("");
        if !mime.starts_with("audio/") {
            continue;
        }
        let itag = f.get("itag").and_then(Value::as_i64).unwrap_or(0);
        let url = f.get("url").and_then(Value::as_str).map(str::to_owned);
        let bitrate = f.get("bitrate").and_then(Value::as_i64).unwrap_or(0) as i32;
        let content_len = f
            .get("contentLength")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u64>().ok());
        // Prefer m4a/AAC (itag 140/139) so symphonia decodes in 100% pure Rust without libopus.
        let is_aac = mime.contains("audio/mp4");
        let rank = match (url.is_some(), is_aac, itag) {
            (true, true, 140) => 2_000_000 + bitrate,
            (true, true, _) => 1_500_000 + bitrate,
            (true, false, 251) => 1_000_000 + bitrate,
            (true, false, _) => 500_000 + bitrate,
            (false, _, _) => bitrate,
        };
        if best.as_ref().map(|b| rank > b.0).unwrap_or(true) {
            best = Some((rank, itag, mime.to_owned(), content_len, url));
        }
    }
    best.map(|(_, itag, mime, len, url)| (itag, mime, len, url))
}

pub struct ResolveResult {
    pub entry: CachedUrl,
    pub api_ms: u128,
    pub from_cache: bool,
}

pub struct ProbeOutcome {
    pub client: &'static str,
    pub status: String,
    pub api_ms: u128,
    pub itag: i64,
    pub has_url: bool,
    pub http_code: u16,
    pub probe_bytes: usize,
    pub range_ms: u128,
    pub cached: Option<CachedUrl>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProbeOutcomeDyn {
    pub client: String,
    pub status: String,
    pub api_ms: u128,
    pub itag: i64,
    pub has_url: bool,
    pub http_code: u16,
    pub probe_bytes: usize,
    pub range_ms: u128,
    #[serde(skip_serializing)]
    pub cached: Option<CachedUrl>,
}

pub fn probe_client(
    agent: &crate::http::Client,
    profile: ClientProfile,
    video_id: &str,
    visitor_data: Option<&str>,
    cookie: Option<&str>,
    verify_range: bool,
    segmented: bool,
) -> ProbeOutcome {
    let dyn_p = profiles::DynamicClientProfile::from(profile);
    let out = probe_client_dyn(agent, &dyn_p, video_id, visitor_data, cookie, verify_range, segmented);
    ProbeOutcome {
        client: profile.key,
        status: out.status,
        api_ms: out.api_ms,
        itag: out.itag,
        has_url: out.has_url,
        http_code: out.http_code,
        probe_bytes: out.probe_bytes,
        range_ms: out.range_ms,
        cached: out.cached,
    }
}

pub fn probe_client_dyn(
    agent: &crate::http::Client,
    profile: &profiles::DynamicClientProfile,
    video_id: &str,
    visitor_data: Option<&str>,
    cookie: Option<&str>,
    verify_range: bool,
    segmented: bool,
) -> ProbeOutcomeDyn {
    let endpoint = if profile.use_ytm_host { PLAYER_URL_YTM } else { PLAYER_URL_YT };
    let origin = if profile.use_ytm_host { ORIGIN_YTM } else { ORIGIN_YT };
    let mut context = build_client_json_dyn(profile, visitor_data);
    let selected_profile = (profile.send_auth && cookie.is_some()).then(crate::auth::load_selected_profile);
    if let Some(ref sp) = selected_profile {
        crate::auth::apply_profile_context(&mut context, sp);
    }
    let payload = json!({
        "videoId": video_id,
        "context": context,
        "contentCheckOk": true,
        "racyCheckOk": true,
    });
    let mut req = agent
        .post(endpoint)
        .set("User-Agent", &profile.user_agent)
        .set("X-YouTube-Client-Name", &profile.client_id)
        .set("X-YouTube-Client-Version", &profile.version)
        .set("Origin", origin)
        .set("Content-Type", "application/json");
    if let Some(vd) = visitor_data {
        req = req.set("X-Goog-Visitor-Id", vd);
    }
    if profile.send_auth {
        if let Some(c) = cookie {
            req = req
                .set("Cookie", c)
                .set("X-Origin", origin)
                .set("Referer", &format!("{origin}/"));
            if let Some(ref sp) = selected_profile {
                let (au, pid) = crate::auth::profile_headers(sp);
                req = req.set("X-Goog-AuthUser", &au);
                if let Some(ref p) = pid {
                    req = req.set("X-Goog-PageId", p);
                }
            } else {
                req = req.set("X-Goog-AuthUser", "0");
            }
            if let Some(auth) = crate::auth::build_auth_header(c, origin, now_unix_i64().max(0) as u64) {
                req = req.set("Authorization", &auth);
            }
        }
    }

    let t0 = Instant::now();
    let resp_json: Value = match req.send_json(payload) {
        Ok(r) => {
            if profile.send_auth {
                if let Some(c) = cookie {
                    let _ = crate::auth::persist_set_cookies(c, &r.set_cookies());
                }
            }
            match r.into_json() {
            Ok(v) => v,
            Err(e) => {
                return ProbeOutcomeDyn {
                    client: profile.key.clone(),
                    status: format!("JSON_ERR:{e}"),
                    api_ms: t0.elapsed().as_millis(),
                    itag: 0,
                    has_url: false,
                    http_code: 0,
                    probe_bytes: 0,
                    range_ms: 0,
                    cached: None,
                };
            }
        }
        },
        Err(e) => {
            return ProbeOutcomeDyn {
                client: profile.key.clone(),
                status: format!("HTTP_ERR:{e}"),
                api_ms: t0.elapsed().as_millis(),
                itag: 0,
                has_url: false,
                http_code: 0,
                probe_bytes: 0,
                range_ms: 0,
                cached: None,
            };
        }
    };
    let api_ms = t0.elapsed().as_millis();
    let status = resp_json
        .get("playabilityStatus")
        .and_then(|p| p.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("UNKNOWN")
        .to_owned();

    let duration_secs = resp_json
        .pointer("/videoDetails/lengthSeconds")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<u64>().ok());

    // Resolve HLS audio-only playlist when available (bypasses YouTube's ~1 MiB 403 wall on
    // adaptiveFormats direct URLs while delivering 128 kbps ADTS AAC across the full track).
    // Android starts with the direct file and skips this extra request until it is refused.
    let hls_audio: Option<(i64, String)> = resp_json
        .pointer("/streamingData/hlsManifestUrl")
        .and_then(Value::as_str)
        .filter(|u| segmented && profile.prefer_segmented && u.starts_with("https://"))
        .and_then(|master_url| {
            let r = agent
                .get(master_url)
                .set("User-Agent", &profile.user_agent)
                .call()
                .ok()?;
            if r.status() >= 400 {
                return None;
            }
            let text = r.into_string().ok()?;
            pick_best_hls_audio_playlist(&text)
        });

    let adaptive = pick_best_pure_rust_audio(&resp_json);
    if hls_audio.is_none() && adaptive.is_none() {
        return ProbeOutcomeDyn {
            client: profile.key.clone(),
            status,
            api_ms,
            itag: 0,
            has_url: false,
            http_code: 0,
            probe_bytes: 0,
            range_ms: 0,
            cached: None,
        };
    }

    let (adaptive_itag, adaptive_mime, content_len, adaptive_url) = adaptive.unwrap_or((0, String::new(), None, None));
    let (itag, mime, hls_url, url) = if let Some((h_itag, h_uri)) = hls_audio {
        let fallback_url = adaptive_url.unwrap_or_else(|| h_uri.clone());
        (h_itag, "audio/aac".to_owned(), Some(h_uri), fallback_url)
    } else if let Some(u) = adaptive_url {
        (adaptive_itag, adaptive_mime, None, u)
    } else {
        return ProbeOutcomeDyn {
            client: profile.key.clone(),
            status,
            api_ms,
            itag: adaptive_itag,
            has_url: false,
            http_code: 0,
            probe_bytes: 0,
            range_ms: 0,
            cached: None,
        };
    };

    let (http_code, probe_bytes, range_ms) = if verify_range {
        let t1 = Instant::now();
        let (code, got) = if let Some(ref h_uri) = hls_url {
            match fetch_hls_segments(agent, h_uri, &profile.user_agent)
                .ok()
                .and_then(|segs| segs.into_iter().next())
            {
                Some(seg0) => match agent
                    .get(&seg0.url)
                    .set("User-Agent", &profile.user_agent)
                    .call()
                {
                    Ok(r) => {
                        let code = r.status();
                        let mut buf = Vec::new();
                        let _ = r.into_reader().take(64 * 1024).read_to_end(&mut buf);
                        (code, buf.len())
                    }
                    Err(_) => (0, 0),
                },
                None => (0, 0),
            }
        } else {
            match agent
                .get(&url)
                .set("User-Agent", &profile.user_agent)
                .set("Range", &format!("bytes=0-{}", PROBE_BYTES - 1))
                .call()
            {
                Ok(r) => {
                    let code = r.status();
                    let mut buf = vec![0u8; PROBE_BYTES];
                    let mut total = 0usize;
                    let mut reader = r.into_reader();
                    while total < PROBE_BYTES {
                        match reader.read(&mut buf[total..]) {
                            Ok(0) => break,
                            Ok(n) => total += n,
                            Err(_) => break,
                        }
                    }
                    (code, total)
                }
                Err(_) => (0, 0),
            }
        };
        (code, got, t1.elapsed().as_millis())
    } else {
        (206, 0, 0)
    };

    let expire_unix = hls_url
        .as_deref()
        .and_then(parse_expire_param)
        .or_else(|| parse_expire_param(&url))
        .unwrap_or_else(|| now_unix_i64() + 3600);
    let cached = (http_code == 200 || http_code == 206).then(move || CachedUrl {
        expire_unix,
        url,
        user_agent: profile.user_agent.clone(),
        client: profile.key.clone(),
        itag,
        mime,
        content_length: content_len,
        hls_url,
        duration_secs,
    });
    ProbeOutcomeDyn {
        client: profile.key.clone(),
        status,
        api_ms,
        itag,
        has_url: true,
        http_code,
        probe_bytes,
        range_ms,
        cached,
    }
}

/// Rank client profiles dynamically: healthy (most recent success) -> untried -> degraded ->
/// cooled-down. Cooled-down profiles stay last so `resolve_track` never deadlocks if all clients
/// tripped a transient error.
fn rank_clients(
    profiles: Vec<profiles::DynamicClientProfile>,
    health: &HashMap<String, ClientHealth>,
    now: i64,
) -> Vec<(profiles::DynamicClientProfile, bool)> {
    let mut ranked: Vec<(u8, std::cmp::Reverse<i64>, usize, profiles::DynamicClientProfile, bool)> = profiles
        .into_iter()
        .enumerate()
        .map(|(orig_idx, p)| {
            let h = health.get(&p.key);
            let on_cd = h.is_some_and(|x| x.cooldown_until > now);
            let (tier, last_ok) = match h {
                _ if on_cd => (3u8, h.map_or(0, |x| x.last_ok_unix)),
                Some(x) if x.consec_fail == 0 && x.ok > 0 => (0, x.last_ok_unix),
                Some(x) if x.consec_fail > 0 => (2, x.last_ok_unix),
                _ => (1, 0),
            };
            (tier, std::cmp::Reverse(last_ok), orig_idx, p, on_cd)
        })
        .collect();
    ranked.sort_by_key(|(tier, rev_ok, idx, _, _)| (*tier, *rev_ok, *idx));
    ranked.into_iter().map(|(_, _, _, p, cd)| (p, cd)).collect()
}

/// Evict a poisoned cached stream URL (e.g., revoked HTTP 403 before `expire_unix`) and penalize
/// the client that produced it so the next resolve automatically picks a healthy client.
pub fn invalidate_cached_url(cache: &mut ResolverCache, video_id: &str, failed_client: Option<&str>) {
    cache.urls.remove(video_id);
    if let Some(client) = failed_client {
        let now = now_unix_i64();
        let h = cache.health.entry(client.to_owned()).or_default();
        h.fail = h.fail.saturating_add(1);
        h.consec_fail = h.consec_fail.saturating_add(1);
        if h.consec_fail >= 2 {
            h.cooldown_until = now + COOLDOWN_SECS;
        }
    }
    save_cache(cache);
}

fn try_clients_pass(
    agent: &crate::http::Client,
    cache: &mut ResolverCache,
    video_id: &str,
    cookie: Option<&str>,
    exclude_client: Option<&str>,
    include_cooled_down: bool,
    segmented: bool,
    now: i64,
    last_status: &mut String,
) -> Option<ResolveResult> {
    let profiles = profiles::active_clients(cache.web_remix_version.as_deref());
    let ordered = rank_clients(profiles, &cache.health, now);
    for (profile, on_cooldown) in ordered {
        if on_cooldown && !include_cooled_down {
            continue;
        }
        if exclude_client.is_some_and(|ex| ex == profile.key) {
            continue;
        }
        let res = probe_client_dyn(
            agent,
            &profile,
            video_id,
            cache.visitor_data.as_deref(),
            cookie,
            false,
            segmented,
        );
        let h = cache.health.entry(profile.key.clone()).or_default();
        if let Some(entry) = res.cached {
            h.ok = h.ok.saturating_add(1);
            h.consec_fail = 0;
            h.last_ok_unix = now;
            h.cooldown_until = 0;
            cache.urls.insert(video_id.to_owned(), entry.clone());
            save_cache(cache);
            return Some(ResolveResult {
                entry,
                api_ms: res.api_ms,
                from_cache: false,
            });
        }
        // Being offline says nothing about the client; only count answers YouTube actually gave.
        if !res.status.starts_with("HTTP_ERR") {
            h.fail = h.fail.saturating_add(1);
            h.consec_fail = h.consec_fail.saturating_add(1);
            if h.consec_fail >= 2 {
                h.cooldown_until = now + COOLDOWN_SECS;
            }
        }
        *last_status = format!("{}:{}", profile.key, res.status);
    }
    None
}

pub fn resolve_track(
    agent: &crate::http::Client,
    cache: &mut ResolverCache,
    video_id: &str,
    cookie: Option<&str>,
) -> Result<ResolveResult, String> {
    resolve_track_excluding(agent, cache, video_id, cookie, None)
}

pub fn resolve_track_excluding(
    agent: &crate::http::Client,
    cache: &mut ResolverCache,
    video_id: &str,
    cookie: Option<&str>,
    exclude_client: Option<&str>,
) -> Result<ResolveResult, String> {
    let now = now_unix_i64();
    if exclude_client.is_none() {
        if let Some(entry) = cache.urls.get(video_id) {
            let stale_non_hls_visionos =
                !cfg!(target_os = "android") && entry.client == "visionos" && entry.hls_url.is_none();
            if !stale_non_hls_visionos && entry.expire_unix - URL_SAFETY_MARGIN_SECS > now {
                return Ok(ResolveResult {
                    entry: entry.clone(),
                    api_ms: 0,
                    from_cache: true,
                });
            }
        }
    }
    ensure_visitor_data(agent, cache, cookie);

    let segmented = !cfg!(target_os = "android");
    let mut last_status = String::new();

    // Pass 1: healthy / untried / degraded clients (best-first by recent success).
    if let Some(res) = try_clients_pass(
        agent, cache, video_id, cookie, exclude_client, false, segmented, now, &mut last_status,
    ) {
        return Ok(res);
    }

    // Pass 2: deadlock escape — if all clients were cooled down or excluded, retry all anyway.
    if let Some(res) = try_clients_pass(
        agent, cache, video_id, cookie, None, true, segmented, now, &mut last_status,
    ) {
        return Ok(res);
    }

    // Self-heal escalation #1: refresh stale visitorData + live WEB_REMIX clientVersion and retry.
    if refresh_session_metadata(agent, cache, cookie, true) {
        if let Some(res) = try_clients_pass(
            agent, cache, video_id, cookie, None, true, segmented, now, &mut last_status,
        ) {
            return Ok(res);
        }
    }

    // Self-heal escalation #2 (desktop last-resort, max once / 6h): fetch pinned data-only
    // clients.json from GitHub and retry immediately without needing a binary rebuild.
    #[cfg(not(target_os = "android"))]
    if now - cache.last_remote_heal_unix >= REMOTE_HEAL_MIN_INTERVAL_SECS {
        cache.last_remote_heal_unix = now;
        save_cache(cache);
        if profiles::fetch_and_save_remote_clients(agent).is_ok() {
            if let Some(res) = try_clients_pass(
                agent, cache, video_id, cookie, None, true, segmented, now, &mut last_status,
            ) {
                return Ok(res);
            }
        }
    }

    Err(format!("No direct stream ({last_status})"))
}

/// Segmented (HLS) stream of a track, for when the direct file is refused partway.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn resolve_segmented(
    agent: &crate::http::Client,
    visitor_data: Option<&str>,
    video_id: &str,
    cookie: Option<&str>,
) -> Result<CachedUrl, String> {
    profiles::active_clients(None)
        .iter()
        .filter_map(|p| probe_client_dyn(agent, p, video_id, visitor_data, cookie, false, true).cached)
        .find(|entry| entry.hls_url.is_some())
        .ok_or_else(|| "No segmented stream".to_owned())
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorClientRow {
    pub key: String,
    pub version: String,
    pub status: String,
    pub api_ms: u128,
    pub itag: i64,
    pub hls_available: bool,
    pub hls_last_seg_http: u16,
    pub direct_over_1_5mb_http: u16,
    pub playable_full: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub track_id: String,
    pub live_visitor_data: bool,
    pub pinned_web_remix_version: String,
    pub live_web_remix_version: Option<String>,
    pub version_drifted: bool,
    pub search_ok: bool,
    pub suggestions_ok: bool,
    pub radio_ok: bool,
    pub clients: Vec<DoctorClientRow>,
    pub healthy: bool,
}

/// End-to-end health diagnostic for local debugging and the scheduled GitHub canary workflow.
/// Tests live metadata discovery, search, suggestions, radio, every active client profile, and
/// reads past 1.5 MiB / the final HLS segment to detect YouTube's throttle walls early.
#[cfg(not(target_os = "android"))]
pub fn run_doctor(
    agent: &crate::http::Client,
    cookie: Option<&str>,
    track_id: &str,
) -> DoctorReport {
    let mut cache = load_cache();
    let _ = refresh_session_metadata(agent, &mut cache, cookie, false);
    let vd = cache.visitor_data.clone();
    let live_ver = cache.web_remix_version.clone();
    let pinned_ver = CLIENTS[3].version.to_owned();
    let version_drifted = live_ver.as_deref().is_some_and(|v| v != pinned_ver);

    let search_ok = search_songs(agent, "daft punk", vd.as_deref(), cookie, 5)
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let suggestions_ok = search_suggestions(agent, "daft", vd.as_deref(), cookie)
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let radio_ok = fetch_radio(agent, track_id, vd.as_deref(), cookie)
        .map(|v| !v.is_empty())
        .unwrap_or(false);

    let profiles = profiles::active_clients(live_ver.as_deref());
    let mut clients = Vec::with_capacity(profiles.len());
    for p in profiles {
        let out = probe_client_dyn(agent, &p, track_id, vd.as_deref(), cookie, true, true);
        let mut hls_last_seg_http = 0u16;
        let mut direct_over_1_5mb_http = 0u16;
        let mut hls_available = false;

        if let Some(entry) = out.cached {
            if let Some(ref hls_url) = entry.hls_url {
                hls_available = true;
                if let Ok(segs) = fetch_hls_segments(agent, hls_url, &entry.user_agent) {
                    if let Some(last) = segs.last() {
                        if let Ok(r) = agent
                            .get(&last.url)
                            .set("User-Agent", &entry.user_agent)
                            .call()
                        {
                            hls_last_seg_http = r.status();
                        }
                    }
                }
            }
            if entry.hls_url.is_none() || entry.url != entry.hls_url.clone().unwrap_or_default() {
                if let Ok(r) = agent
                    .get(&entry.url)
                    .set("User-Agent", &entry.user_agent)
                    .set("Range", "bytes=1572864-1589247")
                    .call()
                {
                    direct_over_1_5mb_http = r.status();
                }
            }
        }
        let playable_full =
            (hls_last_seg_http == 200) || matches!(direct_over_1_5mb_http, 200 | 206);
        clients.push(DoctorClientRow {
            key: p.key,
            version: p.version,
            status: out.status,
            api_ms: out.api_ms,
            itag: out.itag,
            hls_available,
            hls_last_seg_http,
            direct_over_1_5mb_http,
            playable_full,
        });
    }

    let any_playable = clients.iter().any(|c| c.playable_full);
    let healthy = any_playable && search_ok;
    DoctorReport {
        track_id: track_id.to_owned(),
        live_visitor_data: vd.is_some(),
        pinned_web_remix_version: pinned_ver,
        live_web_remix_version: live_ver,
        version_drifted,
        search_ok,
        suggestions_ok,
        radio_ok,
        clients,
        healthy,
    }
}

fn is_safe_track_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn download_track(track: &Track, cookie: Option<&str>) -> Result<PathBuf, String> {
    if !is_safe_track_id(&track.id) {
        return Err("invalid track id".to_owned());
    }
    let agent = make_agent();
    let mut cache = load_cache();
    let res = resolve_track(&agent, &mut cache, &track.id, cookie)?;
    let dir = download_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir failed: {e}"))?;
    let safe_title: String = track
        .title
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .take(64)
        .collect();
    let ext = if res.entry.hls_url.is_some() {
        "aac"
    } else if res.entry.mime.contains("mp4") {
        "m4a"
    } else {
        "webm"
    };
    let dst = dir.join(format!("{} [{}].{ext}", safe_title.trim(), track.id));
    let tmp = dst.with_extension(format!("{ext}.part"));
    let mut file = fs::File::create(&tmp).map_err(|e| format!("create failed: {e}"))?;

    let dl_res: Result<(), String> = if let Some(ref hls_url) = res.entry.hls_url {
        (|| {
            let segs = fetch_hls_segments(&agent, hls_url, &res.entry.user_agent)?;
            for seg in segs {
                let resp = agent
                    .get(&seg.url)
                    .set("User-Agent", &res.entry.user_agent)
                    .call()
                    .map_err(|e| format!("download failed: {e}"))?;
                let status = resp.status();
                if status >= 400 {
                    return Err(format!("download failed: HTTP {status}"));
                }
                let mut seg_bytes = Vec::new();
                resp.into_reader()
                    .read_to_end(&mut seg_bytes)
                    .map_err(|e| format!("read failed: {e}"))?;
                let adts = strip_id3v2(&seg_bytes);
                file.write_all(adts).map_err(|e| format!("write failed: {e}"))?;
            }
            Ok(())
        })()
    } else {
        (|| {
        let mut offset: u64 = 0;
        let mut total = res.entry.content_length;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            if let Some(t) = total {
                if offset >= t {
                    break;
                }
            }
            let end = match total {
                Some(t) => (offset + 512 * 1024 - 1).min(t - 1),
                None => offset + 512 * 1024 - 1,
            };
            let resp = agent
                .get(&res.entry.url)
                .set("User-Agent", &res.entry.user_agent)
                .set("Range", &format!("bytes={offset}-{end}"))
                .call()
                .map_err(|e| format!("download failed: {e}"))?;
            let status = resp.status();
            if status >= 400 {
                return Err(format!("download failed: HTTP {status}"));
            }
            if total.is_none() {
                if let Some(cr) = resp.header("Content-Range") {
                    total = cr.rsplit('/').next().and_then(|s| s.parse::<u64>().ok());
                }
            }
            let mut reader = resp.into_reader();
            let mut got = 0u64;
            loop {
                let n = reader.read(&mut buf).map_err(|e| format!("read failed: {e}"))?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n]).map_err(|e| format!("write failed: {e}"))?;
                got += n as u64;
            }
            offset += got;
            if got == 0 {
                if let Some(t) = total {
                    if offset < t {
                        return Err("download ended early".to_owned());
                    }
                }
                break;
            }
            if status == 200 {
                break;
            }
        }
        Ok(())
        })()
    };

    drop(file);
    if let Err(e) = dl_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, &dst).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("finalize failed: {e}")
    })?;
    Ok(dst)
}

pub fn list_local_downloads() -> Vec<ListRow> {
    let dir = download_dir();
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path: PathBuf = entry.path();
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if !matches!(ext, "m4a" | "aac" | "mp3" | "flac" | "ogg") {
            continue;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Unknown");
        let (title, id) = if let Some((name, rest)) = stem.rsplit_once(" [") {
            (name.to_owned(), rest.trim_end_matches(']').to_owned())
        } else {
            (stem.to_owned(), stem.to_owned())
        };
        out.push(ListRow::Track(Track {
            id,
            title,
            artist: "Local".to_owned(),
            duration: String::new(),
            thumb_url: None,
            local_path: Some(path),
        }));
    }
    out
}

pub const AUDIO_CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024;

pub fn audio_cache_dir() -> PathBuf {
    cache_path().with_file_name("audio-cache")
}

pub fn audio_cache_part_path(id: &str) -> Option<PathBuf> {
    if !is_safe_track_id(id) {
        return None;
    }
    let dir = audio_cache_dir();
    let pid = std::process::id();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(dir.join(format!("{id}.{pid}.{now}.part")))
}

/// Complete cached copy of a previously played song, bumping mtime for LRU eviction.
pub fn cached_audio_for(id: &str) -> Option<PathBuf> {
    if !is_safe_track_id(id) {
        return None;
    }
    let dir = audio_cache_dir();
    for ext in ["aac", "m4a"] {
        let p = dir.join(format!("{id}.{ext}"));
        let is_symlink = fs::symlink_metadata(&p)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true);
        if is_symlink {
            continue;
        }
        let Ok(meta) = fs::metadata(&p) else {
            continue;
        };
        if meta.is_file() && meta.len() > 0 {
            if let Ok(f) = fs::File::options().append(true).open(&p) {
                let _ = f.set_modified(std::time::SystemTime::now());
            }
            return Some(p);
        }
    }
    None
}

/// Commit a completed temporary `.part` file into the 256 MB LRU audio cache.
pub fn commit_audio_cache_part(id: &str, ext: &str, tmp: &Path) -> Result<PathBuf, String> {
    if !is_safe_track_id(id) || !matches!(ext, "aac" | "m4a") {
        return Err("invalid cache track id or extension".to_owned());
    }
    let dir = audio_cache_dir();
    let dir_is_symlink = fs::symlink_metadata(&dir)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if dir_is_symlink {
        return Err("refusing to write symlinked audio cache dir".to_owned());
    }
    fs::create_dir_all(&dir).map_err(|e| format!("cache mkdir failed: {e}"))?;
    let dst = dir.join(format!("{id}.{ext}"));
    let dst_is_symlink = fs::symlink_metadata(&dst)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if dst_is_symlink {
        return Err("refusing to overwrite symlinked audio cache file".to_owned());
    }
    fs::File::open(tmp)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("cache sync failed: {e}"))?;
    fs::rename(tmp, &dst).map_err(|e| format!("cache rename failed: {e}"))?;
    evict_audio_cache_in(&dir, AUDIO_CACHE_MAX_BYTES);
    Ok(dst)
}

/// Remove orphaned `.part` files and enforce the LRU byte cap inside `dir`.
pub fn evict_audio_cache_in(dir: &Path, limit: u64) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        let is_symlink = fs::symlink_metadata(&p)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true);
        if is_symlink {
            continue;
        }
        let Ok(m) = fs::metadata(&p) else {
            continue;
        };
        if !m.is_file() {
            continue;
        }
        if let (Ok(modified), len) = (m.modified(), m.len()) {
            files.push((modified, len, p));
        }
    }
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= limit {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// Finished cached songs that may be deleted, with their size: not the ids in `keep`, and not
/// `.part` files, which are still being written.
pub fn clearable_audio_in(dir: &Path, keep: &[&str]) -> Vec<(PathBuf, u64)> {
    let real = |p: &Path| fs::symlink_metadata(p).ok().filter(|m| !m.file_type().is_symlink());
    if real(dir).is_none() {
        return Vec::new();
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "aac" || x == "m4a"))
        .filter(|p| !p.file_stem().and_then(|s| s.to_str()).is_some_and(|id| keep.contains(&id)))
        .filter_map(|p| real(&p).filter(|m| m.is_file()).map(|m| (p, m.len())))
        .collect()
}

/// Once per process start: remove interrupted `.part` downloads and enforce the 256 MB cap.
pub fn tidy_audio_cache() {
    let dir = audio_cache_dir();
    if let Ok(rd) = fs::read_dir(&dir) {
        for p in rd.flatten().map(|e| e.path()) {
            let is_symlink = fs::symlink_metadata(&p)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(true);
            if !is_symlink && p.extension().is_some_and(|x| x == "part") {
                let _ = fs::remove_file(p);
            }
        }
    }
    evict_audio_cache_in(&dir, AUDIO_CACHE_MAX_BYTES);
}

/// Pre-download the next HLS track straight into the 256 MB LRU disk cache for gapless transitions.
/// Capped at 8 MiB per segment and aborts cleanly if `cancel` is set.
pub fn prefetch_hls_to_cache(
    agent: &crate::http::Client,
    track_id: &str,
    entry: &CachedUrl,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    const MAX_SEG_BYTES: u64 = 8 * 1024 * 1024;
    if !is_safe_track_id(track_id) || cached_audio_for(track_id).is_some() {
        return Ok(());
    }
    let Some(ref hls_url) = entry.hls_url else {
        return Ok(());
    };
    let dir = audio_cache_dir();
    if fs::symlink_metadata(&dir)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err("refusing to write symlinked audio cache dir".to_owned());
    }
    fs::create_dir_all(&dir).map_err(|e| format!("cache mkdir failed: {e}"))?;
    let part = audio_cache_part_path(track_id).ok_or("invalid track id")?;
    let res = (|| -> Result<(), String> {
        let segs = fetch_hls_segments(agent, hls_url, &entry.user_agent)?;
        let mut file = fs::File::create(&part).map_err(|e| format!("cache create failed: {e}"))?;
        for seg in segs {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            let resp = agent
                .get(&seg.url)
                .set("User-Agent", &entry.user_agent)
                .call()
                .map_err(|e| format!("prefetch failed: {e}"))?;
            let status = resp.status();
            if status >= 400 {
                return Err(format!("prefetch HTTP {status}"));
            }
            let mut raw = Vec::new();
            resp.into_reader()
                .take(MAX_SEG_BYTES)
                .read_to_end(&mut raw)
                .map_err(|e| format!("prefetch read failed: {e}"))?;
            let adts = strip_id3v2(&raw);
            file.write_all(adts).map_err(|e| format!("prefetch write failed: {e}"))?;
        }
        drop(file);
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        commit_audio_cache_part(track_id, "aac", &part)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&part);
    }
    res
}

pub fn local_download_for(id: &str) -> Option<PathBuf> {
    let dir = download_dir();
    let rd = fs::read_dir(&dir).ok()?;
    let suffix = format!("[{id}]");
    for entry in rd.flatten() {
        let p = entry.path();
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
        if !matches!(ext, "m4a" | "aac" | "mp3" | "flac" | "ogg") {
            continue;
        }
        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
            if stem.ends_with(&suffix) {
                return Some(p);
            }
        }
    }
    None
}

fn send_ytm_once(
    agent: &crate::http::Client,
    url: &str,
    body: &Value,
    cookie: Option<&str>,
) -> Result<(u16, crate::http::Response), String> {
    let profile = CLIENTS[3]; // WEB_REMIX
    let live_ver = profiles::live_web_remix_version();
    let client_ver = live_ver.as_deref().unwrap_or(profile.version);
    let mut payload = body.clone();
    if let Some(c) = payload.pointer_mut("/context/client") {
        c["clientVersion"] = json!(client_ver);
    }
    let mut req = agent
        .post(url)
        .set("User-Agent", profile.user_agent)
        .set("X-YouTube-Client-Name", profile.client_id)
        .set("X-YouTube-Client-Version", client_ver)
        .set("Origin", ORIGIN_YTM)
        .set("X-Origin", ORIGIN_YTM)
        .set("Referer", "https://music.youtube.com/")
        .set("Content-Type", "application/json");
    if let Some(c) = cookie {
        let selected = crate::auth::load_selected_profile();
        if let Some(ctx) = payload.get_mut("context") {
            crate::auth::apply_profile_context(ctx, &selected);
        }
        let (au, pid) = crate::auth::profile_headers(&selected);
        req = req.set("Cookie", c).set("X-Goog-AuthUser", &au);
        if let Some(ref p) = pid {
            req = req.set("X-Goog-PageId", p);
        }
        if let Some(auth) = crate::auth::build_auth_header(c, ORIGIN_YTM, now_unix_i64().max(0) as u64) {
            req = req.set("Authorization", &auth);
        }
    }
    let resp = req
        .send_json(payload)
        .map_err(|e| format!("request failed: {e}"))?;
    if let Some(c) = cookie {
        let _ = crate::auth::persist_set_cookies(c, &resp.set_cookies());
    }
    let status = resp.status();
    Ok((status, resp))
}

fn post_ytm_json(
    agent: &crate::http::Client,
    url: &str,
    body: Value,
    cookie: Option<&str>,
) -> Result<Value, String> {
    let (status, resp) = send_ytm_once(agent, url, &body, cookie)?;
    // On auth failure, try a single zero-WebView RotateCookies refresh and retry once.
    if (status == 401 || status == 403) && cookie.is_some() {
        if let Some(c) = cookie {
            if let crate::auth::RotateResult::Updated { cookie: fresh, .. } =
                crate::auth::rotate_cookies(agent, c, CLIENTS[3].user_agent, false)
            {
                let (retry_status, retry_resp) =
                    send_ytm_once(agent, url, &body, Some(&fresh))?;
                if retry_status >= 400 {
                    return Err(format!("HTTP {retry_status}"));
                }
                return retry_resp.into_json::<Value>();
            }
        }
    }
    if status >= 400 {
        return Err(format!("HTTP {status}"));
    }
    resp.into_json::<Value>()
}

pub fn search_songs(
    agent: &crate::http::Client,
    query: &str,
    visitor_data: Option<&str>,
    cookie: Option<&str>,
    limit: usize,
) -> Result<Vec<ListRow>, String> {
    let body = json!({
        "query": query,
        "params": "EgWKAQIIAWoKEAMQBBAJEAoQBQ%3D%3D",
        "context": build_client_json(CLIENTS[3], visitor_data),
    });
    let json = post_ytm_json(agent, SEARCH_URL_YTM, body, cookie)?;
    let mut out = Vec::new();
    collect_rows(&json, &mut out, limit, false);
    Ok(out)
}

pub enum BrowsePage<'a> {
    First(&'a str),
    /// Token returned with the page before.
    Next(&'a str),
}

/// One page of a list, and the token of the following page if there is one.
pub fn fetch_browse_page(
    agent: &crate::http::Client,
    page: BrowsePage,
    visitor_data: Option<&str>,
    cookie: Option<&str>,
    prefer_collections: bool,
    limit: usize,
) -> Result<(Vec<ListRow>, Option<String>), String> {
    let (key, value) = match page {
        BrowsePage::First(id) => ("browseId", id),
        BrowsePage::Next(token) => ("continuation", token),
    };
    let mut body = json!({ "context": build_client_json(CLIENTS[3], visitor_data) });
    body[key] = json!(value);
    let json = post_ytm_json(agent, BROWSE_URL_YTM, body, cookie)?;
    let mut out = Vec::new();
    collect_rows(&json, &mut out, limit, prefer_collections);
    Ok((out, next_page_token(&json)))
}

/// Only the token of the list itself. The one of the surrounding page leads to suggested songs,
/// which do not belong to the playlist.
fn next_page_token(v: &Value) -> Option<String> {
    const LISTS: &[&str] = &[
        "musicPlaylistShelfRenderer",
        "musicShelfRenderer",
        "gridRenderer",
        "musicPlaylistShelfContinuation",
        "musicShelfContinuation",
        "gridContinuation",
        "appendContinuationItemsAction",
    ];
    match v {
        Value::Object(map) => map.iter().find_map(|(k, child)| {
            if LISTS.contains(&k.as_str()) {
                let old = child.pointer("/continuations/0/nextContinuationData/continuation");
                let new = ["contents", "items", "continuationItems"]
                    .iter()
                    .filter_map(|c| child.get(c)?.as_array()?.last())
                    .find_map(|i| {
                        i.pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
                    });
                if let Some(token) = old.or(new).and_then(Value::as_str) {
                    return Some(token.to_owned());
                }
            }
            next_page_token(child)
        }),
        Value::Array(items) => items.iter().find_map(next_page_token),
        _ => None,
    }
}

/// Songs, artists, albums and playlists matching a half-typed query. Roughly three times faster
/// and five times smaller than a full search.
pub fn search_suggestions(
    agent: &crate::http::Client,
    input: &str,
    visitor_data: Option<&str>,
    cookie: Option<&str>,
) -> Result<Vec<ListRow>, String> {
    let body = json!({ "input": input, "context": build_client_json(CLIENTS[3], visitor_data) });
    let json = post_ytm_json(agent, SUGGEST_URL_YTM, body, cookie)?;
    let mut out = Vec::new();
    collect_suggestions(&json, &mut out);
    Ok(out)
}

fn collect_suggestions(v: &Value, out: &mut Vec<ListRow>) {
    match v {
        Value::Object(map) => {
            let Some(item) = map.get("musicResponsiveListItemRenderer") else {
                return map.values().for_each(|c| collect_suggestions(c, out));
            };
            // Only artists, albums and playlists carry a page of their own; their play overlay
            // must not make them look like songs.
            let is_page = item.get("navigationEndpoint").is_some_and(|n| n.get("browseEndpoint").is_some());
            if is_page {
                collect_rows(v, out, usize::MAX, true);
            } else if let Some(t) = parse_responsive_track(item) {
                push_unique_row(out, ListRow::Track(t));
            }
        }
        Value::Array(arr) => arr.iter().for_each(|c| collect_suggestions(c, out)),
        _ => {}
    }
}

/// Songs YouTube Music would play after `video_id` (its automatic "radio" queue), seed first.
pub fn fetch_radio(
    agent: &crate::http::Client,
    video_id: &str,
    visitor_data: Option<&str>,
    cookie: Option<&str>,
) -> Result<Vec<Track>, String> {
    let body = json!({
        "videoId": video_id,
        "playlistId": format!("RDAMVM{video_id}"),
        "isAudioOnly": true,
        "context": build_client_json(CLIENTS[3], visitor_data),
    });
    let json = post_ytm_json(agent, NEXT_URL_YTM, body, cookie)?;
    let mut out = Vec::new();
    collect_radio(&json, &mut out);
    Ok(out)
}

/// Whether the signed-in user likes this song.
pub fn fetch_liked(
    agent: &crate::http::Client,
    video_id: &str,
    visitor_data: Option<&str>,
    cookie: Option<&str>,
) -> Result<bool, String> {
    let body = json!({
        "videoId": video_id,
        "isAudioOnly": true,
        "context": build_client_json(CLIENTS[3], visitor_data),
    });
    let json = post_ytm_json(agent, NEXT_URL_YTM, body, cookie)?;
    find_liked(&json, video_id).ok_or_else(|| "no like state".to_owned())
}

/// YouTube answers in one of two formats: the button itself, or a separate state whose key
/// contains the video id.
fn find_liked(v: &Value, video_id: &str) -> Option<bool> {
    match v {
        Value::Object(map) => {
            if let Some(e) = map.get("likeStatusEntity") {
                let key = decode_key(e.get("key").and_then(Value::as_str).unwrap_or(""));
                if key.windows(video_id.len()).any(|w| w == video_id.as_bytes()) {
                    return e.get("likeStatus").and_then(Value::as_str).map(|s| s == "LIKE");
                }
            }
            if let Some(b) = map.get("likeButtonRenderer") {
                if b.pointer("/target/videoId").and_then(Value::as_str) == Some(video_id) {
                    return b.get("likeStatus").and_then(Value::as_str).map(|s| s == "LIKE");
                }
            }
            map.values().find_map(|c| find_liked(c, video_id))
        }
        Value::Array(items) => items.iter().find_map(|c| find_liked(c, video_id)),
        _ => None,
    }
}

/// URL-safe base64, up to the padding.
fn decode_key(key: &str) -> Vec<u8> {
    let (mut out, mut bits, mut n) = (Vec::new(), 0u32, 0);
    for c in key.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => break,
        };
        bits = bits << 6 | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    out
}

/// Like a song, or take the like back.
pub fn set_liked(
    agent: &crate::http::Client,
    video_id: &str,
    liked: bool,
    visitor_data: Option<&str>,
    cookie: &str,
) -> Result<(), String> {
    let body = json!({
        "target": { "videoId": video_id },
        "context": build_client_json(CLIENTS[3], visitor_data),
    });
    let url = if liked { LIKE_URL_YTM } else { UNLIKE_URL_YTM };
    post_ytm_json(agent, url, body, Some(cookie)).map(|_| ())
}

fn collect_radio(v: &Value, out: &mut Vec<Track>) {
    match v {
        Value::Object(map) => {
            if let Some(item) = map.get("playlistPanelVideoRenderer") {
                let id = item.get("videoId").and_then(Value::as_str).filter(|s| s.len() == 11);
                let title = item.get("title").map(join_runs_text).unwrap_or_default();
                if let (Some(id), false) = (id, title.is_empty()) {
                    let byline = item.get("longBylineText").map(join_runs_text).unwrap_or_default();
                    if !out.iter().any(|t| t.id == id) {
                        out.push(Track {
                            id: id.to_owned(),
                            title,
                            artist: byline.split('•').next().unwrap_or("").trim().to_owned(),
                            duration: item.get("lengthText").map(join_runs_text).unwrap_or_default(),
                            thumb_url: extract_thumb_url(item),
                            local_path: None,
                        });
                    }
                }
                return;
            }
            map.values().for_each(|c| collect_radio(c, out));
        }
        Value::Array(arr) => arr.iter().for_each(|c| collect_radio(c, out)),
        _ => {}
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub time_ms: Option<u64>,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct LyricsData {
    pub lines: Vec<LyricLine>,
    pub synced: bool,
}

use std::fmt::Write as _;
fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn parse_duration_secs(s: &str) -> Option<u64> {
    let mut parts = s.trim().split(':');
    let first = parts.next()?.parse::<u64>().ok()?;
    let second = parts.next()?.parse::<u64>().ok()?;
    match parts.next() {
        Some(third) => Some(first * 3600 + second * 60 + third.parse::<u64>().ok()?),
        None => Some(first * 60 + second),
    }
}

fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    let (mm, rest) = tag.split_once(':')?;
    if mm.is_empty() || !mm.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mins = mm.parse::<u64>().ok()?;
    let (ss, frac_ms) = match rest.split_once('.').or_else(|| rest.split_once(':')) {
        Some((s, f)) => {
            if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) || f.is_empty() || !f.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let ms = match f.len() {
                1 => f.parse::<u64>().ok()? * 100,
                2 => f.parse::<u64>().ok()? * 10,
                _ => f[..3].parse::<u64>().ok()?,
            };
            (s.parse::<u64>().ok()?, ms)
        }
        None => {
            if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            (rest.parse::<u64>().ok()?, 0)
        }
    };
    Some((mins * 60 + ss) * 1000 + frac_ms)
}

pub fn parse_lrc(raw: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut rest = line.trim();
        let mut stamps = Vec::new();
        while let Some(after_open) = rest.strip_prefix('[') {
            let Some(close_idx) = after_open.find(']') else {
                break;
            };
            let tag = &after_open[..close_idx];
            if let Some(ms) = parse_lrc_timestamp(tag) {
                stamps.push(ms);
                rest = &after_open[close_idx + 1..];
            } else {
                // Skip non-timestamp metadata tags like [ar:...], [ti:...].
                if stamps.is_empty() {
                    rest = "";
                }
                break;
            }
        }
        if stamps.is_empty() {
            continue;
        }
        let text = rest.trim().to_owned();
        for ms in stamps {
            out.push(LyricLine {
                time_ms: Some(ms),
                text: text.clone(),
            });
        }
    }
    out.sort_by_key(|l| l.time_ms.unwrap_or(0));
    out
}

fn fetch_lrclib(agent: &crate::http::Client, track: &Track) -> Option<(Option<String>, Option<String>)> {
    let title = track.title.trim();
    let artist = track.artist.trim().trim_end_matches(" - Topic").trim();
    if title.is_empty() || artist.is_empty() || artist.eq_ignore_ascii_case("Local") {
        return None;
    }
    let mut url = format!(
        "https://lrclib.net/api/get?track_name={}&artist_name={}",
        urlencode(title),
        urlencode(artist)
    );
    if let Some(secs) = parse_duration_secs(&track.duration) {
        let _ = write!(&mut url, "&duration={secs}");
    }
    let resp = agent
        .get(&url)
        .set("User-Agent", "MinTubeMusic/0.2.0 (https://github.com/droopy-snoot/mintube-music)")
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let v: Value = resp.into_json().ok()?;
    let synced = v
        .get("syncedLyrics")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let plain = v
        .get("plainLyrics")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (synced.is_some() || plain.is_some()).then_some((synced, plain))
}

pub fn fetch_lyrics_data(
    agent: &crate::http::Client,
    track: &Track,
    visitor_data: Option<&str>,
    cookie: Option<&str>,
) -> Option<LyricsData> {
    let lrc = fetch_lrclib(agent, track);
    if let Some((Some(synced_raw), _)) = &lrc {
        let lines = parse_lrc(synced_raw);
        if !lines.is_empty() {
            return Some(LyricsData {
                lines,
                synced: true,
            });
        }
    }
    if let Some(ytm_text) = fetch_lyrics(agent, &track.id, visitor_data, cookie) {
        let lines = ytm_text
            .lines()
            .map(|l| LyricLine {
                time_ms: None,
                text: l.to_owned(),
            })
            .collect();
        return Some(LyricsData {
            lines,
            synced: false,
        });
    }
    if let Some((_, Some(plain_raw))) = lrc {
        let lines = plain_raw
            .lines()
            .map(|l| LyricLine {
                time_ms: None,
                text: l.to_owned(),
            })
            .collect();
        return Some(LyricsData {
            lines,
            synced: false,
        });
    }
    None
}

pub fn fetch_lyrics(
    agent: &crate::http::Client,
    video_id: &str,
    visitor_data: Option<&str>,
    cookie: Option<&str>,
) -> Option<String> {
    let next_body = json!({
        "videoId": video_id,
        "context": build_client_json(CLIENTS[3], visitor_data),
    });
    let next_json = post_ytm_json(agent, NEXT_URL_YTM, next_body, cookie).ok()?;
    let lyrics_id = find_lyrics_browse_id(&next_json)?;
    let browse_body = json!({
        "browseId": lyrics_id,
        "context": build_client_json(CLIENTS[3], visitor_data),
    });
    let browse_json = post_ytm_json(agent, BROWSE_URL_YTM, browse_body, cookie).ok()?;
    find_lyrics_text(&browse_json)
}

fn find_lyrics_browse_id(v: &Value) -> Option<String> {
    match v {
        Value::Object(map) => {
            if let Some(title) = map.get("title").and_then(Value::as_str) {
                if title.eq_ignore_ascii_case("Lyrics") {
                    if let Some(bid) = map
                        .get("endpoint")
                        .and_then(|e| e.get("browseEndpoint"))
                        .and_then(|b| b.get("browseId"))
                        .and_then(Value::as_str)
                    {
                        if bid.starts_with("MPLYt_") {
                            return Some(bid.to_owned());
                        }
                    }
                }
            }
            if let Some(bid) = map.get("browseId").and_then(Value::as_str) {
                if bid.starts_with("MPLYt_") {
                    return Some(bid.to_owned());
                }
            }
            for child in map.values() {
                if let Some(found) = find_lyrics_browse_id(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(find_lyrics_browse_id),
        _ => None,
    }
}

fn find_lyrics_text(v: &Value) -> Option<String> {
    match v {
        Value::Object(map) => {
            if let Some(shelf) = map.get("musicDescriptionShelfRenderer") {
                let text = shelf.get("description").map(join_runs_text).unwrap_or_default();
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            }
            for child in map.values() {
                if let Some(found) = find_lyrics_text(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(find_lyrics_text),
        _ => None,
    }
}

fn first_run_text(v: &Value) -> Option<&str> {
    v.get("runs")?.as_array()?.first()?.get("text")?.as_str()
}

fn join_runs_text(v: &Value) -> String {
    v.get("runs")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default()
}

fn find_key_str(v: &Value, key: &str, min_len: usize) -> Option<String> {
    match v {
        Value::Object(map) => {
            if let Some(s) = map.get(key).and_then(Value::as_str) {
                if s.len() >= min_len {
                    return Some(s.to_owned());
                }
            }
            for child in map.values() {
                if let Some(found) = find_key_str(child, key, min_len) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(|c| find_key_str(c, key, min_len)),
        _ => None,
    }
}

fn looks_like_duration(s: &str) -> bool {
    let parts: Vec<&str> = s.split(':').collect();
    (2..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn normalize_thumb_url(raw: &str) -> String {
    if raw.contains("googleusercontent.com") {
        if let Some((base, _)) = raw.split_once('=') {
            return format!("{base}=w360-h360-l90-rj");
        }
    }
    raw.to_owned()
}

fn extract_thumb_url(v: &Value) -> Option<String> {
    let arr = v
        .get("thumbnail")
        .and_then(|t| {
            t.get("musicThumbnailRenderer")
                .and_then(|m| m.get("thumbnail"))
                .or(Some(t))
        })
        .and_then(|t| t.get("thumbnails"))
        .or_else(|| v.get("thumbnailRenderer")?.get("musicThumbnailRenderer")?.get("thumbnail")?.get("thumbnails"))
        .and_then(Value::as_array)?;
    arr.last()?
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("https://"))
        .map(normalize_thumb_url)
}

pub fn fetch_cover_bytes(agent: &crate::http::Client, track: &Track) -> Option<Vec<u8>> {
    let mut urls: Vec<String> = Vec::with_capacity(2);
    if let Some(ref u) = track.thumb_url {
        urls.push(u.clone());
    }
    urls.push(format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", track.id));
    for url in urls {
        let Ok(resp) = agent.get(&url).call() else {
            continue;
        };
        let mut buf = Vec::new();
        if resp.into_reader().take(512 * 1024).read_to_end(&mut buf).is_ok() && buf.len() > 256 {
            return Some(buf);
        }
    }
    None
}

pub fn fetch_mini_cover_bytes(
    agent: &crate::http::Client,
    id: &str,
    thumb_url: Option<&str>,
) -> Option<Vec<u8>> {
    let mut urls: Vec<String> = Vec::with_capacity(2);
    if let Some(u) = thumb_url {
        let small = if u.contains("googleusercontent.com") {
            u.split_once('=')
                .map(|(base, _)| format!("{base}=w64-h64-l90-rj"))
                .unwrap_or_else(|| u.to_owned())
        } else {
            u.to_owned()
        };
        urls.push(small);
    }
    if id.len() == 11 {
        urls.push(format!("https://i.ytimg.com/vi/{id}/default.jpg"));
    }
    for url in urls {
        let Ok(resp) = agent.get(&url).call() else {
            continue;
        };
        let mut buf = Vec::new();
        if resp.into_reader().take(256 * 1024).read_to_end(&mut buf).is_ok() && buf.len() > 256 {
            return Some(buf);
        }
    }
    None
}

fn parse_responsive_track(item: &Value) -> Option<Track> {
    let id = item
        .get("playlistItemData")
        .and_then(|p| p.get("videoId"))
        .and_then(Value::as_str)
        .filter(|s| s.len() == 11)
        .map(str::to_owned)
        .or_else(|| find_key_str(item.get("overlay")?, "videoId", 11).filter(|s| s.len() == 11))?;
    let cols = item.get("flexColumns")?.as_array()?;
    let title = cols
        .first()
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|r| r.get("text"))
        .and_then(first_run_text)?
        .to_owned();
    let meta = cols
        .get(1)
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|r| r.get("text"))
        .map(join_runs_text)
        .unwrap_or_default();
    let mut artist = String::new();
    let mut duration = String::new();
    for part in meta.split('•').map(str::trim).filter(|s| !s.is_empty()) {
        if looks_like_duration(part) {
            duration = part.to_owned();
        } else if artist.is_empty()
            && !matches!(part, "Song" | "Video" | "Album" | "Single")
            && !part.ends_with(" views")
            && !part.ends_with(" plays")
        {
            artist = part.to_owned();
        }
    }
    Some(Track {
        id,
        title,
        artist,
        duration,
        thumb_url: extract_thumb_url(item),
        local_path: None,
    })
}

fn parse_two_row(two_row: &Value, prefer_collections: bool) -> Option<ListRow> {
    let nav = two_row.get("navigationEndpoint")?;
    let title = two_row.get("title").and_then(first_run_text)?.to_owned();
    let subtitle = two_row.get("subtitle").map(join_runs_text).unwrap_or_default();

    let browse_id = nav
        .get("browseEndpoint")
        .and_then(|b| b.get("browseId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && *s != "FEmusic_liked_videos")
        .map(str::to_owned);
    let video_id = find_key_str(nav, "videoId", 11).filter(|s| s.len() == 11);

    if prefer_collections {
        if let Some(bid) = browse_id {
            return Some(ListRow::Collection(Collection {
                browse_id: bid,
                title,
                subtitle,
                thumb_url: extract_thumb_url(two_row),
            }));
        }
    }
    if let Some(id) = video_id {
        return Some(ListRow::Track(Track {
            id,
            title,
            artist: subtitle,
            duration: String::new(),
            thumb_url: extract_thumb_url(two_row),
            local_path: None,
        }));
    }
    browse_id.map(|bid| {
        ListRow::Collection(Collection {
            browse_id: bid,
            title,
            subtitle,
            thumb_url: extract_thumb_url(two_row),
        })
    })
}

fn push_unique_row(out: &mut Vec<ListRow>, row: ListRow) {
    let dup = match &row {
        ListRow::Track(t) => out.iter().any(|r| matches!(r, ListRow::Track(x) if x.id == t.id)),
        ListRow::Collection(c) => out
            .iter()
            .any(|r| matches!(r, ListRow::Collection(x) if x.browse_id == c.browse_id)),
    };
    if !dup {
        out.push(row);
    }
}

fn collect_rows(v: &Value, out: &mut Vec<ListRow>, limit: usize, prefer_collections: bool) {
    if out.len() >= limit {
        return;
    }
    match v {
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                if prefer_collections {
                    if let Some(bid) = item
                        .get("navigationEndpoint")
                        .and_then(|n| n.get("browseEndpoint"))
                        .and_then(|b| b.get("browseId"))
                        .and_then(Value::as_str)
                    {
                        if let Some(title) = item
                            .get("flexColumns")
                            .and_then(Value::as_array)
                            .and_then(|a| a.first())
                            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
                            .and_then(|r| r.get("text"))
                            .and_then(first_run_text)
                        {
                            let subtitle = item
                                .get("flexColumns")
                                .and_then(Value::as_array)
                                .and_then(|a| a.get(1))
                                .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
                                .and_then(|r| r.get("text"))
                                .map(join_runs_text)
                                .unwrap_or_default();
                            push_unique_row(
                                out,
                                ListRow::Collection(Collection {
                                    browse_id: bid.to_owned(),
                                    title: title.to_owned(),
                                    subtitle,
                                    thumb_url: extract_thumb_url(item),
                                }),
                            );
                            return;
                        }
                    }
                }
                if let Some(track) = parse_responsive_track(item) {
                    push_unique_row(out, ListRow::Track(track));
                    return;
                }
            }
            if let Some(two_row) = map.get("musicTwoRowItemRenderer") {
                if let Some(row) = parse_two_row(two_row, prefer_collections) {
                    push_unique_row(out, row);
                    return;
                }
            }
            for child in map.values() {
                collect_rows(child, out, limit, prefer_collections);
                if out.len() >= limit {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_rows(child, out, limit, prefer_collections);
                if out.len() >= limit {
                    return;
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_like_state_of_the_right_song() {
        let button = |id: &str, s: &str| json!({"likeButtonRenderer": {"target": {"videoId": id}, "likeStatus": s}});
        let v = json!({"actions": [button("other", "LIKE"), button("this", "INDIFFERENT")]});
        assert_eq!(find_liked(&v, "this"), Some(false));
        assert_eq!(find_liked(&v, "other"), Some(true));
        assert_eq!(find_liked(&button("this", "DISLIKE"), "this"), Some(false));
        assert_eq!(find_liked(&v, "missing"), None);

        let entity = |s: &str| json!({"mutations": [{"payload": {"likeStatusEntity": {
            "key": "EgtIUi1RZG1NUVJTSSA-KAE%3D", "likeStatus": s}}}]});
        assert_eq!(find_liked(&entity("LIKE"), "HR-QdmMQRSI"), Some(true));
        assert_eq!(find_liked(&entity("INDIFFERENT"), "HR-QdmMQRSI"), Some(false));
        assert_eq!(find_liked(&entity("LIKE"), "LZQ-heAR8Lc"), None);
    }

    #[test]
    fn follows_the_list_and_not_its_suggestions() {
        let item = |t: &str| json!({"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": t}}}});
        let suggestions = json!([{"nextContinuationData": {"continuation": "suggested"}}]);
        let first = json!({"sectionListRenderer": {
            "continuations": suggestions,
            "contents": [{"musicPlaylistShelfRenderer": {"contents": [{}, item("page2")]}}],
        }});
        assert_eq!(next_page_token(&first).as_deref(), Some("page2"));
        let last = json!({"sectionListRenderer": {
            "continuations": suggestions,
            "contents": [{"musicPlaylistShelfRenderer": {"contents": [{}]}}],
        }});
        assert_eq!(next_page_token(&last), None);
        let more = json!({"onResponseReceivedActions": [{"appendContinuationItemsAction": {"continuationItems": [{}, item("page3")]}}]});
        assert_eq!(next_page_token(&more).as_deref(), Some("page3"));
        let grid = json!({"gridRenderer": {"items": [{}], "continuations": [{"nextContinuationData": {"continuation": "grid2"}}]}});
        assert_eq!(next_page_token(&grid).as_deref(), Some("grid2"));
    }

    #[test]
    fn parses_expire_visitor_sapisid_and_responsive_item() {
        assert_eq!(
            parse_expire_param("https://rr1.googlevideo.com/videoplayback?itag=140&expire=1799999999"),
            Some(1799999999)
        );
        assert_eq!(
            extract_visitor_data_from_html(r#"{"VISITOR_DATA":"Cgt1234"}"#).as_deref(),
            Some("Cgt1234")
        );
        assert_eq!(extract_sapisid("SID=a; SAPISID=tok123"), Some("tok123"));
        let h = make_sapisidhash("tok123", ORIGIN_YTM, 1700000000);
        assert_eq!(h.len(), "SAPISIDHASH 1700000000_".len() + 40);

        let sample = json!({
            "musicResponsiveListItemRenderer": {
                "playlistItemData": { "videoId": "5NV6Rdv1a3I" },
                "flexColumns": [
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Get Lucky" }] } } },
                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Song • Daft Punk • 4:09" }] } } }
                ]
            }
        });
        let mut rows = Vec::new();
        collect_rows(&sample, &mut rows, 5, false);
        assert_eq!(rows.len(), 1);
        match &rows[0] {
            ListRow::Track(t) => {
                assert_eq!(t.title, "Get Lucky");
                assert_eq!(t.artist, "Daft Punk");
                assert_eq!(t.duration, "4:09");
            }
            _ => panic!("expected Track"),
        }
    }

    #[test]
    fn suggestions_tell_songs_from_pages() {
        let col = |t: &str| json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": t }] } } });
        let overlay = json!({ "playEndpoint": { "watchEndpoint": { "videoId": "5NV6Rdv1a3I" } } });
        let v = json!([
            { "musicResponsiveListItemRenderer": {
                "navigationEndpoint": { "browseEndpoint": { "browseId": "UCabc" } },
                "overlay": overlay, "flexColumns": [col("Tim Maia"), col("5.84M monthly audience")] } },
            { "musicResponsiveListItemRenderer": {
                "navigationEndpoint": { "watchEndpoint": { "videoId": "5NV6Rdv1a3I" } },
                "overlay": overlay, "flexColumns": [col("Sossego"), col("Song • Tim Maia • 90M plays")] } }
        ]);
        let mut out = Vec::new();
        collect_suggestions(&v, &mut out);
        assert!(matches!(&out[0], ListRow::Collection(c) if c.browse_id == "UCabc" && c.title == "Tim Maia"));
        assert!(matches!(&out[1], ListRow::Track(t) if t.title == "Sossego" && t.artist == "Tim Maia"));
    }

    #[test]
    fn parses_radio_queue_without_duplicates() {
        let item = json!({ "playlistPanelVideoRenderer": {
            "videoId": "5NV6Rdv1a3I",
            "title": { "runs": [{ "text": "Get Lucky" }] },
            "longBylineText": { "runs": [{ "text": "Daft Punk" }, { "text": " • " }, { "text": "RAM" }] },
            "lengthText": { "runs": [{ "text": "4:09" }] }
        }});
        let mut out = Vec::new();
        collect_radio(&json!({ "contents": [item, item, { "other": 1 }] }), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].artist.as_str(), out[0].duration.as_str()), ("Daft Punk", "4:09"));
    }

    #[test]
    fn parses_synced_lrc_and_skips_metadata() {
        let raw = "[ar:Daft Punk]\n[ti:Get Lucky]\n[00:12.34] Like the legend\n[00:15.5][01:02.005] We're up all night\n";
        let lines = parse_lrc(raw);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time_ms, Some(12_340));
        assert_eq!(lines[0].text, "Like the legend");
        assert_eq!(lines[1].time_ms, Some(15_500));
        assert_eq!(lines[1].text, "We're up all night");
        assert_eq!(lines[2].time_ms, Some(62_005));
        assert_eq!(parse_duration_secs("4:09"), Some(249));
        assert_eq!(parse_duration_secs("1:02:03"), Some(3723));
        assert_eq!(urlencode("Daft Punk & Co"), "Daft%20Punk%20%26%20Co");
    }

    #[test]
    fn validates_track_ids_against_path_traversal() {
        assert!(is_safe_track_id("5NV6Rdv1a3I"));
        assert!(is_safe_track_id("abc-123_XYZ"));
        assert!(!is_safe_track_id(""));
        assert!(!is_safe_track_id("../evil"));
        assert!(!is_safe_track_id("a/b"));
        assert!(!is_safe_track_id("a\\b"));
    }

    #[test]
    fn parses_hls_audio_playlists_segments_and_id3v2() {
        let master = r#"#EXTM3U
#EXT-X-MEDIA:URI="https://manifest.googlevideo.com/api/manifest/hls_playlist/expire/1798695663/itag/233/a",TYPE=AUDIO,GROUP-ID="233",DEFAULT=YES
#EXT-X-MEDIA:URI="https://manifest.googlevideo.com/api/manifest/hls_playlist/expire/1798695663/itag/234/b",TYPE=AUDIO,GROUP-ID="234",DEFAULT=YES
"#;
        let (itag, uri) = pick_best_hls_audio_playlist(master).expect("pick 234");
        assert_eq!(itag, 234);
        assert!(uri.ends_with("/itag/234/b"));

        let media = "#EXTM3U\n#EXTINF:7.0,\nhttps://rr1.googlevideo.com/seg0\n#EXTINF:5.5,\nhttps://rr1.googlevideo.com/seg1\n#EXT-X-ENDLIST\n";
        let segs = parse_hls_segments(media);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].url, "https://rr1.googlevideo.com/seg0");
        assert!((segs[0].duration_secs - 7.0).abs() < 1e-6);
        assert!((segs[1].duration_secs - 5.5).abs() < 1e-6);

        // Synthetic 10-byte ID3 header + 4-byte payload followed by ADTS syncword 0xFF 0xF1
        let tagged = [b'I', b'D', b'3', 3, 0, 0, 0, 0, 0, 4, 1, 2, 3, 4, 0xff, 0xf1];
        assert_eq!(strip_id3v2(&tagged), &[0xff, 0xf1]);
        assert_eq!(strip_id3v2(&[0xff, 0xf1, 0x50]), &[0xff, 0xf1, 0x50]);
    }

    #[test]
    fn clearing_keeps_songs_in_use_and_unfinished_files() {
        let dir = std::env::temp_dir().join(format!("mintube-clear-{}", std::process::id()));
        fs::create_dir_all(dir.join("folder.aac")).unwrap();
        for name in ["old.aac", "old2.m4a", "playing.aac", "next.m4a", "busy.1.2.part", "notes.txt"] {
            fs::write(dir.join(name), "abc").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("notes.txt"), dir.join("link.aac")).unwrap();
        let mut found = clearable_audio_in(&dir, &["playing", "next"]);
        found.sort();
        assert_eq!(found, [(dir.join("old.aac"), 3), (dir.join("old2.m4a"), 3)]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn audio_cache_evicts_oldest_files_to_limit() {
        let dir = std::env::temp_dir().join(format!("mintube-cache-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let old = dir.join("old.aac");
        let mid = dir.join("mid.aac");
        let new = dir.join("new.aac");
        let base = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for (p, secs) in [(&old, 10u64), (&mid, 20), (&new, 30)] {
            fs::write(p, vec![1u8; 100]).unwrap();
            fs::File::options()
                .append(true)
                .open(p)
                .unwrap()
                .set_modified(base + std::time::Duration::from_secs(secs))
                .unwrap();
        }
        evict_audio_cache_in(&dir, 200);
        assert!(!old.exists());
        assert!(mid.exists());
        assert!(new.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_live_web_remix_version_strictly() {
        let html = r#"<script>ytcfg.set({"INNERTUBE_CLIENT_VERSION":"1.20261213.16.00"});</script>"#;
        assert_eq!(
            extract_client_version_from_html(html).as_deref(),
            Some("1.20261213.16.00")
        );
        let fallback = r#"{"INNERTUBE_CONTEXT_CLIENT_VERSION":"1.20261215.01.00"}"#;
        assert_eq!(
            extract_client_version_from_html(fallback).as_deref(),
            Some("1.20261215.01.00")
        );
        let bad = r#"{"INNERTUBE_CLIENT_VERSION":"1.2026/evil"}"#;
        assert_eq!(extract_client_version_from_html(bad), None);
    }

    #[test]
    fn ranks_clients_healthy_first_and_never_drops_cooled_down() {
        let mk = |key: &str| profiles::DynamicClientProfile {
            key: key.to_owned(),
            name: "VISIONOS".to_owned(),
            client_id: "101".to_owned(),
            version: "1.0".to_owned(),
            user_agent: "ua".to_owned(),
            device_make: String::new(),
            device_model: String::new(),
            os_name: String::new(),
            os_version: String::new(),
            use_ytm_host: false,
            send_auth: false,
            prefer_segmented: true,
        };
        let list = vec![mk("cooled"), mk("degraded"), mk("untried"), mk("healthy_old"), mk("healthy_new")];
        let mut health = HashMap::new();
        health.insert("cooled".to_owned(), ClientHealth { ok: 1, fail: 3, consec_fail: 3, last_ok_unix: 100, cooldown_until: 5000 });
        health.insert("degraded".to_owned(), ClientHealth { ok: 1, fail: 1, consec_fail: 1, last_ok_unix: 100, cooldown_until: 0 });
        health.insert("healthy_old".to_owned(), ClientHealth { ok: 5, fail: 0, consec_fail: 0, last_ok_unix: 100, cooldown_until: 0 });
        health.insert("healthy_new".to_owned(), ClientHealth { ok: 2, fail: 0, consec_fail: 0, last_ok_unix: 900, cooldown_until: 0 });

        let ranked = rank_clients(list, &health, 1000);
        let keys: Vec<&str> = ranked.iter().map(|(p, _)| p.key.as_str()).collect();
        assert_eq!(keys, vec!["healthy_new", "healthy_old", "untried", "degraded", "cooled"]);
        assert!(ranked.last().unwrap().1, "cooled must be flagged on_cooldown");
    }

    #[test]
    fn invalidate_cached_url_removes_entry_and_cools_down_after_two_strikes() {
        let mut cache = ResolverCache::default();
        cache.urls.insert(
            "abc12345678".to_owned(),
            CachedUrl {
                url: "https://example.com/a".to_owned(),
                user_agent: "ua".to_owned(),
                client: "visionos".to_owned(),
                itag: 234,
                mime: "audio/aac".to_owned(),
                content_length: None,
                expire_unix: now_unix_i64() + 3600,
                hls_url: None,
                duration_secs: None,
            },
        );
        invalidate_cached_url(&mut cache, "abc12345678", Some("visionos"));
        assert!(!cache.urls.contains_key("abc12345678"));
        assert_eq!(cache.health["visionos"].consec_fail, 1);
        assert_eq!(cache.health["visionos"].cooldown_until, 0);

        invalidate_cached_url(&mut cache, "abc12345678", Some("visionos"));
        assert_eq!(cache.health["visionos"].consec_fail, 2);
        assert!(cache.health["visionos"].cooldown_until > now_unix_i64());
    }
}
