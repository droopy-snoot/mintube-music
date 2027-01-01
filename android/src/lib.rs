//! MinTube Music for Android. Everything here is Rust; Android's classes are reached over JNI and
//! the few subclasses the system needs are generated from `classes.rs`.
//!
//! Every callback becomes an [`Ev`] handled one at a time on the main thread. Between events the
//! process has no running threads, timers or locks, so it costs nothing.

#![allow(clippy::missing_safety_doc)]

#[macro_use]
mod jni;
mod like;
mod art;
#[path = "../../mintube-core/src/auth.rs"]
#[allow(dead_code)]
mod auth;
#[allow(dead_code)]
mod classes;
mod fetch;
mod http;
#[path = "../../mintube-core/src/recent.rs"]
mod recent;
#[path = "../../mintube-core/src/innertube.rs"]
#[allow(dead_code)]
mod innertube;
mod player;
#[allow(dead_code)]
mod r {
    include!(env!("MINTUBE_R", "build with: cargo run --manifest-path android/apk/Cargo.toml"));
}
mod session;
mod ui;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

use fetch::{lock, Fetch};
use innertube::{ListRow, LyricsData, Track};
use jni::{Env, Global, Obj};
use player::{Cmd, Player};

pub enum Ev {
    Create(Global),
    Start,
    Stop,
    Destroy(Global),
    Back,
    Click(i32),
    Item(i32, usize),
    LongItem(i32, usize, Global),
    Menu(i32),
    Search(String),
    Typed(String),
    /// Results for a search: its sequence number, whether they are suggestions, and the rows.
    Found(u64, bool, Result<Vec<ListRow>, String>),
    Profiles(Result<Vec<auth::AccountProfile>, String>),
    SeekDrag(i32),
    SeekDone(i32),
    Page(String),
    Timer(Timer),
    Rows(u64, ui::Listed),
    /// Whether a song is liked, for a profile.
    LikeKnown(u64, String, Result<bool, String>),
    /// A like or unlike reached YouTube, or not.
    LikeSent(u64, String, bool, Result<(), String>),
    /// The end of the list is near.
    NearEnd,
    /// The page after the one with this token.
    More(u64, String, ui::Listed),
    /// The rest of a list that is playing.
    Rest(u64, Vec<Track>),
    Radio(String, Vec<Track>),
    Lyrics(String, Option<LyricsData>),
    /// Result of a session check, and whether the user is waiting for it.
    Session(session::Health, bool),
    Saved(String, bool),
    Art(String),
    Playable(String),
    Fetched(String),
    FetchFailed(String),
    Prepared(i32),
    Completed(i32),
    MpError(i32),
    Focus(i32),
    Remote(Cmd),
    Service(Global, Option<Cmd>),
    ServiceGone,
    TaskRemoved,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Timer {
    /// Refresh the visible position, or highlight the next lyric line.
    Tick = 1,
    /// Paused for so long that the service should go away.
    Idle = 2,
    /// The now-playing sheet finished sliding out.
    Closed = 3,
    /// Typing paused briefly: fetch suggestions.
    Suggest = 4,
    /// Typing stopped: run the full search.
    Settle = 5,
    /// The sleep timer ran out.
    Sleep = 6,
}
const TIMERS: [Timer; 6] =
    [Timer::Tick, Timer::Idle, Timer::Closed, Timer::Suggest, Timer::Settle, Timer::Sleep];

struct Sys {
    context: Global,
    handler: Global,
    drain: Global,
    timers: [Global; TIMERS.len()],
}
static SYS: OnceLock<Sys> = OnceLock::new();
static INBOX: Mutex<VecDeque<Ev>> = Mutex::new(VecDeque::new());
static SOURCES: Mutex<Option<HashMap<i32, Arc<Fetch>>>> = Mutex::new(None);

struct App {
    player: Player,
    ui: ui::Ui,
}
thread_local! {
    static APP: RefCell<App> = const { RefCell::new(App { player: Player::new(), ui: ui::Ui::new() }) };
    static DRAINING: Cell<bool> = const { Cell::new(false) };
}

pub fn context() -> &'static Global {
    &SYS.get().unwrap().context
}

/// Queue an event from any thread.
pub fn post(ev: Ev) {
    let mut q = lock(&INBOX);
    q.push_back(ev);
    if q.len() == 1 {
        let (env, s) = (Env::get(), SYS.get().unwrap());
        call!(env, &s.handler, "android/os/Handler.post(Ljava/lang/Runnable;)Z", &s.drain);
    }
}

