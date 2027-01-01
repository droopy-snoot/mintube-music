//! Playback on the platform's own `MediaPlayer`: decoding and mixing run in the system media
//! process (on the audio DSP where the device supports offload), not here. The next song is fetched
//! right after the current one while the radio is still up, then handed to the system in advance,
//! which makes transitions gapless and lets this process sleep through them.
//!
//! There are no polling timers and no permanently held wake lock.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::classes::PACKAGE;
use crate::fetch::{self, Fetch};
use crate::innertube::Track;
use crate::jni::{Env, Global, Obj};
use crate::r::{drawable, string};
use crate::ui::clock;
use crate::{art, cancel, context, later, like, text, toast, Timer};

const IDLE_MS: i64 = 10 * 60 * 1000;
const NOTIFICATION: i32 = 1;
const CHANNEL: &str = "playback";
pub const HERO_PX: u32 = 720;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Toggle,
    Play,
    Pause,
    Stop,
    Next,
    Prev,
    Seek(i64),
    /// Like the current song, or take it back.
    Like,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    Off,
    All,
    One,
}

/// What is needed to continue after the system closed the app.
#[derive(Serialize, Deserialize)]
pub struct Saved {
    queue: Vec<Track>,
    original: Option<Vec<Track>>,
    pos: usize,
    at: i64,
    repeat: Repeat,
}

/// `Saved` without copying the songs.
#[derive(Serialize)]
struct Saving<'a> {
    queue: &'a [Track],
    original: &'a Option<Vec<Track>>,
    pos: usize,
    at: i64,
    repeat: Repeat,
}

/// Newer place in the saved queue with this fingerprint.
#[derive(Serialize, Deserialize)]
pub struct Place {
    queue: u64,
    pos: usize,
    at: i64,
    repeat: Repeat,
}

fn fingerprint(queue: &[Track], original: &Option<Vec<Track>>) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    for list in [Some(queue), original.as_deref()] {
        list.map_or(0, <[Track]>::len).hash(&mut h);
        list.into_iter().flatten().for_each(|t| (&t.id, &t.duration).hash(&mut h));
    }
    h.finish()
}

/// When the music stops by itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sleep {
    /// Milliseconds since the phone started, counting deep sleep.
    At(i64),
    SongEnd,
}

/// Keeps the CPU up, with a hard timeout, only while a song is being fetched or started.
pub struct Awake;
static AWAKE: Mutex<(u32, Option<Global>)> = Mutex::new((0, None));

impl Awake {
    pub fn new() -> Self {
        let env = Env::get();
        let mut a = fetch::lock(&AWAKE);
        a.0 += 1;
        env.frame(|| {
            let lock = a.1.get_or_insert_with(|| {
                let pm = call!(
                    env,
                    context(),
                    "android/content/Context.getSystemService(Ljava/lang/String;)Ljava/lang/Object;",
                    env.str("power")
                );
                let l = call!(
                    env,
                    pm.obj(),
                    "android/os/PowerManager.newWakeLock(ILjava/lang/String;)Landroid/os/PowerManager$WakeLock;",
                    1,
                    env.str("mintube:fetch")
                );
                call!(env, l.obj(), "android/os/PowerManager$WakeLock.setReferenceCounted(Z)V", false);
                env.global(l.obj())
            });
            call!(env, &*lock, "android/os/PowerManager$WakeLock.acquire(J)V", 120_000i64);
        });
        Awake
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        let mut a = fetch::lock(&AWAKE);
        a.0 -= 1;
        if let (0, Some(lock)) = (a.0, &a.1) {
            call!(Env::get(), lock, "android/os/PowerManager$WakeLock.release()V");
        }
    }
}

/// One song loaded (or loading) into a `MediaPlayer`.
struct Deck {
    pos: usize,
    fetch: Arc<Fetch>,
    serial: i32,
    mp: Option<Global>,
    prepared: bool,
    /// The download died; only the part already on disk can play.
    broken: bool,
    /// Reading a file that is still being downloaded.
    partial: bool,
    /// The complete file being prepared, to take over from a partial one that was refused.
    whole: Option<Box<Deck>>,
}

impl Deck {
    fn new(pos: usize, fetch: Arc<Fetch>, serial: i32) -> Deck {
        Deck { pos, fetch, serial, mp: None, prepared: false, broken: false, partial: false, whole: None }
    }
}

impl Drop for Deck {
    fn drop(&mut self) {
        // Unblocks a pending read first, otherwise `release` could wait for the network.
        self.fetch.cancel();
        if let Some(mp) = &self.mp {
            call!(Env::get(), mp, "android/media/MediaPlayer.release()V");
        }
    }
}

pub struct Player {
    pub queue: Vec<Track>,
    /// Order before shuffling.
    original: Option<Vec<Track>>,
    pub pos: usize,
    pub repeat: Repeat,
    cur: Option<Deck>,
    next: Option<Deck>,
    serial: i32,
    /// The user wants sound; may still be loading.
    pub want: bool,
    resume_focus: bool,
    resume_at: i64,
    failures: u32,
    retried: Option<String>,
    starting: Option<Awake>,
    session: Option<Global>,
    focus: Option<Global>,
    noisy: Option<Global>,
    service: Option<Global>,
    foreground: bool,
    pub dirty: bool,
    /// Changes whenever another list starts playing.
    pub list: u64,
    /// Fingerprint of the queue on disk.
    saved: Option<u64>,
    sleep: Option<Sleep>,
    alarm: Option<Global>,
}

