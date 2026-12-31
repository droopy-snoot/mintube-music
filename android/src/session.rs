//! Keeps the sign-in alive. Google expects its short-lived cookies to be renewed now and then; a
//! browser does it with a background timer, we do it when the app is opened and enough time passed.

use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::Duration;
use std::{fs, thread};

use crate::auth::{self, AuthStatus, RotateResult};
use crate::fetch::{self, lock};
use crate::innertube::{self, CLIENTS};
use crate::{post, Ev};

const REFRESH_SECS: i64 = 30 * 60;
/// A page that fails right after a good check has another problem; do not go round in circles.
const RECHECK_SECS: i64 = 2 * 60;

pub enum Health {
    SignedIn(Option<String>),
    /// YouTube answered that this session is over.
    Rejected,
    /// No connection or no clear answer.
    Unknown,
}

static BUSY: Mutex<bool> = Mutex::new(false);
static DONE: Condvar = Condvar::new();

/// Session cookie for a request. Waits for a renewal in progress, because answers to requests made
/// with the old cookie would overwrite the new one.
pub fn cookie() -> Option<String> {
    let busy = lock(&BUSY);
    drop(DONE.wait_timeout_while(busy, Duration::from_secs(8), |b| *b));
    innertube::load_cookie_header()
}

fn stamp() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("session-checked")
}

fn age() -> i64 {
    let last = fs::read_to_string(stamp()).ok().and_then(|s| s.parse::<i64>().ok());
    match last.map(|t| innertube::now_unix_i64() - t) {
        Some(age) if age >= 0 => age,
        _ => i64::MAX,
    }
}

/// The app came to the front.
pub fn opened() {
    if age() > REFRESH_SECS {
        check(false);
    }
}

/// The library came back empty or refused.
pub fn suspicious() {
    if age() > RECHECK_SECS {
        check(false);
    }
}

/// Renew and verify the session on another thread, then post `Ev::Session`.
pub fn check(announce: bool) {
    if innertube::load_cookie_header().is_none() || std::mem::replace(&mut *lock(&BUSY), true) {
        return;
    }
    thread::spawn(move || {
        let health = run();
        match health {
            Health::SignedIn(_) => drop(fs::write(stamp(), innertube::now_unix_i64().to_string())),
            _ => drop(fs::remove_file(stamp())),
        }
        *lock(&BUSY) = false;
        DONE.notify_all();
        post(Ev::Session(health, announce));
    });
}

fn run() -> Health {
    let Some(mut cookie) = innertube::load_cookie_header() else { return Health::Unknown };
    let agent = innertube::make_agent();
    let web = CLIENTS[3];
    if let RotateResult::Updated { cookie: fresh, .. } =
        auth::rotate_cookies(&agent, &cookie, web.user_agent, false)
    {
        cookie = fresh;
    }
    let visitor = fetch::visitor(Some(&cookie));
    let (status, _) = auth::check_auth_status(
        &agent,
        Some(&cookie),
        visitor.as_deref(),
        web.user_agent,
        web.client_id,
        web.version,
    );
    match status {
        AuthStatus::SignedIn { account_name, .. } => Health::SignedIn(account_name),
        AuthStatus::Expired { reason } => {
            crate::jni::log(&format!("session: {reason}"));
            // The engine also reports network trouble as expired.
            let refused = reason.starts_with("session rejected") || refused(&reason);
            if refused { Health::Rejected } else { Health::Unknown }
        }
        AuthStatus::Guest => Health::Unknown,
    }
}

pub fn refused(error: &str) -> bool {
    error == "HTTP 401" || error == "HTTP 403"
}
