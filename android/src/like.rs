//! Likes of the signed-in profile. The state of a song is only asked for when the player shows it.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::thread;

use crate::fetch::{self, lock};
use crate::jni::Env;
use crate::r::string;
use crate::{innertube, post, session, text, toast, Ev};

#[derive(Default)]
struct Likes {
    /// As shown to the user, which may be ahead of YouTube.
    songs: HashMap<String, bool>,
    /// Songs with a request under way.
    busy: HashSet<String>,
    /// Changes with the profile, so late answers for another one are ignored.
    profile: u64,
}

static LIKES: LazyLock<Mutex<Likes>> = LazyLock::new(Mutex::default);

pub fn get(id: &str) -> Option<bool> {
    lock(&LIKES).songs.get(id).copied()
}

/// Another profile is in use, or none.
pub fn forget() {
    let mut l = lock(&LIKES);
    *l = Likes { profile: l.profile + 1, ..Likes::default() };
}

/// Find out whether a song is liked, unless that is known already.
pub fn ask(id: &str) {
    let mut l = lock(&LIKES);
    if l.songs.contains_key(id) || !l.busy.insert(id.to_owned()) {
        return;
    }
    let (id, profile) = (id.to_owned(), l.profile);
    thread::spawn(move || {
        let cookie = session::cookie();
        let visitor = fetch::visitor(cookie.as_deref());
        let agent = innertube::make_agent();
        let result = innertube::fetch_liked(&agent, &id, visitor.as_deref(), cookie.as_deref());
        post(Ev::LikeKnown(profile, id, result));
    });
}

pub fn known(profile: u64, id: String, result: Result<bool, String>) {
    let mut l = lock(&LIKES);
    if profile != l.profile {
        return;
    }
    // Changed by the user in the meantime: that request is under way, or starts now.
    if let Some(&want) = l.songs.get(&id) {
        return send(profile, id, want);
    }
    l.busy.remove(&id);
    match result {
        Ok(liked) => drop(l.songs.insert(id, liked)),
        Err(e) => crate::jni::log(&format!("like state: {e}")),
    }
}

/// Shown at once and sent in the background, one request per song at a time.
pub fn toggle(id: &str) {
    let mut l = lock(&LIKES);
    let want = !l.songs.get(id).copied().unwrap_or(false);
    l.songs.insert(id.to_owned(), want);
    if l.busy.insert(id.to_owned()) {
        send(l.profile, id.to_owned(), want);
    }
}

fn send(profile: u64, id: String, want: bool) {
    thread::spawn(move || {
        let _awake = crate::player::Awake::new(); // May come from the lock screen.
        let result = session::cookie().ok_or_else(|| "signed out".to_owned()).and_then(|cookie| {
            let visitor = fetch::visitor(Some(&cookie));
            innertube::set_liked(&innertube::make_agent(), &id, want, visitor.as_deref(), &cookie)
        });
        post(Ev::LikeSent(profile, id, want, result));
    });
}

/// Returns whether YouTube now has a different set of liked songs.
pub fn sent(env: Env, profile: u64, id: String, sent: bool, result: Result<(), String>) -> bool {
    let mut l = lock(&LIKES);
    if profile != l.profile {
        return false;
    }
    let ok = result.is_ok();
    if let Err(e) = result {
        crate::jni::log(&format!("like: {e}"));
        if session::refused(&e) {
            session::suspicious();
        }
        l.songs.insert(id.clone(), !sent);
        toast(env, &text(env, string::LIKE_FAILED));
    } else if let Some(&want) = l.songs.get(&id).filter(|w| **w != sent) {
        send(profile, id, want); // Tapped again while the request was under way.
        return true;
    }
    l.busy.remove(&id);
    ok
}