impl Player {
    pub const fn new() -> Self {
        Player {
            queue: Vec::new(),
            original: None,
            pos: 0,
            repeat: Repeat::Off,
            cur: None,
            next: None,
            serial: 0,
            want: false,
            resume_focus: false,
            resume_at: 0,
            failures: 0,
            retried: None,
            starting: None,
            session: None,
            focus: None,
            noisy: None,
            service: None,
            foreground: false,
            dirty: false,
            list: 0,
            saved: None,
            sleep: None,
            alarm: None,
        }
    }

    pub fn track(&self) -> Option<&Track> {
        self.queue.get(self.pos)
    }

    pub fn shuffled(&self) -> bool {
        self.original.is_some()
    }

    fn ready(&self) -> Option<&Global> {
        self.cur.as_ref().filter(|d| d.prepared)?.mp.as_ref()
    }

    pub fn is_sounding(&self) -> bool {
        self.want && self.ready().is_some()
    }

    pub fn position(&self, env: Env) -> i64 {
        match self.ready() {
            Some(mp) => call!(env, mp, "android/media/MediaPlayer.getCurrentPosition()I").int() as i64,
            None => self.resume_at,
        }
    }

    pub fn duration(&self, env: Env) -> i64 {
        let real = self.ready().map_or(0, |mp| call!(env, mp, "android/media/MediaPlayer.getDuration()I").int());
        if real > 0 {
            return real as i64;
        }
        let listed = self.track().map_or("", |t| &t.duration);
        listed.split(':').try_fold(0i64, |acc, p| Some(acc * 60 + p.parse::<i64>().ok()?)).unwrap_or(0) * 1000
    }

    // ---- Surviving the process ----

    /// Remember the queue and position. Called on real changes and when the app is left, so a
    /// song playing with the screen off costs one small write.
    pub fn save(&mut self, env: Env) {
        if self.queue.is_empty() {
            return;
        }
        let (at, dur) = (self.position(env), self.duration(env));
        let track = &mut self.queue[self.pos];
        if track.duration.is_empty() && dur > 0 {
            track.duration = clock(dur); // Suggestions come without one.
        }
        let (pos, repeat) = (self.pos, self.repeat);
        let print = fingerprint(&self.queue, &self.original);
        if self.saved != Some(print) {
            let all = Saving { queue: &self.queue, original: &self.original, pos, at, repeat };
            self.saved = fetch::save_queue(&all).then_some(print);
        }
        fetch::save_place(&Place { queue: print, pos, at, repeat });
    }

    /// Bring back the last queue, paused. Nothing is fetched until the user presses play.
    pub fn restore(&mut self) {
        if !self.queue.is_empty() {
            return;
        }
        let (Some(mut s), place) = fetch::load_queue() else { return };
        let print = fingerprint(&s.queue, &s.original);
        if let Some(p) = place.filter(|p| p.queue == print) {
            (s.pos, s.at, s.repeat) = (p.pos, p.at, p.repeat);
        }
        if s.pos >= s.queue.len() {
            return;
        }
        self.saved = Some(print);
        self.queue = s.queue;
        self.original = s.original;
        self.pos = s.pos;
        self.resume_at = s.at.max(0);
        self.repeat = s.repeat;
        self.dirty = true;
    }

    /// Songs loaded now, whose files are needed.
    pub fn loaded(&self) -> Vec<String> {
        [&self.cur, &self.next].into_iter().flatten().map(|d| d.fetch.id.clone()).collect()
    }

    // ---- Queue ----

    pub fn play_list(&mut self, env: Env, tracks: Vec<Track>, at: usize) {
        self.list += 1;
        self.queue = tracks;
        self.original = None;
        self.failures = 0;
        self.play_at(env, at);
    }

    /// Append songs that are not queued yet.
    pub fn extend(&mut self, env: Env, tracks: Vec<Track>) {
        let mut known: HashSet<String> = self.queue.iter().map(|t| t.id.clone()).collect();
        for t in tracks {
            if known.insert(t.id.clone()) {
                if let Some(o) = &mut self.original {
                    o.push(t.clone());
                }
                self.queue.push(t);
            }
        }
        if self.original.is_some() {
            self.mix();
        }
        self.queue_changed(env);
    }

    pub fn insert_next(&mut self, env: Env, track: Track) {
        if self.queue.is_empty() {
            return self.play_list(env, vec![track], 0);
        }
        if let Some(o) = &mut self.original {
            o.push(track.clone());
        }
        self.queue.insert(self.pos + 1, track);
        self.queue_changed(env);
    }

    pub fn push(&mut self, env: Env, track: Track) {
        if self.queue.is_empty() {
            return self.play_list(env, vec![track], 0);
        }
        if let Some(o) = &mut self.original {
            o.push(track.clone());
        }
        self.queue.push(track);
        self.queue_changed(env);
    }

