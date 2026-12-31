//! Burst downloader. A whole song is pulled at full speed into the on-disk cache and the network is
//! then left alone, so the radio sleeps for the rest of the track and replays cost no data at all.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, SystemTime};

use crate::http::Client;
use crate::innertube::{self, ListRow, ResolverCache, Track};
use crate::player::{Place, Saved};
use crate::{post, Ev};

const CHUNK: u64 = 1024 * 1024;
/// Enough for the MP4 header, index and several seconds of audio.
const START_AFTER: u64 = 96 * 1024;
const AUDIO_CACHE_BYTES: u64 = 256 * 1024 * 1024;
const ART_CACHE_BYTES: u64 = 24 * 1024 * 1024;

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

static RESOLVER: LazyLock<Mutex<ResolverCache>> = LazyLock::new(|| {
    let mut c = innertube::load_cache();
    let now = innertube::now_unix_i64();
    c.urls.retain(|_, u| u.expire_unix > now);
    Mutex::new(c)
});

/// Kept apart from `RESOLVER`, which stays locked while a song is being looked up: searching and
/// browsing must not wait for that.
static VISITOR: Mutex<Option<String>> = Mutex::new(None);

/// Anonymous visitor id every InnerTube request carries, fetched once and cached on disk.
pub fn visitor(cookie: Option<&str>) -> Option<String> {
    let known = lock(&VISITOR).clone();
    if known.is_some() {
        return known;
    }
    let mut c = lock(&RESOLVER);
    innertube::ensure_visitor_data(&innertube::make_agent(), &mut c, cookie);
    *lock(&VISITOR) = c.visitor_data.clone();
    c.visitor_data.clone()
}

pub fn forget_visitor() {
    let mut c = lock(&RESOLVER);
    c.visitor_data = None;
    *lock(&VISITOR) = None;
    innertube::save_cache(&c);
}

fn queue_path() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("queue.json")
}

/// The songs, which can be thousands, so only written when they change.
pub fn save_queue(q: &impl serde::Serialize) -> bool {
    write_json(&queue_path(), q)
}

/// Where the queue is, written much more often.
pub fn save_place(p: &Place) {
    write_json(&queue_path().with_file_name("place.json"), p);
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> bool {
    let tmp = path.with_extension("tmp");
    let write = || {
        let mut f = std::io::BufWriter::new(fs::File::create(&tmp)?);
        serde_json::to_writer(&mut f, value)?;
        std::io::Write::flush(&mut f)?;
        fs::rename(&tmp, path)
    };
    write().is_ok()
}

pub fn load_queue() -> (Option<Saved>, Option<Place>) {
    let read = |p: PathBuf| fs::read(p).ok();
    let queue = read(queue_path()).and_then(|b| serde_json::from_slice(&b).ok());
    let place = read(queue_path().with_file_name("place.json")).and_then(|b| serde_json::from_slice(&b).ok());
    (queue, place)
}

// ---- Last seen tabs, so the app opens with content instead of a spinner ----

fn page_path(tab: &str) -> PathBuf {
    cache_dir("pages").join(tab)
}

/// Rows of a tab as last seen, the token of the page after them, and their age in seconds.
pub fn load_page(tab: &str) -> Option<(Vec<ListRow>, Option<String>, i64)> {
    let (when, rows, next): (i64, Vec<ListRow>, Option<String>) = serde_json::from_slice(&fs::read(page_path(tab)).ok()?).ok()?;
    // A clock set back counts as very old.
    let age = innertube::now_unix_i64() - when;
    Some((rows, next, if age < 0 { i64::MAX } else { age }))
}

pub fn save_page(tab: &str, rows: &[ListRow], next: &Option<String>) {
    let (path, tmp) = (page_path(tab), cache_dir("pages").join("tmp"));
    if rows.is_empty() {
        let _ = fs::remove_file(path);
        return;
    }
    let _ = fs::create_dir_all(cache_dir("pages"));
    if let Ok(json) = serde_json::to_vec(&(innertube::now_unix_i64(), rows, next)) {
        let _ = fs::write(&tmp, json).and_then(|()| fs::rename(&tmp, &path));
    }
}

/// They belong to one profile.
pub fn forget_pages() {
    let _ = fs::remove_dir_all(cache_dir("pages"));
}

pub fn cache_dir(kind: &str) -> PathBuf {
    innertube::cache_path().with_file_name(kind)
}

pub fn offline_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("offline")
}

