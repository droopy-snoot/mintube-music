//! Artwork: a few lazy worker threads, a small in-memory cache and an on-disk one. The newest request
//! is served first, so covers on screen win over ones already scrolled past.

use std::collections::HashMap;
use std::fmt::Write;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, Once};
use std::thread;

use sha1::{Digest, Sha1};

use crate::fetch::{cache_dir, lock};
use crate::jni::{Env, Global};
use crate::{innertube, post, Ev};

/// Bitmap memory to hold on to: a screenful or two of rows plus a couple of full-size covers.
const KEEP_BYTES: i32 = 8 * 1024 * 1024;
const BACKLOG: usize = 24;
/// One slow server must not hold up every cover, and a parallel burst lets the radio rest sooner.
const WORKERS: usize = 3;
const TIMEOUT_MS: i32 = 5000;

struct Art {
    cache: Vec<(String, Arc<Global>, i32)>, // most recently used last
    failed: HashMap<String, u8>,
    wanted: Vec<String>,
    loading: Vec<String>,
}

static ART: Mutex<Option<Art>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();
static WORKER: Once = Once::new();

/// Artwork address at roughly `px` pixels.
pub fn url(id: &str, thumb: Option<&str>, px: u32) -> String {
    match thumb {
        Some(u) if u.contains("googleusercontent.com") || u.contains("ggpht.com") => {
            format!("{}=w{px}-h{px}-l90-rj", u.split('=').next().unwrap_or(u))
        }
        // Video stills default to 1280x720: 3.6 MB decoded, for a cover the size of a fingertip.
        Some(u) if px <= 320 && u.contains("://i.ytimg.com/vi/") => {
            format!("{}/mqdefault.jpg", u.rsplit_once('/').map_or(u, |s| s.0))
        }
        Some(u) => u.to_owned(),
        None if id.len() == 11 => format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"),
        None => String::new(),
    }
}

/// Cached bitmap, or `None` while it loads (`Ev::Art` follows).
pub fn get(url: &str) -> Option<Arc<Global>> {
    if url.is_empty() {
        return None;
    }
    let mut guard = lock(&ART);
    let art = guard.get_or_insert_with(|| Art { cache: vec![], failed: HashMap::new(), wanted: vec![], loading: vec![] });
    if let Some(i) = art.cache.iter().position(|c| c.0 == url) {
        let hit = art.cache.remove(i);
        let bitmap = hit.1.clone();
        art.cache.push(hit);
        return Some(bitmap);
    }
    if art.failed.get(url).is_some_and(|n| *n >= 2) {
        return None;
    }
    if art.loading.iter().any(|u| u == url) {
        return None;
    }
    art.wanted.retain(|u| u != url);
    art.wanted.push(url.to_owned());
    if art.wanted.len() > BACKLOG {
        art.wanted.remove(0);
    }
    WORKER.call_once(|| {
        for _ in 0..WORKERS {
            thread::spawn(worker);
        }
    });
    WAKE.notify_one();
    None
}

/// Free the bitmaps when nobody is looking at them.
pub fn trim() {
    if let Some(a) = lock(&ART).as_mut() {
        a.cache.clear();
        a.failed.clear();
    }
    extern "C" {
        fn mallopt(param: i32, value: i32) -> i32;
    }
    const M_PURGE: i32 = -101;
    // SAFETY: plain libc call; versions that do not know the option just return 0.
    unsafe { mallopt(M_PURGE, 0) };
}

fn worker() {
    let env = Env::get();
    loop {
        let url = {
            let mut guard = lock(&ART);
            loop {
                if let Some(a) = guard.as_mut() {
                    if let Some(u) = a.wanted.pop() {
                        a.loading.push(u.clone());
                        break u;
                    }
                }
                guard = WAKE.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
        };
        let bitmap = env.frame(|| {
            let data = load(&url)?;
            let bmp = call_static!(
                env,
                "android/graphics/BitmapFactory.decodeByteArray([BII)Landroid/graphics/Bitmap;",
                env.bytes(&data),
                0,
                data.len() as i32
            )
            .obj();
            if bmp.is_null() {
                // Cut short by a crash or power loss; the retry downloads it again.
                let _ = fs::remove_file(path(&url));
            }
            (!bmp.is_null()).then(|| {
                let size = call!(env, bmp, "android/graphics/Bitmap.getAllocationByteCount()I").int();
                (Arc::new(env.global(bmp)), size)
            })
        });
        let mut guard = lock(&ART);
        let Some(art) = guard.as_mut() else { continue };
        art.loading.retain(|u| *u != url);
        match bitmap {
            Some((b, size)) => {
                art.cache.push((url.clone(), b, size));
                let mut total: i32 = art.cache.iter().map(|c| c.2).sum();
                while total > KEEP_BYTES && art.cache.len() > 1 {
                    total -= art.cache.remove(0).2;
                }
                drop(guard);
                post(Ev::Art(url));
            }
            None => {
                let tries = art.failed.entry(url.clone()).or_default();
                *tries += 1;
                if *tries < 2 {
                    // Once more, after everything else that is waiting.
                    art.wanted.insert(0, url);
                }
            }
        }
    }
}

fn path(url: &str) -> PathBuf {
    let mut name = String::with_capacity(40);
    for b in Sha1::digest(url) {
        let _ = write!(name, "{b:02x}");
    }
    cache_dir("art").join(name)
}

fn load(url: &str) -> Option<Vec<u8>> {
    let path = path(url);
    if let Ok(data) = fs::read(&path) {
        return Some(data);
    }
    let resp = innertube::make_agent().get(url).timeout(TIMEOUT_MS).call().ok()?;
    if resp.status() != 200 {
        return None;
    }
    let mut data = Vec::new();
    resp.into_reader().take(2 * 1024 * 1024).read_to_end(&mut data).ok()?;
    let _ = fs::create_dir_all(cache_dir("art"));
    let tmp = path.with_extension("tmp");
    let _ = fs::write(&tmp, &data).and_then(|()| fs::rename(&tmp, &path));
    Some(data)
}