    pub fn remove(&mut self, env: Env, at: usize) {
        if at == self.pos || at >= self.queue.len() {
            return;
        }
        let gone = self.queue.remove(at);
        if let Some(o) = &mut self.original {
            if let Some(i) = o.iter().position(|t| t.id == gone.id) {
                o.remove(i);
            }
        }
        if at < self.pos {
            self.pos -= 1;
            if let Some(c) = &mut self.cur {
                c.pos -= 1;
            }
        }
        self.queue_changed(env);
    }

    pub fn toggle_shuffle(&mut self, env: Env) {
        if let Some(original) = self.original.take() {
            let id = self.track().map(|t| t.id.clone());
            self.pos = original.iter().position(|t| Some(&t.id) == id.as_ref()).unwrap_or(0);
            self.queue = original;
            if let Some(c) = &mut self.cur {
                c.pos = self.pos;
            }
        } else if !self.queue.is_empty() {
            self.original = Some(self.queue.clone());
            self.queue.swap(0, self.pos);
            self.pos = 0;
            self.mix();
            if let Some(c) = &mut self.cur {
                c.pos = 0;
            }
        }
        self.queue_changed(env);
    }

    /// Put the songs still to come in random order.
    fn mix(&mut self) {
        let ahead = &mut self.queue[self.pos + 1..];
        for i in (1..ahead.len()).rev() {
            ahead.swap(i, random(i + 1));
        }
    }

    pub fn cycle_repeat(&mut self, env: Env) {
        self.repeat = match self.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
        self.queue_changed(env);
    }

    fn after(&self, manual: bool) -> Option<usize> {
        if self.repeat == Repeat::One && !manual {
            return Some(self.pos);
        }
        match self.pos + 1 {
            n if n < self.queue.len() => Some(n),
            _ if self.repeat != Repeat::Off && !self.queue.is_empty() => Some(0),
            _ => None,
        }
    }

    /// The song to have ready: none if the music stops after this one.
    fn upcoming(&self) -> Option<usize> {
        if self.sleep == Some(Sleep::SongEnd) { None } else { self.after(false) }
    }

    /// Re-check that the preloaded song is still the right one.
    fn queue_changed(&mut self, env: Env) {
        self.dirty = true;
        let after = self.upcoming();
        let expected = after.map(|i| self.queue[i].id.clone());
        if let Some(n) = &mut self.next {
            if Some(&n.fetch.id) == expected.as_ref() {
                n.pos = after.unwrap_or(0);
                return;
            }
            if let Some(mp) = self.ready() {
                let none: Obj = std::ptr::null_mut();
                call!(env, mp, "android/media/MediaPlayer.setNextMediaPlayer(Landroid/media/MediaPlayer;)V", none);
            }
            self.next = None;
        }
        self.preload();
    }

    // ---- Transport ----

    pub fn play_at(&mut self, env: Env, at: usize) {
        let Some(track) = self.queue.get(at) else { return };
        let id = track.id.clone();
        self.starting = Some(Awake::new());
        self.next = None;
        self.cur = None;
        self.pos = at;
        self.resume_at = 0;
        self.serial += 1;
        self.cur = Some(Deck::new(at, Fetch::start(&id), self.serial));
        self.want = self.gain_focus(env);
        self.watch_noisy(env, self.want);
        cancel(Timer::Idle);
        self.enter_foreground(env);
        self.dirty = true;
    }

    pub fn command(&mut self, env: Env, cmd: Cmd) {
        match cmd {
            Cmd::Toggle if self.want => self.pause(env),
            Cmd::Toggle | Cmd::Play => self.resume(env),
            Cmd::Pause => {
                self.resume_focus = false;
                self.pause(env)
            }
            Cmd::Stop => self.shut_down(env),
            Cmd::Next => {
                if let Some(n) = self.after(true) {
                    self.failures = 0;
                    self.play_at(env, n);
                }
            }
            Cmd::Prev => {
                if self.pos == 0 || self.position(env) > 3000 {
                    self.seek(env, 0);
                } else {
                    self.play_at(env, self.pos - 1);
                }
            }
            Cmd::Seek(ms) => self.seek(env, ms),
            Cmd::Like => {
                if let (Some(t), Some(_)) = (self.track(), like_button(self)) {
                    like::toggle(&t.id);
                    self.dirty = true;
                }
            }
        }
    }

    fn resume(&mut self, env: Env) {
        if self.queue.is_empty() || !self.gain_focus(env) {
            return;
        }
        if self.cur.as_ref().is_none_or(|d| d.broken) {
            let at = self.position(env);
            self.play_at(env, self.pos);
            self.resume_at = at;
            return;
        }
        self.want = true;
        self.dirty = true;
        cancel(Timer::Idle);
        self.enter_foreground(env);
        self.watch_noisy(env, true);
        if let Some(mp) = self.ready() {
            call!(env, mp, "android/media/MediaPlayer.start()V");
        }
    }

    fn pause(&mut self, env: Env) {
        if !self.want {
            return;
        }
        self.want = false;
        self.dirty = true;
        self.starting = None;
        if let Some(mp) = self.ready() {
            call!(env, mp, "android/media/MediaPlayer.pause()V");
        }
        self.watch_noisy(env, false);
        later(Timer::Idle, IDLE_MS);
    }