/// Handle an event now, on the main thread, or right after the one being handled.
fn emit(ev: Ev) {
    lock(&INBOX).push_back(ev);
    drain();
}

fn drain() {
    if DRAINING.replace(true) {
        return;
    }
    let env = Env::get();
    loop {
        let Some(ev) = lock(&INBOX).pop_front() else { break };
        env.frame(|| APP.with_borrow_mut(|app| app.handle(env, ev)));
    }
    DRAINING.set(false);
}

pub fn later(t: Timer, ms: i64) {
    cancel(t);
    let s = SYS.get().unwrap();
    let r = &s.timers[t as usize - 1];
    call!(Env::get(), &s.handler, "android/os/Handler.postDelayed(Ljava/lang/Runnable;J)Z", r, ms);
}

pub fn cancel(t: Timer) {
    let s = SYS.get().unwrap();
    let r = &s.timers[t as usize - 1];
    call!(Env::get(), &s.handler, "android/os/Handler.removeCallbacks(Ljava/lang/Runnable;)V", r);
}

/// The `Runnable` behind a timer, for APIs that call one back.
pub fn runnable(t: Timer) -> &'static Global {
    &SYS.get().unwrap().timers[t as usize - 1]
}

pub fn text(env: Env, id: i32) -> String {
    env.string(call!(env, context(), "android/content/Context.getString(I)Ljava/lang/String;", id).obj())
}

pub fn toast(env: Env, msg: &str) {
    let t = call_static!(
        env,
        "android/widget/Toast.makeText(Landroid/content/Context;Ljava/lang/CharSequence;I)Landroid/widget/Toast;",
        context(),
        env.str(msg),
        0
    );
    call!(env, t.obj(), "android/widget/Toast.show()V");
}

pub fn register_source(serial: i32, fetch: Arc<Fetch>) {
    lock(&SOURCES).get_or_insert_default().insert(serial, fetch);
}

impl App {
    fn handle(&mut self, env: Env, ev: Ev) {
        let p = &mut self.player;
        if matches!(ev, Ev::Create(_) | Ev::Start) {
            session::opened(); // Before any page asks for the cookie.
        }
        match &ev {
            Ev::Create(_) => p.restore(),
            Ev::Stop => p.save(env),
            _ => {}
        }
        match ev {
            Ev::Playable(id) => p.on_playable(env, &id),
            Ev::Fetched(id) => p.on_fetched(env, &id),
            Ev::FetchFailed(id) => p.on_fetch_failed(env, &id),
            Ev::Prepared(s) => p.on_prepared(env, s),
            Ev::Completed(s) => p.on_completed(env, s),
            Ev::MpError(s) => p.on_error(env, s),
            Ev::Focus(c) => p.on_focus(env, c),
            Ev::Remote(c) => p.command(env, c),
            Ev::Service(_, Some(c)) => p.command(env, c),
            Ev::Service(s, None) => p.on_service_start(env, s),
            Ev::ServiceGone => p.on_service_gone(env),
            Ev::TaskRemoved => p.on_task_removed(env),
            Ev::Timer(Timer::Idle) => p.shut_down(env),
            Ev::Timer(Timer::Sleep) => p.on_sleep(env),
            Ev::LikeKnown(profile, id, result) => {
                p.dirty |= result.is_ok();
                like::known(profile, id, result);
            }
            Ev::LikeSent(profile, id, liked, result) => {
                p.dirty = true;
                if like::sent(env, profile, id, liked, result) {
                    self.ui.likes_changed();
                }
            }
            other => self.ui.handle(env, other, p),
        }
        if std::mem::take(&mut self.player.dirty) {
            self.player.save(env);
            self.player.publish(env);
            self.ui.player_changed(env, &mut self.player);
        }
    }
}

/// First thing any component does: remember the application context and point the shared engine's
/// `HOME`/`XDG_CACHE_HOME` at the app's private storage.
fn init(env: Env, component: Obj) {
    if SYS.get().is_some() {
        return;
    }
    let ctx = call!(
        env,
        component,
        "android/content/Context.getApplicationContext()Landroid/content/Context;"
    )
    .obj();
    let path = |f: Obj| env.string(call!(env, f, "java/io/File.getAbsolutePath()Ljava/lang/String;").obj());
    let files = path(call!(env, ctx, "android/content/Context.getFilesDir()Ljava/io/File;").obj());
    let cache = path(call!(env, ctx, "android/content/Context.getCacheDir()Ljava/io/File;").obj());
    std::env::set_var("HOME", files);
    std::env::set_var("XDG_CACHE_HOME", cache);
    let main = call_static!(env, "android/os/Looper.getMainLooper()Landroid/os/Looper;").obj();
    let handler = new!(env, "android/os/Handler(Landroid/os/Looper;)V", main);
    let _ = SYS.set(Sys {
        context: env.global(ctx),
        handler: env.global(handler),
        drain: env.global(env.own("On", 0)),
        timers: TIMERS.map(|t| env.global(env.own("On", t as i32))),
    });
    std::thread::spawn(fetch::tidy);
}