/// Video ids come from the network and become file names, so accept only the real alphabet.
fn valid_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Complete local copy of a song, if there is one.
pub fn local(id: &str) -> Option<PathBuf> {
    let name = format!("{id}.m4a");
    [offline_dir().join(&name), cache_dir("audio").join(&name)].into_iter().find(|p| valid_id(id) && p.is_file())
}

#[derive(Default)]
struct State {
    file: Option<Arc<File>>,
    have: u64,
    total: Option<u64>,
    done: bool,
    failed: bool,
    /// The finished file is not the one being read so far: YouTube refused the rest of that one.
    replaced: bool,
}

pub struct Fetch {
    pub id: String,
    state: Mutex<State>,
    changed: Condvar,
    cancelled: AtomicBool,
}

impl Fetch {
    /// Begin fetching `id`. Posts `Ev::Playable` once playback can start, then `Ev::Fetched` when
    /// the file is complete, or `Ev::FetchFailed`.
    pub fn start(id: &str) -> Arc<Fetch> {
        let f = Arc::new(Fetch {
            id: id.to_owned(),
            state: Mutex::default(),
            changed: Condvar::new(),
            cancelled: AtomicBool::new(false),
        });
        if let Some(path) = local(id) {
            // Bump the timestamp: eviction is least-recently-played first.
            if let Ok(file) = File::options().append(true).open(&path) {
                let _ = file.set_modified(SystemTime::now());
            }
            lock(&f.state).done = true;
            post(Ev::Playable(f.id.clone()));
            post(Ev::Fetched(f.id.clone()));
            return f;
        }
        let me = f.clone();
        thread::spawn(move || {
            let _awake = crate::player::Awake::new();
            let result = me.run();
            {
                let mut s = lock(&me.state);
                s.done = result.is_ok();
                s.failed = result.is_err();
            }
            me.changed.notify_all();
            if me.cancelled.load(Ordering::Relaxed) {
                return;
            }
            match result {
                Ok(()) => {
                    post(Ev::Playable(me.id.clone()));
                    post(Ev::Fetched(me.id.clone()));
                }
                Err(e) => {
                    crate::jni::log(&format!("fetch {}: {e}", me.id));
                    post(Ev::FetchFailed(me.id.clone()));
                }
            }
            evict(&cache_dir("audio"), AUDIO_CACHE_BYTES);
        });
        f
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }

    pub fn is_done(&self) -> bool {
        lock(&self.state).done
    }

    pub fn is_replaced(&self) -> bool {
        lock(&self.state).replaced
    }

    pub fn size(&self) -> i64 {
        lock(&self.state).total.map_or(-1, |t| t as i64)
    }