    fn seek(&mut self, env: Env, ms: i64) {
        let ms = ms.max(0);
        match self.ready() {
            Some(mp) => {
                call!(env, mp, "android/media/MediaPlayer.seekTo(JI)V", ms, 0);
            }
            None => self.resume_at = ms,
        }
        self.dirty = true;
    }

    /// Paused for a long time, dismissed, or nothing left: give everything back to the system.
    pub fn shut_down(&mut self, env: Env) {
        self.resume_at = self.position(env);
        self.want = false;
        self.resume_focus = false;
        self.next = None;
        self.cur = None;
        self.starting = None;
        self.dirty = true;
        if self.sleep.is_some() {
            self.set_sleep(env, None);
        }
        cancel(Timer::Idle);
        self.watch_noisy(env, false);
        if let Some(f) = self.focus.take() {
            call!(
                env,
                audio_manager(env),
                "android/media/AudioManager.abandonAudioFocusRequest(Landroid/media/AudioFocusRequest;)I",
                &f
            );
        }
        if let Some(s) = self.session.take() {
            call!(env, &s, "android/media/session/MediaSession.release()V");
        }
        if let Some(svc) = self.service.take() {
            call!(env, &svc, "android/app/Service.stopForeground(I)V", 1);
            call!(env, &svc, "android/app/Service.stopSelf()V");
        }
        self.foreground = false;
    }

    // ---- Sleep timer ----

    pub fn sleeping(&self) -> Option<Sleep> {
        self.sleep
    }

    /// Whole minutes until the music stops, rounded up.
    pub fn sleep_minutes(&self, env: Env) -> Option<i64> {
        match self.sleep {
            Some(Sleep::At(at)) => Some(((at - uptime(env)).max(0) + 59_999) / 60_000),
            _ => None,
        }
    }

    pub fn sleep_in(&mut self, env: Env, minutes: i64) {
        self.set_sleep(env, Some(Sleep::At(uptime(env) + minutes * 60_000)));
    }

    pub fn set_sleep(&mut self, env: Env, sleep: Option<Sleep>) {
        let none: Obj = std::ptr::null_mut();
        let alarms = system_service(env, "alarm");
        if let Some(old) = self.alarm.take() {
            call!(env, alarms, "android/app/AlarmManager.cancel(Landroid/app/AlarmManager$OnAlarmListener;)V", &old);
        }
        cancel(Timer::Sleep);
        // Two clocks, as either can be late: the timer stands still while the processor sleeps, and
        // the system holds alarms back once the phone has lain still for long. An alarm with a
        // listener instead of an intent needs no permission.
        if let Some(Sleep::At(at)) = sleep {
            later(Timer::Sleep, at - uptime(env));
            let on = env.own("On", 0);
            const ELAPSED_REALTIME_WAKEUP: i32 = 2;
            call!(
                env,
                alarms,
                "android/app/AlarmManager.setExact(IJLjava/lang/String;Landroid/app/AlarmManager$OnAlarmListener;Landroid/os/Handler;)V",
                ELAPSED_REALTIME_WAKEUP,
                at,
                env.str("mintube:sleep"),
                on,
                none
            );
            self.alarm = Some(env.global(on));
        }
        self.sleep = sleep;
        self.queue_changed(env);
    }

    fn sleep_is_due(&self, env: Env) -> bool {
        matches!(self.sleep, Some(Sleep::At(at)) if uptime(env) >= at)
    }

    pub fn on_sleep(&mut self, env: Env) {
        if self.sleep_is_due(env) {
            self.set_sleep(env, None);
            self.resume_focus = false; // Nor start again after a call.
            self.pause(env);
        }
    }

    // ---- Loading ----

    /// Fetch the following song. Only runs once the current one is fully on disk.
    fn preload(&mut self) {
        if self.next.is_some() || !self.cur.as_ref().is_some_and(|c| c.fetch.is_done()) {
            return;
        }
        let Some(pos) = self.upcoming() else { return };
        self.serial += 1;
        self.next = Some(Deck::new(pos, Fetch::start(&self.queue[pos].id), self.serial));
    }

    pub fn on_playable(&mut self, env: Env, id: &str) {
        if let Some(d) = self.cur.as_mut().filter(|d| d.fetch.id == id) {
            open(env, d);
        }
    }

    pub fn on_fetched(&mut self, env: Env, id: &str) {
        if let Some(d) = self.cur.as_mut().filter(|d| d.fetch.id == id) {
            if d.partial && d.whole.is_none() && d.fetch.is_replaced() {
                self.serial += 1;
                let mut whole = Deck::new(d.pos, Fetch::start(id), self.serial);
                open(env, &mut whole);
                d.whole = Some(Box::new(whole));
            }
        }
        if let Some(d) = self.next.as_mut().filter(|d| d.fetch.id == id && d.fetch.is_done()) {
            open(env, d);
        }
        self.preload();
    }

    pub fn on_fetch_failed(&mut self, env: Env, id: &str) {
        if self.next.as_ref().is_some_and(|d| d.fetch.id == id) {
            // Tried again when its turn comes.
            self.next = None;
        }
        match self.cur.as_mut().filter(|d| d.fetch.id == id) {
            Some(d) if d.mp.is_some() => d.broken = true,
            Some(_) => self.fail(env),
            None => {}
        }
    }