// ---- Entry points called by Android ----

type Raw = *mut jni_sys::JNIEnv;

#[no_mangle]
pub unsafe extern "system" fn JNI_OnLoad(vm: *mut jni_sys::JavaVM, _: *mut c_void) -> i32 {
    std::panic::set_hook(Box::new(|p| jni::log(&format!("panic: {p}"))));
    jni::set_vm(vm);
    jni::register(Env::get(), native);
    jni_sys::JNI_VERSION_1_6
}

fn native(class: &str, method: &str) -> *mut c_void {
    match (class, method) {
        ("App", "onCreate") => app_create as *mut c_void,
        ("App", "onStart") => app_start as *mut c_void,
        ("App", "onStop") => app_stop as *mut c_void,
        ("App", "onDestroy") => app_destroy as *mut c_void,
        ("App", "onBackPressed") => app_back as *mut c_void,
        ("Svc", "onBind") => svc_bind as *mut c_void,
        ("Svc", "onStartCommand") => svc_start as *mut c_void,
        ("Svc", "onTaskRemoved") => svc_task_removed as *mut c_void,
        ("Svc", "onDestroy") => svc_destroy as *mut c_void,
        ("On", "run") => on_run as *mut c_void,
        ("On", "onClick") => on_click as *mut c_void,
        ("On", "onTouch") => on_touch as *mut c_void,
        ("On", "onItemClick") => on_item as *mut c_void,
        ("On", "onItemLongClick") => on_long_item as *mut c_void,
        ("On", "onEditorAction") => on_editor as *mut c_void,
        ("On", "onMenuItemClick") => on_menu as *mut c_void,
        ("On", "beforeTextChanged") => on_text_before as *mut c_void,
        ("On", "onTextChanged") => on_text as *mut c_void,
        ("On", "afterTextChanged") => on_text_after as *mut c_void,
        ("On", "onProgressChanged") => on_progress as *mut c_void,
        ("On", "onStartTrackingTouch") => on_track_start as *mut c_void,
        ("On", "onStopTrackingTouch") => on_track_stop as *mut c_void,
        ("On", "onPrepared") => on_prepared as *mut c_void,
        ("On", "onCompletion") => on_completion as *mut c_void,
        ("On", "onError") => on_error as *mut c_void,
        ("On", "onAudioFocusChange") => on_focus as *mut c_void,
        ("On", "onAlarm") => on_alarm as *mut c_void,
        ("Rows", "getCount") => rows_count as *mut c_void,
        ("Rows", "getItem") => rows_item as *mut c_void,
        ("Rows", "getItemId") => rows_item_id as *mut c_void,
        ("Rows", "getView") => rows_view as *mut c_void,
        ("Source", "readAt") => source_read as *mut c_void,
        ("Source", "getSize") => source_size as *mut c_void,
        ("Source", "close") => source_close as *mut c_void,
        ("Remote", "onPlay") => remote_play as *mut c_void,
        ("Remote", "onPause") => remote_pause as *mut c_void,
        ("Remote", "onStop") => remote_stop as *mut c_void,
        ("Remote", "onSkipToNext") => remote_next as *mut c_void,
        ("Remote", "onSkipToPrevious") => remote_prev as *mut c_void,
        ("Remote", "onSeekTo") => remote_seek as *mut c_void,
        ("Remote", "onCustomAction") => remote_like as *mut c_void,
        ("Noisy", "onReceive") => noisy as *mut c_void,
        ("Web", "onPageFinished") => web_page as *mut c_void,
        _ => panic!("no implementation for {class}.{method}"),
    }
}

const ACTIVITY: &str = "android/app/Activity";