    /// Blocking positional read used by the platform's extractor. `-1` means end of stream.
    pub fn read_at(&self, at: u64, out: &mut [u8]) -> i32 {
        let mut s = lock(&self.state);
        loop {
            if self.cancelled.load(Ordering::Relaxed) || s.total.is_some_and(|t| at >= t) {
                return -1;
            }
            if s.have > at {
                break;
            }
            if s.done || s.failed {
                return -1;
            }
            s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        let n = out.len().min((s.have - at) as usize);
        let Some(file) = s.file.clone() else { return -1 };
        drop(s);
        file.read_at(&mut out[..n], at).map_or(-1, |n| n as i32)
    }

    fn run(&self) -> Result<(), String> {
        if !valid_id(&self.id) {
            return Err("bad video id".into());
        }
        let dir = cache_dir("audio");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // Unique per attempt: a cancelled fetch may still be winding down on the same song.
        let unique = self as *const _ as usize;
        let part = dir.join(format!("{}.{unique:x}.part", self.id));
        let whole = dir.join(format!("{}.{unique:x}.whole.part", self.id));
        let result = self.download(&part, &whole).and_then(|()| {
            let from = if self.is_replaced() { &whole } else { &part };
            // Always `.m4a`, although segments are bare AAC: the player looks at the content.
            commit(from, &dir.join(format!("{}.m4a", self.id))).map_err(|e| e.to_string())
        });
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(&whole);
        result
    }

    /// The same song in small pieces, which YouTube serves even when it refuses the direct file.
    fn download_segments(&self, agent: &Client, path: &Path) -> Result<(), String> {
        const MAX_SEGMENT: u64 = 8 * 1024 * 1024;
        let cookie = innertube::load_cookie_header();
        let visitor = visitor(cookie.as_deref());
        let entry = innertube::resolve_segmented(agent, visitor.as_deref(), &self.id, cookie.as_deref())?;
        let list = entry.hls_url.as_deref().unwrap_or_default();
        let mut file = File::create(path).map_err(|e| e.to_string())?;
        let mut data = Vec::new();
        for segment in innertube::fetch_hls_segments(agent, list, &entry.user_agent)? {
            let mut tries = 0;
            loop {
                if self.cancelled.load(Ordering::Relaxed) {
                    return Err("cancelled".into());
                }
                data.clear();
                let got = agent.get(&segment.url).set("User-Agent", &entry.user_agent).call().and_then(|r| {
                    if r.status() != 200 {
                        return Err(format!("segment HTTP {}", r.status()));
                    }
                    r.into_reader().take(MAX_SEGMENT).read_to_end(&mut data).map_err(|e| e.to_string())
                });
                match got {
                    Ok(n) if n > 0 => break,
                    _ if tries < 4 => {
                        tries += 1;
                        thread::sleep(Duration::from_millis(250 << tries));
                    }
                    Ok(_) => return Err("empty segment".into()),
                    Err(e) => return Err(e),
                }
            }
            file.write_all(innertube::strip_id3v2(&data)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn download(&self, part: &Path, whole: &Path) -> Result<(), String> {
        let file = File::options().read(true).write(true).create(true).truncate(true).open(part);
        let file = Arc::new(file.map_err(|e| e.to_string())?);
        lock(&self.state).file = Some(file.clone());
        let agent = innertube::make_agent();
        let (mut have, mut total, mut tries, mut announced) = (0u64, None::<u64>, 0u32, false);
        let mut buf = vec![0u8; 64 * 1024];
        let (mut refused, mut segments_tried) = (false, false);
        while total.is_none_or(|t| have < t) {
            if self.cancelled.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let before = have;
            let attempt = (|| -> Result<(), String> {
                let cookie = innertube::load_cookie_header();
                let mut resolver = lock(&RESOLVER);
                if self.cancelled.load(Ordering::Relaxed) {
                    // Skipped while waiting for its turn: do not delay the song wanted now.
                    return Err("cancelled".into());
                }
                let entry = innertube::resolve_track(&agent, &mut resolver, &self.id, cookie.as_deref())?.entry;
                drop(resolver);
                if total.is_none() {
                    total = entry.content_length;
                }
                let end = total.map_or(have + CHUNK, |t| t.min(have + CHUNK)) - 1;
                let resp = agent
                    .get(&entry.url)
                    .set("User-Agent", &entry.user_agent)
                    .set("Range", &format!("bytes={have}-{end}"))
                    .call()?;
                if resp.status() != 206 {
                    // Expired or rejected link: drop it so the next attempt resolves a fresh one.
                    lock(&RESOLVER).urls.remove(&self.id);
                    refused = resp.status() == 403 && (have > 0 || tries > 0);
                    return Err(format!("HTTP {}", resp.status()));
                }
                if total.is_none() {
                    total = resp.header("Content-Range").and_then(|r| r.rsplit('/').next()?.parse().ok());
                    if total.is_none() {
                        return Err("unknown length".into());
                    }
                }
                lock(&self.state).total = total;
                let mut body = resp.into_reader();
                loop {
                    if self.cancelled.load(Ordering::Relaxed) {
                        return Err("cancelled".into());
                    }
                    let n = body.read(&mut buf).map_err(|e| e.to_string())?;
                    if n == 0 {
                        return Ok(());
                    }
                    file.write_all_at(&buf[..n], have).map_err(|e| e.to_string())?;
                    have += n as u64;
                    lock(&self.state).have = have;
                    self.changed.notify_all();
                    if !announced && have >= START_AFTER {
                        announced = true;
                        post(Ev::Playable(self.id.clone()));
                    }
                }
            })();
            if refused && !segments_tried {
                // Once refused partway, fresh links are usually refused at the same byte.
                segments_tried = true;
                match self.download_segments(&agent, whole) {
                    Ok(()) => {
                        crate::jni::log(&format!("fetch {}: refused at {have}, used segments", self.id));
                        lock(&self.state).replaced = true;
                        return Ok(());
                    }
                    Err(e) => crate::jni::log(&format!("fetch {}: segments: {e}", self.id)),
                }
            }
            if have > before {
                tries = 0;
            } else {
                tries += 1;
                let err = attempt.err().unwrap_or_else(|| "empty response".into());
                if tries >= 5 {
                    return Err(err);
                }
                thread::sleep(Duration::from_millis(250 << tries));
            }
        }
        Ok(())
    }
}

/// Delete the oldest files until `dir` fits in `limit` bytes.
fn evict(dir: &Path, limit: u64) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut size: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if size <= limit {
            break;
        }
        if fs::remove_file(path).is_ok() {
            size -= len;
        }
    }
}

/// Once per process start: clear interrupted downloads and trim artwork.
pub fn tidy() {
    if let Ok(rd) = fs::read_dir(cache_dir("audio")) {
        for p in rd.flatten().map(|e| e.path()) {
            if p.extension().is_some_and(|x| x == "part") {
                let _ = fs::remove_file(p);
            }
        }
    }
    evict(&cache_dir("art"), ART_CACHE_BYTES);
}

// ---- Songs the user chose to keep ----

static OFFLINE: Mutex<()> = Mutex::new(());

pub fn offline_tracks() -> Vec<Track> {
    let _guard = lock(&OFFLINE);
    read_index()
}

/// Rename only once the bytes are on storage, so a power cut cannot leave an empty file behind.
fn commit(tmp: &Path, path: &Path) -> std::io::Result<()> {
    fs::File::open(tmp)?.sync_all()?;
    fs::rename(tmp, path)
}

fn read_index() -> Vec<Track> {
    let raw = fs::read(offline_dir().join("index.json")).unwrap_or_default();
    serde_json::from_slice(&raw).unwrap_or_default()
}

fn write_index(tracks: &[Track]) -> Result<(), String> {
    let (path, tmp) = (offline_dir().join("index.json"), offline_dir().join("index.tmp"));
    let json = serde_json::to_vec(tracks).map_err(|e| e.to_string())?;
    fs::write(&tmp, json).and_then(|()| commit(&tmp, &path)).map_err(|e| e.to_string())
}

pub fn is_offline(id: &str) -> bool {
    valid_id(id) && offline_dir().join(format!("{id}.m4a")).is_file()
}

/// Blocking: fetch if necessary, then move the song out of the evictable cache.
pub fn save_offline(track: &Track) -> Result<(), String> {
    if is_offline(&track.id) {
        return Ok(());
    }
    if local(&track.id).is_none() {
        let f = Fetch::start(&track.id);
        let mut s = lock(&f.state);
        while !s.done && !s.failed {
            s = f.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }
    let src = local(&track.id).ok_or("download failed")?;
    let _guard = lock(&OFFLINE);
    fs::create_dir_all(offline_dir()).map_err(|e| e.to_string())?;
    fs::rename(src, offline_dir().join(format!("{}.m4a", track.id))).map_err(|e| e.to_string())?;
    let mut index = read_index();
    index.retain(|t| t.id != track.id);
    index.insert(0, track.clone());
    write_index(&index)
}

pub fn remove_offline(id: &str) {
    if !valid_id(id) {
        return;
    }
    let _guard = lock(&OFFLINE);
    let _ = fs::remove_file(offline_dir().join(format!("{id}.m4a")));
    let mut index = read_index();
    index.retain(|t| t.id != id);
    let _ = write_index(&index);
}