    pub fn on_prepared(&mut self, env: Env, serial: i32) {
        if self.cur.as_ref().and_then(|d| d.whole.as_ref()).is_some_and(|w| w.serial == serial) {
            // Continue from the same place; replacing the deck releases the partial one.
            self.resume_at = self.position(env);
            self.cur = self.cur.as_mut().and_then(|d| d.whole.take()).map(|w| *w);
        }
        if let Some(d) = self.next.as_mut().filter(|d| d.serial == serial) {
            d.prepared = true;
        }
        if let Some(d) = self.cur.as_mut().filter(|d| d.serial == serial) {
            d.prepared = true;
            self.failures = 0;
            self.dirty = true;
            let at = std::mem::take(&mut self.resume_at);
            if at > 0 {
                self.seek(env, at);
            }
            if let (true, Some(mp)) = (self.want, self.ready()) {
                call!(env, mp, "android/media/MediaPlayer.start()V");
            }
            self.starting = None;
        }
        if let (Some(mp), Some(next)) = (self.ready(), self.next.as_ref().filter(|d| d.prepared)) {
            call!(
                env,
                mp,
                "android/media/MediaPlayer.setNextMediaPlayer(Landroid/media/MediaPlayer;)V",
                next.mp.as_ref().unwrap()
            );
        }
    }

    pub fn on_completed(&mut self, env: Env, serial: i32) {
        let Some(cur) = self.cur.as_ref().filter(|d| d.serial == serial) else { return };
        if cur.whole.is_some() {
            return; // The complete file is about to take over.
        }
        self.dirty = true;
        if cur.broken {
            toast(env, &text(env, string::LOAD_FAILED));
            return self.pause(env);
        }
        if self.sleep == Some(Sleep::SongEnd) {
            let next = self.after(true);
            self.pause(env);
            match next {
                // Play continues with the following song.
                Some(n) => {
                    self.next = None;
                    self.cur = None;
                    self.pos = n;
                    self.resume_at = 0;
                }
                None => self.seek(env, 0),
            }
            return self.set_sleep(env, None);
        }
        if self.next.as_ref().is_some_and(|d| d.prepared) {
            let next = self.next.take().unwrap();
            self.pos = next.pos;
            self.cur = Some(next);
            if let Some(mp) = self.ready() {
                // Normally already playing: the system switched over by itself.
                if self.want && !call!(env, mp, "android/media/MediaPlayer.isPlaying()Z").bool() {
                    call!(env, mp, "android/media/MediaPlayer.start()V");
                }
            }
            self.preload();
        } else if let Some(n) = self.after(false) {
            self.play_at(env, n);
        } else {
            self.pause(env);
            self.seek(env, 0);
        }
        // In case both clocks are late.
        self.on_sleep(env);
    }

    pub fn on_error(&mut self, env: Env, serial: i32) {
        if self.next.as_ref().is_some_and(|d| d.serial == serial) {
            self.next = None;
            return;
        }
        let Some(id) = self.cur.as_ref().filter(|d| d.serial == serial).map(|d| d.fetch.id.clone()) else {
            return;
        };
        // A damaged cache entry is the likely cause: throw it away and try once more.
        if self.retried.as_ref() != Some(&id) && !fetch::is_offline(&id) {
            if let Some(p) = fetch::local(&id) {
                let _ = std::fs::remove_file(p);
            }
            self.retried = Some(id);
            return self.play_at(env, self.pos);
        }
        self.fail(env);
    }

    fn fail(&mut self, env: Env) {
        let title = self.track().map_or(String::new(), |t| t.title.clone());
        toast(env, &text(env, string::TRACK_FAILED).replace("%s", &title));
        self.failures += 1;
        self.cur = None;
        self.dirty = true;
        match self.after(true) {
            Some(n) if self.failures < 3 && self.want => self.play_at(env, n),
            _ => self.pause(env),
        }
    }

    // ---- System integration ----

    fn gain_focus(&mut self, env: Env) -> bool {
        let request = self.focus.get_or_insert_with(|| {
            let b = new!(env, "android/media/AudioFocusRequest$Builder(I)V", 1);
            call!(
                env,
                b,
                "android/media/AudioFocusRequest$Builder.setAudioAttributes(Landroid/media/AudioAttributes;)Landroid/media/AudioFocusRequest$Builder;",
                attributes(env)
            );
            call!(
                env,
                b,
                "android/media/AudioFocusRequest$Builder.setOnAudioFocusChangeListener(Landroid/media/AudioManager$OnAudioFocusChangeListener;)Landroid/media/AudioFocusRequest$Builder;",
                env.own("On", 0)
            );
            let r = call!(env, b, "android/media/AudioFocusRequest$Builder.build()Landroid/media/AudioFocusRequest;");
            env.global(r.obj())
        });
        call!(
            env,
            audio_manager(env),
            "android/media/AudioManager.requestAudioFocus(Landroid/media/AudioFocusRequest;)I",
            &*request
        )
        .int()
            == 1
    }