extern "system" fn app_create(e: Raw, this: Obj, state: Obj) {
    let env = Env(e);
    env.call_super(this, ACTIVITY, "onCreate", "(Landroid/os/Bundle;)V", &[jni::Arg::arg(state)]);
    init(env, this);
    emit(Ev::Create(env.global(this)));
}
extern "system" fn app_start(e: Raw, this: Obj) {
    Env(e).call_super(this, ACTIVITY, "onStart", "()V", &[]);
    emit(Ev::Start);
}
extern "system" fn app_stop(e: Raw, this: Obj) {
    Env(e).call_super(this, ACTIVITY, "onStop", "()V", &[]);
    emit(Ev::Stop);
}
extern "system" fn app_destroy(e: Raw, this: Obj) {
    Env(e).call_super(this, ACTIVITY, "onDestroy", "()V", &[]);
    emit(Ev::Destroy(Env(e).global(this)));
}
extern "system" fn app_back(_: Raw, _: Obj) {
    emit(Ev::Back);
}

extern "system" fn svc_bind(_: Raw, _: Obj, _: Obj) -> Obj {
    std::ptr::null_mut()
}
extern "system" fn svc_start(e: Raw, this: Obj, intent: Obj, _: i32, _: i32) -> i32 {
    let env = Env(e);
    init(env, this);
    let mut cmd = None;
    if !intent.is_null() {
        let a = env.string(call!(env, intent, "android/content/Intent.getAction()Ljava/lang/String;").obj());
        cmd = match a.rsplit('.').next() {
            Some("toggle") => Some(Cmd::Toggle),
            Some("next") => Some(Cmd::Next),
            Some("prev") => Some(Cmd::Prev),
            Some("like") => Some(Cmd::Like),
            _ => None,
        };
    }
    emit(Ev::Service(env.global(this), cmd));
    2 // START_NOT_STICKY
}
extern "system" fn svc_task_removed(_: Raw, _: Obj, _: Obj) {
    emit(Ev::TaskRemoved);
}
extern "system" fn svc_destroy(e: Raw, this: Obj) {
    Env(e).call_super(this, "android/app/Service", "onDestroy", "()V", &[]);
    emit(Ev::ServiceGone);
}

fn id_of(e: Raw, this: Obj) -> i32 {
    Env(e).own_id("On", this)
}
fn view_id(e: Raw, view: Obj) -> i32 {
    call!(Env(e), view, "android/view/View.getId()I").int()
}

extern "system" fn on_run(e: Raw, this: Obj) {
    let id = id_of(e, this);
    match TIMERS.iter().find(|t| **t as i32 == id) {
        Some(t) => emit(Ev::Timer(*t)),
        None => drain(),
    }
}
extern "system" fn on_click(e: Raw, _: Obj, view: Obj) {
    emit(Ev::Click(view_id(e, view)));
}
/// The first tap on a text box only gives it focus, without a click.
extern "system" fn on_touch(e: Raw, _: Obj, view: Obj, event: Obj) -> bool {
    if call!(Env(e), event, "android/view/MotionEvent.getAction()I").int() == 1 {
        emit(Ev::Click(view_id(e, view))); // finger up
    }
    false
}
extern "system" fn on_item(e: Raw, _: Obj, list: Obj, _: Obj, pos: i32, _: i64) {
    emit(Ev::Item(view_id(e, list), pos as usize));
}
extern "system" fn on_long_item(e: Raw, _: Obj, list: Obj, view: Obj, pos: i32, _: i64) -> bool {
    emit(Ev::LongItem(view_id(e, list), pos as usize, Env(e).global(view)));
    true
}
extern "system" fn on_editor(e: Raw, _: Obj, view: Obj, _: i32, key: Obj) -> bool {
    let env = Env(e);
    // A hardware Enter arrives twice (down and up); act on the first.
    if key.is_null() || call!(env, key, "android/view/KeyEvent.getAction()I").int() == 0 {
        let t = call!(env, view, "android/widget/TextView.getText()Ljava/lang/CharSequence;").obj();
        let s = env.string(call!(env, t, "java/lang/Object.toString()Ljava/lang/String;").obj());
        emit(Ev::Search(s));
    }
    true
}
extern "system" fn on_text_before(_: Raw, _: Obj, _: Obj, _: i32, _: i32, _: i32) {}
extern "system" fn on_text(e: Raw, _: Obj, s: Obj, _: i32, _: i32, _: i32) {
    let env = Env(e);
    emit(Ev::Typed(env.string(call!(env, s, "java/lang/Object.toString()Ljava/lang/String;").obj())));
}
extern "system" fn on_text_after(_: Raw, _: Obj, _: Obj) {}
extern "system" fn on_menu(e: Raw, _: Obj, item: Obj) -> bool {
    emit(Ev::Menu(call!(Env(e), item, "android/view/MenuItem.getItemId()I").int()));
    true
}
extern "system" fn on_progress(_: Raw, _: Obj, _: Obj, value: i32, from_user: bool) {
    if from_user {
        emit(Ev::SeekDrag(value));
    }
}
extern "system" fn on_track_start(_: Raw, _: Obj, _: Obj) {}
extern "system" fn on_track_stop(e: Raw, _: Obj, bar: Obj) {
    emit(Ev::SeekDone(call!(Env(e), bar, "android/widget/ProgressBar.getProgress()I").int()));
}
extern "system" fn on_prepared(e: Raw, this: Obj, _: Obj) {
    emit(Ev::Prepared(id_of(e, this)));
}
extern "system" fn on_completion(e: Raw, this: Obj, _: Obj) {
    emit(Ev::Completed(id_of(e, this)));
}
extern "system" fn on_error(e: Raw, this: Obj, _: Obj, what: i32, extra: i32) -> bool {
    jni::log(&format!("media error {what}/{extra}"));
    emit(Ev::MpError(id_of(e, this)));
    true
}
extern "system" fn on_focus(_: Raw, _: Obj, change: i32) {
    emit(Ev::Focus(change));
}
extern "system" fn on_alarm(_: Raw, _: Obj) {
    emit(Ev::Timer(Timer::Sleep));
}