    pub fn on_focus(&mut self, env: Env, change: i32) {
        match change {
            1 if self.resume_focus => {
                self.resume_focus = false;
                self.resume(env);
            }
            -1 => {
                self.resume_focus = false;
                self.pause(env);
            }
            -2 => {
                self.resume_focus |= self.want;
                self.pause(env);
            }
            _ => {} // Ducking is done by the system.
        }
    }

    /// Pause when headphones are unplugged. Only registered while playing.
    fn watch_noisy(&mut self, env: Env, on: bool) {
        if on && self.noisy.is_none() {
            let rx = env.own("Noisy", 0);
            let filter = new!(
                env,
                "android/content/IntentFilter(Ljava/lang/String;)V",
                env.str("android.media.AUDIO_BECOMING_NOISY")
            );
            call!(
                env,
                context(),
                "android/content/Context.registerReceiver(Landroid/content/BroadcastReceiver;Landroid/content/IntentFilter;)Landroid/content/Intent;",
                rx,
                filter
            );
            self.noisy = Some(env.global(rx));
        } else if !on {
            if let Some(rx) = self.noisy.take() {
                call!(
                    env,
                    context(),
                    "android/content/Context.unregisterReceiver(Landroid/content/BroadcastReceiver;)V",
                    &rx
                );
            }
        }
    }

    fn enter_foreground(&mut self, env: Env) {
        if self.foreground {
            return;
        }
        let intent = service_intent(env, None);
        call!(
            env,
            context(),
            "android/content/Context.startForegroundService(Landroid/content/Intent;)Landroid/content/ComponentName;",
            intent
        );
    }

    pub fn on_service_start(&mut self, env: Env, service: Global) {
        if self.queue.is_empty() || self.cur.is_none() {
            call!(env, &service, "android/app/Service.stopSelf()V");
            return;
        }
        let n = self.notification(env);
        call!(env, &service, "android/app/Service.startForeground(ILandroid/app/Notification;)V", NOTIFICATION, n);
        self.foreground = env.error().is_none();
        self.service = Some(service);
    }

    pub fn on_service_gone(&mut self, env: Env) {
        if self.service.take().is_some() {
            self.foreground = false;
            self.shut_down(env);
        }
    }

    /// Swiping the app away stops it unless music is playing.
    pub fn on_task_removed(&mut self, env: Env) {
        if !self.want {
            self.shut_down(env);
        }
    }

    fn session(&mut self, env: Env) -> &Global {
        self.session.get_or_insert_with(|| {
            let s = new!(
                env,
                "android/media/session/MediaSession(Landroid/content/Context;Ljava/lang/String;)V",
                context(),
                env.str("mintube")
            );
            call!(
                env,
                s,
                "android/media/session/MediaSession.setCallback(Landroid/media/session/MediaSession$Callback;)V",
                env.own("Remote", 0)
            );
            call!(env, s, "android/media/session/MediaSession.setActive(Z)V", true);
            env.global(s)
        })
    }

    /// Mirror the current state to the lock screen, notification, headsets, car, watch…
    /// The system extrapolates the position itself, so this only runs on real changes.
    pub fn publish(&mut self, env: Env) {
        let Some(track) = self.track().cloned() else { return };
        if self.cur.is_none() && !self.want && self.session.is_none() {
            return;
        }
        let (pos, dur) = (self.position(env), self.duration(env));
        let state = match (self.want, self.ready().is_some()) {
            (true, true) => 3,  // playing
            (true, false) => 6, // buffering
            _ => 2,             // paused
        };
        let session = self.session(env).obj();

        let b = new!(env, "android/media/session/PlaybackState$Builder()V");
        call!(
            env,
            b,
            "android/media/session/PlaybackState$Builder.setActions(J)Landroid/media/session/PlaybackState$Builder;",
            1i64 | 2 | 4 | 16 | 32 | 256 | 512
        );
        call!(
            env,
            b,
            "android/media/session/PlaybackState$Builder.setState(IJF)Landroid/media/session/PlaybackState$Builder;",
            state,
            pos,
            if state == 3 { 1.0f32 } else { 0.0 }
        );
        if let Some((icon, label)) = like_button(self) {
            call!(
                env,
                b,
                "android/media/session/PlaybackState$Builder.addCustomAction(Ljava/lang/String;Ljava/lang/String;I)Landroid/media/session/PlaybackState$Builder;",
                env.str("like"),
                env.str(&text(env, label)),
                icon
            );
        }
        let st = call!(env, b, "android/media/session/PlaybackState$Builder.build()Landroid/media/session/PlaybackState;");
        call!(
            env,
            session,
            "android/media/session/MediaSession.setPlaybackState(Landroid/media/session/PlaybackState;)V",
            st.obj()
        );

        let m = new!(env, "android/media/MediaMetadata$Builder()V");
        for (key, value) in [("TITLE", &track.title), ("ARTIST", &track.artist)] {
            call!(
                env,
                m,
                "android/media/MediaMetadata$Builder.putString(Ljava/lang/String;Ljava/lang/String;)Landroid/media/MediaMetadata$Builder;",
                env.str(&format!("android.media.metadata.{key}")),
                env.str(value)
            );
        }
        call!(
            env,
            m,
            "android/media/MediaMetadata$Builder.putLong(Ljava/lang/String;J)Landroid/media/MediaMetadata$Builder;",
            env.str("android.media.metadata.DURATION"),
            dur
        );
        if let Some(bmp) = art::get(&art::url(&track.id, track.thumb_url.as_deref(), HERO_PX)) {
            call!(
                env,
                m,
                "android/media/MediaMetadata$Builder.putBitmap(Ljava/lang/String;Landroid/graphics/Bitmap;)Landroid/media/MediaMetadata$Builder;",
                env.str("android.media.metadata.ALBUM_ART"),
                &*bmp
            );
        }
        let md = call!(env, m, "android/media/MediaMetadata$Builder.build()Landroid/media/MediaMetadata;");
        call!(env, session, "android/media/session/MediaSession.setMetadata(Landroid/media/MediaMetadata;)V", md.obj());

        if self.foreground {
            let n = self.notification(env);
            let nm = system_service(env, "notification");
            call!(
                env,
                nm,
                "android/app/NotificationManager.notify(ILandroid/app/Notification;)V",
                NOTIFICATION,
                n
            );
        }
    }

    fn notification(&mut self, env: Env) -> Obj {
        let nm = system_service(env, "notification");
        let ch = new!(
            env,
            "android/app/NotificationChannel(Ljava/lang/String;Ljava/lang/CharSequence;I)V",
            env.str(CHANNEL),
            env.str(&text(env, string::CHANNEL)),
            2 // low: silent
        );
        call!(env, ch, "android/app/NotificationChannel.setShowBadge(Z)V", false);
        call!(
            env,
            nm,
            "android/app/NotificationManager.createNotificationChannel(Landroid/app/NotificationChannel;)V",
            ch
        );

        let track = self.track().cloned();
        let (title, artist) = track.as_ref().map_or(("", ""), |t| (&t.title, &t.artist));
        let b = new!(
            env,
            "android/app/Notification$Builder(Landroid/content/Context;Ljava/lang/String;)V",
            context(),
            env.str(CHANNEL)
        );
        call!(env, b, "android/app/Notification$Builder.setSmallIcon(I)Landroid/app/Notification$Builder;", drawable::IC_STAT);
        call!(
            env,
            b,
            "android/app/Notification$Builder.setContentTitle(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;",
            env.str(title)
        );
        call!(
            env,
            b,
            "android/app/Notification$Builder.setContentText(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;",
            env.str(artist)
        );
        call!(env, b, "android/app/Notification$Builder.setShowWhen(Z)Landroid/app/Notification$Builder;", false);
        call!(env, b, "android/app/Notification$Builder.setVisibility(I)Landroid/app/Notification$Builder;", 1);
        call!(env, b, "android/app/Notification$Builder.setOngoing(Z)Landroid/app/Notification$Builder;", self.want);
        if let Some(bmp) = track.and_then(|t| art::get(&art::url(&t.id, t.thumb_url.as_deref(), HERO_PX))) {
            call!(
                env,
                b,
                "android/app/Notification$Builder.setLargeIcon(Landroid/graphics/Bitmap;)Landroid/app/Notification$Builder;",
                &*bmp
            );
        }
        const IMMUTABLE_UPDATE: i32 = 0x0400_0000 | 0x0800_0000;
        let open = new!(
            env,
            "android/content/Intent(Landroid/content/Context;Ljava/lang/Class;)V",
            context(),
            env.own_class("App")
        );
        let pi = call_static!(
            env,
            "android/app/PendingIntent.getActivity(Landroid/content/Context;ILandroid/content/Intent;I)Landroid/app/PendingIntent;",
            context(),
            0,
            open,
            IMMUTABLE_UPDATE
        );
        call!(
            env,
            b,
            "android/app/Notification$Builder.setContentIntent(Landroid/app/PendingIntent;)Landroid/app/Notification$Builder;",
            pi.obj()
        );
        let toggle = if self.want {
            (drawable::IC_PAUSE, string::PAUSE, "toggle")
        } else {
            (drawable::IC_PLAY, string::PLAY, "toggle")
        };
        let like = like_button(self).map(|(icon, label)| (icon, label, "like"));
        for (icon, label, action) in
            [(drawable::IC_PREV, string::PREVIOUS, "prev"), toggle, (drawable::IC_NEXT, string::NEXT, "next")]
                .into_iter()
                .chain(like)
        {
            let pi = call_static!(
                env,
                "android/app/PendingIntent.getService(Landroid/content/Context;ILandroid/content/Intent;I)Landroid/app/PendingIntent;",
                context(),
                0,
                service_intent(env, Some(action)),
                IMMUTABLE_UPDATE
            );
            let icon = call_static!(
                env,
                "android/graphics/drawable/Icon.createWithResource(Landroid/content/Context;I)Landroid/graphics/drawable/Icon;",
                context(),
                icon
            );
            let ab = new!(
                env,
                "android/app/Notification$Action$Builder(Landroid/graphics/drawable/Icon;Ljava/lang/CharSequence;Landroid/app/PendingIntent;)V",
                icon.obj(),
                env.str(&text(env, label)),
                pi.obj()
            );
            let a = call!(env, ab, "android/app/Notification$Action$Builder.build()Landroid/app/Notification$Action;");
            call!(
                env,
                b,
                "android/app/Notification$Builder.addAction(Landroid/app/Notification$Action;)Landroid/app/Notification$Builder;",
                a.obj()
            );
        }
        let style = new!(env, "android/app/Notification$MediaStyle()V");
        let session = self.session(env);
        let token = call!(
            env,
            session,
            "android/media/session/MediaSession.getSessionToken()Landroid/media/session/MediaSession$Token;"
        );
        call!(
            env,
            style,
            "android/app/Notification$MediaStyle.setMediaSession(Landroid/media/session/MediaSession$Token;)Landroid/app/Notification$MediaStyle;",
            token.obj()
        );
        call!(
            env,
            style,
            "android/app/Notification$MediaStyle.setShowActionsInCompactView([I)Landroid/app/Notification$MediaStyle;",
            env.ints(&[0, 1, 2])
        );
        call!(
            env,
            b,
            "android/app/Notification$Builder.setStyle(Landroid/app/Notification$Style;)Landroid/app/Notification$Builder;",
            style
        );
        call!(env, b, "android/app/Notification$Builder.build()Landroid/app/Notification;").obj()
    }
}