extern "system" fn rows_count(e: Raw, this: Obj) -> i32 {
    ui::row_count(Env(e).own_id("Rows", this)) as i32
}
extern "system" fn rows_item(_: Raw, _: Obj, _: i32) -> Obj {
    std::ptr::null_mut()
}
extern "system" fn rows_item_id(_: Raw, _: Obj, pos: i32) -> i64 {
    pos as i64
}
extern "system" fn rows_view(e: Raw, this: Obj, pos: i32, old: Obj, parent: Obj) -> Obj {
    let env = Env(e);
    ui::row_view(env, env.own_id("Rows", this), pos as usize, old, parent)
}

extern "system" fn source_read(e: Raw, this: Obj, at: i64, out: Obj, offset: i32, size: i32) -> i32 {
    let env = Env(e);
    if size <= 0 || at < 0 {
        return 0;
    }
    let id = env.own_id("Source", this);
    let Some(f) = lock(&SOURCES).as_ref().and_then(|s| s.get(&id).cloned()) else { return -1 };
    let mut buf = vec![0u8; size.min(256 * 1024) as usize];
    let n = f.read_at(at as u64, &mut buf);
    if n > 0 {
        env.write_bytes(out, offset, &buf[..n as usize]);
    }
    n
}
extern "system" fn source_size(e: Raw, this: Obj) -> i64 {
    let id = Env(e).own_id("Source", this);
    lock(&SOURCES).as_ref().and_then(|s| s.get(&id)).map_or(-1, |f| f.size())
}
extern "system" fn source_close(e: Raw, this: Obj) {
    let id = Env(e).own_id("Source", this);
    lock(&SOURCES).as_mut().and_then(|s| s.remove(&id));
}

extern "system" fn remote_play(_: Raw, _: Obj) {
    emit(Ev::Remote(Cmd::Play));
}
extern "system" fn remote_pause(_: Raw, _: Obj) {
    emit(Ev::Remote(Cmd::Pause));
}
extern "system" fn remote_stop(_: Raw, _: Obj) {
    emit(Ev::Remote(Cmd::Stop));
}
extern "system" fn remote_next(_: Raw, _: Obj) {
    emit(Ev::Remote(Cmd::Next));
}
extern "system" fn remote_prev(_: Raw, _: Obj) {
    emit(Ev::Remote(Cmd::Prev));
}
extern "system" fn remote_seek(_: Raw, _: Obj, ms: i64) {
    emit(Ev::Remote(Cmd::Seek(ms)));
}
/// Liking is the only custom action.
extern "system" fn remote_like(_: Raw, _: Obj, _: Obj, _: Obj) {
    emit(Ev::Remote(Cmd::Like));
}
extern "system" fn noisy(_: Raw, _: Obj, _: Obj, _: Obj) {
    emit(Ev::Remote(Cmd::Pause));
}
extern "system" fn web_page(e: Raw, _: Obj, _: Obj, url: Obj) {
    emit(Ev::Page(Env(e).string(url)));
}