fn open(env: Env, d: &mut Deck) {
    if d.mp.is_some() {
        return;
    }
    let mp = new!(env, "android/media/MediaPlayer()V");
    call!(
        env,
        mp,
        "android/media/MediaPlayer.setAudioAttributes(Landroid/media/AudioAttributes;)V",
        attributes(env)
    );
    let on = env.own("On", d.serial);
    call!(env, mp, "android/media/MediaPlayer.setOnPreparedListener(Landroid/media/MediaPlayer$OnPreparedListener;)V", on);
    call!(env, mp, "android/media/MediaPlayer.setOnCompletionListener(Landroid/media/MediaPlayer$OnCompletionListener;)V", on);
    call!(env, mp, "android/media/MediaPlayer.setOnErrorListener(Landroid/media/MediaPlayer$OnErrorListener;)V", on);
    let _ = env.error();
    match fetch::local(&d.fetch.id) {
        // A finished file is opened by the media process directly; we are not involved again.
        Some(path) => {
            let stream = new!(env, "java/io/FileInputStream(Ljava/lang/String;)V", env.str(&path.to_string_lossy()));
            let fd = call!(env, stream, "java/io/FileInputStream.getFD()Ljava/io/FileDescriptor;");
            call!(env, mp, "android/media/MediaPlayer.setDataSource(Ljava/io/FileDescriptor;)V", fd.obj());
            call!(env, stream, "java/io/FileInputStream.close()V");
        }
        None => {
            d.partial = true;
            crate::register_source(d.serial, d.fetch.clone());
            let src = env.own("Source", d.serial);
            call!(env, mp, "android/media/MediaPlayer.setDataSource(Landroid/media/MediaDataSource;)V", src);
        }
    }
    call!(env, mp, "android/media/MediaPlayer.prepareAsync()V");
    d.mp = Some(env.global(mp));
    if env.error().is_some() {
        crate::post(crate::Ev::MpError(d.serial));
    }
}

fn attributes(env: Env) -> Obj {
    let b = new!(env, "android/media/AudioAttributes$Builder()V");
    call!(env, b, "android/media/AudioAttributes$Builder.setUsage(I)Landroid/media/AudioAttributes$Builder;", 1);
    call!(env, b, "android/media/AudioAttributes$Builder.setContentType(I)Landroid/media/AudioAttributes$Builder;", 2);
    call!(env, b, "android/media/AudioAttributes$Builder.build()Landroid/media/AudioAttributes;").obj()
}

pub fn system_service(env: Env, name: &str) -> Obj {
    call!(
        env,
        context(),
        "android/content/Context.getSystemService(Ljava/lang/String;)Ljava/lang/Object;",
        env.str(name)
    )
    .obj()
}

fn audio_manager(env: Env) -> Obj {
    system_service(env, "audio")
}

/// Icon and label of the like button outside the app. Needs an account.
fn like_button(p: &Player) -> Option<(i32, i32)> {
    let id = &p.track()?.id;
    crate::innertube::load_cookie_header()?;
    Some(if like::get(id) == Some(true) {
        (drawable::IC_LIKED, string::UNLIKE)
    } else {
        (drawable::IC_LIKE, string::LIKE)
    })
}

/// Milliseconds since the phone started, counting deep sleep.
fn uptime(env: Env) -> i64 {
    call_static!(env, "android/os/SystemClock.elapsedRealtime()J").long()
}

/// A number below `n`.
pub fn random(n: usize) -> usize {
    use std::hash::{BuildHasher, Hasher, RandomState};
    (RandomState::new().build_hasher().finish() % n as u64) as usize
}

fn service_intent(env: Env, action: Option<&str>) -> Obj {
    let i = new!(
        env,
        "android/content/Intent(Landroid/content/Context;Ljava/lang/Class;)V",
        context(),
        env.own_class("Svc")
    );
    if let Some(a) = action {
        let name = format!("{}.{a}", PACKAGE.replace('/', "."));
        call!(env, i, "android/content/Intent.setAction(Ljava/lang/String;)Landroid/content/Intent;", env.str(&name));
    }
    i
}
