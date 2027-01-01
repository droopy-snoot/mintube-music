//! The interface: plain system widgets inflated from XML. Nothing is drawn unless something
//! changed, and nothing at all runs while the app is off screen.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;

use crate::auth::{self, AccountProfile, SelectedProfile};
use crate::fetch::{self, lock};
use crate::innertube::{self, BrowsePage, ListRow, LyricsData, Track, CLIENTS};
use crate::jni::{Env, Global, Obj};
use crate::player::{system_service, Cmd, Player, Repeat, Sleep, HERO_PX};
use crate::r::{color, drawable, id, layout, string};
use crate::session::{self, Health};
use crate::settings;
use crate::{art, cancel, context, later, like, post, recent, runnable, text, toast, Ev, Timer};

const VISIBLE: i32 = 0;
const GONE: i32 = 8;
const ROW_PX: u32 = 160;
/// Suggestions follow each short pause in typing; the heavier full search waits for a real stop.
const SUGGEST_MS: i64 = 120;
const SETTLE_MS: i64 = 700;
/// Age in seconds after which a tab is refreshed behind the rows already shown.
const HOME_FRESH: i64 = 60 * 60;
const LIBRARY_FRESH: i64 = 10 * 60;
const LYRIC_LEAD_MS: i64 = 250;
const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";

const TABS: [(i32, Tab); 6] = [
    (id::TAB_HOME, Tab::Home),
    (id::TAB_LIKED, Tab::Liked),
    (id::TAB_PLAYLISTS, Tab::Playlists),
    (id::TAB_ALBUMS, Tab::Albums),
    (id::TAB_ARTISTS, Tab::Artists),
    (id::TAB_OFFLINE, Tab::Offline),
];

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Tab {
    Home,
    Liked,
    Playlists,
    Albums,
    Artists,
    Offline,
}

impl Tab {
    /// Browse id and whether rows are collections; `None` for the local tab.
    fn browse(self) -> Option<(&'static str, bool)> {
        Some(match self {
            Tab::Home => ("FEmusic_home", false),
            Tab::Liked => ("FEmusic_liked_videos", false),
            Tab::Playlists => ("FEmusic_liked_playlists", true),
            Tab::Albums => ("FEmusic_liked_albums", true),
            Tab::Artists => ("FEmusic_library_corpus_track_artists", true),
            Tab::Offline => return None,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Page {
    Tab(Tab),
    Search(String),
    /// Earlier searches.
    Recent,
    /// Id and title.
    Collection(String, String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Art,
    Queue,
    Lyrics,
}

mod menu {
    pub const PLAY_NEXT: i32 = 1;
    pub const ADD: i32 = 2;
    pub const SAVE: i32 = 3;
    pub const UNSAVE: i32 = 4;
    pub const REMOVE: i32 = 5;
    pub const SIGN_OUT: i32 = 6;
    pub const FORGET: i32 = 7;
    pub const SLEEP_OFF: i32 = 8;
    pub const SLEEP_SONG: i32 = 9;
    /// Plus the number of minutes, below [`PROFILES`].
    pub const SLEEP: i32 = 10;
    pub const PROFILES: i32 = 80;
    pub const SIGN_IN: i32 = 81;
    pub const SETTINGS: i32 = 82;
    pub const LANGUAGE: i32 = 83;
    pub const CLEAR: i32 = 84;
    /// The phone's language, followed by those of the app.
    pub const LANGUAGES: i32 = 90;
    /// Profiles are numbered from here.
    pub const PROFILE: i32 = 100;
}

/// What the list adapters show. Kept apart from [`Ui`] because the system calls adapters back in
/// the middle of our own calls.
enum Cell {
    Row { id: String, title: String, sub: String, time: String, art: String },
    Line { text: String, on: bool },
    /// An earlier search.
    Past(String),
}
struct Lists {
    cells: [Vec<Cell>; 2],
    /// Highlighted song id.
    playing: String,
}
static LISTS: Mutex<Lists> = Mutex::new(Lists { cells: [Vec::new(), Vec::new()], playing: String::new() });
const MAIN: i32 = 0;

/// Rows and the token of the page after them.
pub type Listed = Result<(Vec<ListRow>, Option<String>), String>;
/// The list on screen has another page that nobody asked for yet.
static MORE: AtomicBool = AtomicBool::new(false);
const NEAR_END: usize = 15;
const PAGE_ROWS: usize = 1000;
/// Pages queued when a song of a long list is played: about 2,000 songs.
const QUEUE_PAGES: usize = 20;
const PANEL: i32 = 1;

fn next_page(token: &str, collections: bool) -> Listed {
    let agent = innertube::make_agent();
    let cookie = session::cookie();
    let visitor = fetch::visitor(cookie.as_deref());
    let page = BrowsePage::Next(token);
    innertube::fetch_browse_page(&agent, page, visitor.as_deref(), cookie.as_deref(), collections, PAGE_ROWS)
}

fn searches() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("searches.json")
}

fn songs(rows: &[ListRow]) -> Vec<Track> {
    rows.iter()
        .filter_map(|r| match r {
            ListRow::Track(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

/// Songs on all pages from `token` on, or as many as could be loaded.
fn rest(token: String) -> Vec<Track> {
    let _awake = crate::player::Awake::new(); // The screen may go off right after the tap.
    let (mut tracks, mut next) = (Vec::new(), Some(token));
    for _ in 0..QUEUE_PAGES {
        let Some(token) = next.take() else { break };
        match next_page(&token, false) {
            Ok((rows, n)) if !rows.is_empty() => {
                next = n;
                tracks.extend(rows.into_iter().filter_map(|r| match r {
                    ListRow::Track(t) => Some(t),
                    _ => None,
                }));
            }
            Ok(_) => break,
            Err(e) => {
                crate::jni::log(&format!("rest: {e}"));
                break;
            }
        }
    }
    tracks
}

pub fn row_count(list: i32) -> usize {
    lock(&LISTS).cells[list as usize].len()
}

pub fn row_view(env: Env, list: i32, pos: usize, old: Obj, parent: Obj) -> Obj {
    let lists = lock(&LISTS);
    let cell = lists.cells[list as usize].get(pos);
    if list == MAIN && pos + NEAR_END >= lists.cells[MAIN as usize].len() && MORE.swap(false, Ordering::Relaxed) {
        crate::post(Ev::NearEnd);
    }
    let (want, res) = match cell {
        Some(Cell::Line { .. }) => (id::LINE, layout::LINE),
        Some(Cell::Past(_)) => (id::PAST, layout::PAST),
        _ => (id::ROW_TITLE, layout::ROW),
    };
    let mut view = old;
    if view.is_null() || find(env, view, want).is_null() {
        let ctx = call!(env, parent, "android/view/View.getContext()Landroid/content/Context;").obj();
        let inf = call_static!(
            env,
            "android/view/LayoutInflater.from(Landroid/content/Context;)Landroid/view/LayoutInflater;",
            ctx
        );
        view = call!(
            env,
            inf.obj(),
            "android/view/LayoutInflater.inflate(ILandroid/view/ViewGroup;Z)Landroid/view/View;",
            res,
            parent,
            false
        )
        .obj();
    }
    match cell {
        Some(Cell::Row { id: song, title, sub, time, art: url }) => {
            let t = find(env, view, id::ROW_TITLE);
            set_text(env, t, title);
            let on = !song.is_empty() && *song == lists.playing;
            set_color(env, t, if on { color::ACCENT } else { color::TEXT });
            let s = find(env, view, id::ROW_SUB);
            set_text(env, s, sub);
            show(env, s, !sub.is_empty());
            set_text(env, find(env, view, id::ROW_TIME), time);
            set_art(env, find(env, view, id::ROW_ART), url);
        }
        Some(Cell::Line { text, on }) => {
            set_text(env, view, if text.is_empty() { "♪" } else { text });
            set_color(env, view, if *on { color::ACCENT } else { color::DIM });
        }
        Some(Cell::Past(text)) => set_text(env, view, text),
        None => {}
    }
    view
}

// ---- Small view helpers ----

fn find(env: Env, view: Obj, id: i32) -> Obj {
    call!(env, view, "android/view/View.findViewById(I)Landroid/view/View;", id).obj()
}
fn set_text(env: Env, view: Obj, s: &str) {
    call!(env, view, "android/widget/TextView.setText(Ljava/lang/CharSequence;)V", env.str(s));
}
fn get_color(env: Env, res: i32) -> i32 {
    call!(env, context(), "android/content/Context.getColor(I)I", res).int()
}
fn set_color(env: Env, view: Obj, res: i32) {
    call!(env, view, "android/widget/TextView.setTextColor(I)V", get_color(env, res));
}
fn show(env: Env, view: Obj, on: bool) {
    call!(env, view, "android/view/View.setVisibility(I)V", if on { VISIBLE } else { GONE });
}
/// Show a cached cover, or an empty frame tagged so the bitmap can be dropped in on arrival.
fn set_art(env: Env, view: Obj, url: &str) {
    let bmp = art::get(url);
    call!(env, view, "android/view/View.setTag(Ljava/lang/Object;)V", env.str(url));
    let b = bmp.as_ref().map_or(std::ptr::null_mut(), |b| b.obj());
    call!(env, view, "android/widget/ImageView.setImageBitmap(Landroid/graphics/Bitmap;)V", b);
}
/// Icon plus spoken label.
fn set_icon(env: Env, view: Obj, icon: i32, label: i32) {
    call!(env, view, "android/widget/ImageView.setImageResource(I)V", icon);
    describe(env, view, label);
}
fn describe(env: Env, view: Obj, label: i32) {
    call!(
        env,
        view,
        "android/view/View.setContentDescription(Ljava/lang/CharSequence;)V",
        env.str(&text(env, label))
    );
}
fn tint(env: Env, view: Obj, res: i32) {
    let c = call_static!(
        env,
        "android/content/res/ColorStateList.valueOf(I)Landroid/content/res/ColorStateList;",
        get_color(env, res)
    );
    call!(env, view, "android/widget/ImageView.setImageTintList(Landroid/content/res/ColorStateList;)V", c.obj());
}
/// Lit icon for a toggle, also announced as selected.
fn lit(env: Env, view: Obj, on: bool) {
    tint(env, view, if on { color::ACCENT } else { color::TEXT });
    call!(env, view, "android/view/View.setSelected(Z)V", on);
}

pub fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

fn track_cell(t: &Track) -> Cell {
    Cell::Row {
        id: t.id.clone(),
        title: t.title.clone(),
        sub: t.artist.clone(),
        time: t.duration.clone(),
        art: art::url(&t.id, t.thumb_url.as_deref(), ROW_PX),
    }
}

pub struct Ui {
    act: Option<Global>,
    adapters: Option<[Global; 2]>,
    visible: bool,
    page: Option<Page>,
    rows: Vec<ListRow>,
    /// What `Page::Recent` lists.
    past: Vec<String>,
    /// Search whose menu is open.
    forget: Option<String>,
    /// Pages under an opened collection, with their rows, next page and scroll position.
    stack: Vec<(Page, Vec<ListRow>, Option<String>, i32)>,
    /// Token of the page after `rows`.
    next: Option<String>,
    /// Tabs already loaded; tapping the active tab again refreshes it.
    loaded: Option<HashMap<Tab, (Vec<ListRow>, Option<String>, i64)>>,
    load: u64,
    now_open: bool,
    panel: Panel,
    lyrics: Option<(String, Option<LyricsData>)>,
    line: Option<usize>,
    dragging: bool,
    web: Option<Global>,
    target: Option<(Track, usize)>,
    retry: bool,
    /// Text the current results belong to (or are being fetched for).
    query: String,
    search: u64,
    /// Newest suggestions on screen, and whether the full results for `query` have arrived.
    suggested: u64,
    complete: bool,
    profiles: Vec<AccountProfile>,
    /// YouTube ended the session; the library needs a new sign-in.
    expired: bool,
    /// Profile in use before signing in again, kept if the new session has it too.
    previous: Option<SelectedProfile>,
}

impl Ui {
    pub const fn new() -> Self {
        Ui {
            act: None,
            adapters: None,
            visible: false,
            page: None,
            rows: Vec::new(),
            past: Vec::new(),
            forget: None,
            stack: Vec::new(),
            loaded: None,
            next: None,
            load: 0,
            now_open: false,
            panel: Panel::Art,
            lyrics: None,
            line: None,
            dragging: false,
            web: None,
            target: None,
            retry: false,
            query: String::new(),
            search: 0,
            suggested: 0,
            complete: false,
            profiles: Vec::new(),
            expired: false,
            previous: None,
        }
    }

    fn view(&self, env: Env, id: i32) -> Obj {
        let Some(act) = &self.act else { return std::ptr::null_mut() };
        call!(env, act, "android/app/Activity.findViewById(I)Landroid/view/View;", id).obj()
    }

    fn notify(&self, env: Env, list: i32) {
        if let Some(a) = &self.adapters {
            call!(env, &a[list as usize], "android/widget/BaseAdapter.notifyDataSetChanged()V");
        }
    }

    pub fn handle(&mut self, env: Env, ev: Ev, p: &mut Player) {
        match ev {
            Ev::Create(act) => self.create(env, act, p),
            Ev::Destroy(act) => {
                let same = self.act.as_ref().is_some_and(|a| {
                    call!(env, a, "java/lang/Object.equals(Ljava/lang/Object;)Z", &act).bool()
                });
                if same {
                    self.close_web(env);
                    self.act = None;
                    self.adapters = None;
                }
            }
            Ev::Start => {
                self.visible = true;
                self.run_web(env, true);
                self.player_changed(env, p);
                self.notify(env, MAIN);
            }
            Ev::Stop => {
                self.visible = false;
                self.run_web(env, false);
                cancel(Timer::Tick);
                art::trim();
            }
            Ev::Timer(Timer::Tick) => self.tick(env, p),
            Ev::Timer(Timer::Suggest) => self.fetch_search(true),
            Ev::Timer(Timer::Settle) => self.fetch_search(false),
            Ev::Timer(_) => {
                if !self.now_open {
                    show(env, self.view(env, id::NOW), false);
                    self.tick(env, p);
                }
            }
            Ev::Back => self.back(env),
            Ev::Click(id) => self.click(env, id, p),
            Ev::Item(id::LIST, pos) => self.open_row(env, pos, p),
            Ev::Item(_, pos) => match self.panel {
                Panel::Queue => p.play_at(env, pos),
                _ => {
                    if let Some(ms) = self.lyric_lines().get(pos).and_then(|l| l.time_ms) {
                        p.command(env, Cmd::Seek(ms as i64));
                    }
                }
            },
            Ev::LongItem(list, pos, view) => self.row_menu(env, list, pos, view, p),
            Ev::Menu(item) => self.menu(env, item, p),
            Ev::Search(q) => {
                self.hide_keyboard(env);
                self.typed(env, &q);
                recent::add(&searches(), &self.query);
                if !self.complete && matches!(self.page, Some(Page::Search(_))) {
                    self.fetch_search(false);
                }
            }
            Ev::Typed(q) => self.typed(env, &q),
            Ev::Found(search, quick, result) => self.found(env, search, quick, result),
            Ev::Profiles(result) => self.profiles_arrived(env, result),
            Ev::SeekDrag(ms) => {
                self.dragging = true;
                set_text(env, self.view(env, id::TIME_NOW), &clock(ms as i64));
            }
            Ev::SeekDone(ms) => {
                self.dragging = false;
                p.command(env, Cmd::Seek(ms as i64));
            }
            Ev::Page(url) => self.web_page(env, &url),
            Ev::Rows(load, result) if load == self.load => self.rows_loaded(env, result),
            Ev::NearEnd => self.fetch_more(),
            Ev::More(load, token, result) => {
                if load == self.load && self.next.as_ref() == Some(&token) {
                    self.more_loaded(env, result);
                }
            }
            Ev::Rest(list, tracks) => {
                if p.list == list {
                    p.extend(env, tracks);
                }
            }
            Ev::Radio(seed, tracks) => {
                if p.queue.len() == 1 && p.track().is_some_and(|t| t.id == seed) {
                    p.extend(env, tracks);
                }
            }
            Ev::Lyrics(id, data) => {
                if p.track().is_some_and(|t| t.id == id) {
                    self.lyrics = Some((id, data));
                    self.render_panel(env, p);
                    self.tick(env, p);
                }
            }
            Ev::Session(health, announce) => self.session_checked(env, health, announce),
            Ev::Saved(id, ok) => {
                toast(env, &text(env, if ok { string::SAVED } else { string::SAVE_FAILED }));
                if self.page == Some(Page::Tab(Tab::Offline)) {
                    self.open(env, Page::Tab(Tab::Offline), true);
                }
                if p.track().is_some_and(|t| t.id == id) {
                    self.render_now(env, p);
                }
            }
            Ev::Art(url) => self.art_arrived(env, &url, p),
            _ => {}
        }
    }

    fn create(&mut self, env: Env, act: Global, p: &mut Player) {
        settings::dress(env, act.obj());
        call!(env, &act, "android/app/Activity.setContentView(I)V", layout::MAIN);
        call!(env, &act, "android/app/Activity.setVolumeControlStream(I)V", 3);
        self.act = Some(act);
        let on = env.own("On", 0);
        let buttons = [
            id::ACCOUNT, id::STATUS, id::MINI, id::MINI_PLAY, id::MINI_NEXT, id::NOW_CLOSE, id::NOW_SLEEP, id::NOW_LIKE, id::NOW_SAVE,
            id::NOW_LYRICS, id::NOW_QUEUE, id::NOW_ART, id::HEAD_SHUFFLE, id::HEAD_PLAY, id::HEAD_CLEAR,
            id::SEARCH,
            id::SHUFFLE, id::PREV, id::PLAY, id::NEXT, id::REPEAT,
        ];
        for id in buttons.into_iter().chain(TABS.map(|t| t.0)) {
            let v = self.view(env, id);
            call!(env, v, "android/view/View.setOnClickListener(Landroid/view/View$OnClickListener;)V", on);
        }
        let v = self.view(env, id::SEARCH);
        call!(env, v, "android/view/View.setOnTouchListener(Landroid/view/View$OnTouchListener;)V", on);
        let adapters = [MAIN, PANEL].map(|i| env.global(env.own("Rows", i)));
        for (list, adapter) in [id::LIST, id::PANEL].into_iter().zip(&adapters) {
            let v = self.view(env, list);
            call!(env, v, "android/widget/ListView.setAdapter(Landroid/widget/ListAdapter;)V", adapter);
            call!(
                env,
                v,
                "android/widget/AdapterView.setOnItemClickListener(Landroid/widget/AdapterView$OnItemClickListener;)V",
                on
            );
            call!(
                env,
                v,
                "android/widget/AdapterView.setOnItemLongClickListener(Landroid/widget/AdapterView$OnItemLongClickListener;)V",
                on
            );
        }
        self.adapters = Some(adapters);
        call!(
            env,
            self.view(env, id::SEARCH),
            "android/widget/TextView.setOnEditorActionListener(Landroid/widget/TextView$OnEditorActionListener;)V",
            on
        );
        call!(
            env,
            self.view(env, id::SEARCH),
            "android/widget/TextView.addTextChangedListener(Landroid/text/TextWatcher;)V",
            on
        );
        call!(
            env,
            self.view(env, id::SEEK),
            "android/widget/SeekBar.setOnSeekBarChangeListener(Landroid/widget/SeekBar$OnSeekBarChangeListener;)V",
            on
        );
        if self.now_open {
            show(env, self.view(env, id::NOW), true);
        }
        match self.page.clone() {
            None => self.open(env, Page::Tab(Tab::Home), false),
            Some(_) => self.render_rows(env),
        }
        self.render_panel(env, p);
    }

    // ---- Search as you type ----

    fn typed(&mut self, env: Env, text: &str) {
        let q = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let searching = matches!(self.stack.first().map(|s| &s.0).or(self.page.as_ref()), Some(Page::Search(_)));
        if q.chars().count() < 2 {
            self.leave_search();
            if searching && q.is_empty() {
                self.stack.clear();
                if !self.open_recent(env) {
                    self.open(env, Page::Tab(Tab::Home), false);
                }
            }
            return;
        }
        if q != self.query {
            self.start_search(env, q);
            later(Timer::Suggest, SUGGEST_MS);
            later(Timer::Settle, SETTLE_MS);
        }
    }

    /// List earlier searches, if there are any. The page under them comes back with Back, unless
    /// it was a search.
    fn open_recent(&mut self, env: Env) -> bool {
        self.past = recent::list(&searches());
        if self.past.is_empty() {
            return false;
        }
        self.load += 1;
        self.retry = false;
        let rows = std::mem::take(&mut self.rows);
        let next = self.next.take();
        if let Some(page) = self.page.take().filter(|p| !matches!(p, Page::Search(_))) {
            let list = self.view(env, id::LIST);
            let at = call!(env, list, "android/widget/AdapterView.getFirstVisiblePosition()I").int();
            self.stack.push((page, rows, next, at));
        }
        self.page = Some(Page::Recent);
        self.render_rows(env);
        call!(env, self.view(env, id::LIST), "android/widget/ListView.setSelection(I)V", 0);
        true
    }

    /// Forget the query and ignore whatever is still on its way.
    fn leave_search(&mut self) {
        cancel(Timer::Suggest);
        cancel(Timer::Settle);
        self.query.clear();
        self.search += 1;
        self.suggested = self.search;
        self.complete = false;
    }

    /// Switch to results for `q`, keeping the previous ones on screen until better ones arrive.
    fn start_search(&mut self, env: Env, q: String) {
        self.load += 1;
        self.search += 1;
        self.complete = false;
        self.retry = false;
        self.query = q.clone();
        let refining = self.stack.is_empty() && matches!(self.page, Some(Page::Search(_)));
        self.stack.clear();
        self.page = Some(Page::Search(q));
        self.next = None;
        if !refining {
            self.rows.clear();
            self.render_rows(env);
        }
        if self.rows.is_empty() {
            self.status(env, string::LOADING);
        }
    }

    fn fetch_search(&mut self, quick: bool) {
        if self.query.is_empty() {
            return;
        }
        if !quick {
            cancel(Timer::Suggest);
            cancel(Timer::Settle);
        }
        let (q, search) = (self.query.clone(), self.search);
        thread::spawn(move || {
            let agent = innertube::make_agent();
            let cookie = session::cookie();
            let cookie = cookie.as_deref();
            let visitor = fetch::visitor(cookie);
            let visitor = visitor.as_deref();
            let result = if quick {
                innertube::search_suggestions(&agent, &q, visitor, cookie)
            } else {
                innertube::search_songs(&agent, &q, visitor, cookie, 40)
            };
            post(Ev::Found(search, quick, result));
        });
    }

    fn found(&mut self, env: Env, search: u64, quick: bool, result: Result<Vec<ListRow>, String>) {
        let current = search == self.search;
        match result {
            // Suggestions for a slightly older query still beat an outdated list, but never go
            // backwards and never disturb complete results.
            Ok(rows) if quick => {
                if self.complete || search <= self.suggested || rows.is_empty() || self.query.is_empty() {
                    return;
                }
                if !self.stack.is_empty() {
                    return; // A result was opened meanwhile.
                }
                self.suggested = search;
                self.rows = rows;
                self.render_rows(env);
                call!(env, self.view(env, id::LIST), "android/widget/ListView.setSelection(I)V", 0);
            }
            Ok(songs) if current && self.stack.is_empty() => {
                self.complete = true;
                // Add below the suggestions already shown, so nothing moves under a finger.
                let keep = self.suggested == search;
                if !keep {
                    self.rows.clear();
                }
                for s in songs {
                    let ListRow::Track(t) = &s else { continue };
                    if !self.rows.iter().any(|r| matches!(r, ListRow::Track(x) if x.id == t.id)) {
                        self.rows.push(s);
                    }
                }
                self.render_rows(env);
                if !keep {
                    call!(env, self.view(env, id::LIST), "android/widget/ListView.setSelection(I)V", 0);
                }
            }
            Err(e) => {
                crate::jni::log(&format!("search: {e}"));
                if current && !quick && self.stack.is_empty() && self.suggested != search {
                    self.rows.clear();
                    self.render_rows(env);
                    self.retry = true;
                    self.status(env, string::LOAD_FAILED);
                }
            }
            _ => {}
        }
    }

    fn on_library(&self) -> bool {
        matches!(self.page, Some(Page::Tab(t)) if t != Tab::Home && t != Tab::Offline)
    }

    fn session_checked(&mut self, env: Env, health: Health, announce: bool) {
        match health {
            Health::SignedIn(name) => {
                self.expired = false;
                if announce {
                    toast(env, &name.unwrap_or_else(|| text(env, string::SIGNED_IN)));
                } else if self.on_library() && self.rows.is_empty() {
                    let page = self.page.clone().unwrap();
                    self.open(env, page, true); // It failed with the cookie that was just renewed.
                }
            }
            Health::Rejected => {
                let news = !std::mem::replace(&mut self.expired, true);
                if self.on_library() && self.rows.is_empty() {
                    self.status(env, string::SIGN_IN_AGAIN);
                } else if (news || announce) && self.visible {
                    toast(env, &text(env, string::SESSION_EXPIRED));
                }
            }
            Health::Unknown => {}
        }
    }

    // ---- Browsing ----

    fn open(&mut self, env: Env, page: Page, refresh: bool) {
        if let Page::Search(q) = page {
            self.start_search(env, q);
            return self.fetch_search(false);
        }
        self.load += 1;
        self.retry = false;
        self.rows.clear();
        self.next = None;
        self.page = Some(page.clone());
        if let Page::Tab(tab) = page {
            if let (false, Some((rows, next, age))) = (refresh, self.known(tab)) {
                self.rows = rows;
                self.next = next;
                self.render_rows(env);
                call!(env, self.view(env, id::LIST), "android/widget/ListView.setSelection(I)V", 0);
                if age < if tab == Tab::Home { HOME_FRESH } else { LIBRARY_FRESH } {
                    return;
                }
            }
        }
        if self.rows.is_empty() {
            self.render_rows(env);
            self.status(env, string::LOADING);
        }
        let load = self.load;
        let signed_in = innertube::load_cookie_header().is_some();
        match &page {
            Page::Tab(Tab::Offline) => {
                self.rows = fetch::offline_tracks().into_iter().map(ListRow::Track).collect();
                return self.render_rows(env);
            }
            Page::Recent => return self.render_rows(env),
            Page::Tab(Tab::Home) | Page::Collection(..) | Page::Search(_) => {}
            Page::Tab(_) if !signed_in => return self.status(env, string::SIGN_IN_HINT),
            Page::Tab(_) => {}
        }
        thread::spawn(move || {
            let agent = innertube::make_agent();
            let cookie = session::cookie();
            let cookie = cookie.as_deref();
            let visitor = fetch::visitor(cookie);
            let visitor = visitor.as_deref();
            let result = match page {
                Page::Search(_) | Page::Recent => return, // Handled by `fetch_search`.
                Page::Collection(id, _) => {
                    innertube::fetch_browse_page(&agent, BrowsePage::First(&id), visitor, cookie, false, PAGE_ROWS)
                }
                Page::Tab(t) => {
                    let (id, collections) = t.browse().unwrap();
                    innertube::fetch_browse_page(&agent, BrowsePage::First(id), visitor, cookie, collections, PAGE_ROWS)
                }
            };
            post(Ev::Rows(load, result));
        });
    }

    /// Whether the list on screen shows collections, for the engine's parser.
    fn collections(&self) -> bool {
        matches!(self.page, Some(Page::Tab(t)) if t.browse().is_some_and(|b| b.1))
    }

    fn fetch_more(&mut self) {
        let Some(token) = self.next.clone() else { return };
        let (load, collections) = (self.load, self.collections());
        thread::spawn(move || {
            let result = next_page(&token, collections);
            post(Ev::More(load, token, result));
        });
    }

    fn more_loaded(&mut self, env: Env, result: Listed) {
        match result {
            Ok((rows, next)) => {
                let key = |r: &ListRow| match r {
                    ListRow::Track(t) => t.id.clone(),
                    ListRow::Collection(c) => c.browse_id.clone(),
                };
                let mut known: HashSet<String> = self.rows.iter().map(key).collect();
                let before = self.rows.len();
                self.rows.extend(rows.into_iter().filter(|r| known.insert(key(r))));
                // A page without anything new would otherwise be asked for again and again.
                self.next = next.filter(|_| self.rows.len() > before);
                self.render_rows(env);
            }
            Err(e) => {
                crate::jni::log(&format!("more: {e}"));
                MORE.store(true, Ordering::Relaxed); // Asked again when scrolling goes on.
            }
        }
    }

    /// Rows of a tab seen before, in this run or an earlier one, with their age in seconds.
    fn known(&mut self, tab: Tab) -> Option<(Vec<ListRow>, Option<String>, i64)> {
        let (name, _) = tab.browse()?;
        let now = innertube::now_unix_i64();
        let loaded = self.loaded.get_or_insert_default();
        if !loaded.contains_key(&tab) {
            let (rows, next, age) = fetch::load_page(name)?;
            loaded.insert(tab, (rows, next, now.saturating_sub(age)));
        }
        let (rows, next, when) = &loaded[&tab];
        Some((rows.clone(), next.clone(), now.saturating_sub(*when)))
    }

    fn rows_loaded(&mut self, env: Env, result: Listed) {
        let refused = match &result {
            Ok((rows, _)) => rows.is_empty(),
            Err(e) => session::refused(e),
        };
        if self.on_library() {
            if refused {
                // A session that ended looks like an empty library: keep the rows we have and ask.
                session::suspicious();
                if self.expired || !self.rows.is_empty() {
                    if self.rows.is_empty() {
                        self.status(env, string::SIGN_IN_AGAIN);
                    }
                    return;
                }
            } else if result.is_ok() {
                self.expired = false;
            }
        }
        match result {
            Ok((rows, next)) => {
                if let Some(Page::Tab(t)) = &self.page {
                    if let Some((name, _)) = t.browse() {
                        fetch::save_page(name, &rows, &next);
                    }
                    let loaded = self.loaded.get_or_insert_default();
                    if rows.is_empty() {
                        loaded.remove(t);
                    } else {
                        loaded.insert(*t, (rows.clone(), next.clone(), innertube::now_unix_i64()));
                    }
                }
                let list = self.view(env, id::LIST);
                let at = call!(env, list, "android/widget/AdapterView.getFirstVisiblePosition()I").int();
                if !self.rows.is_empty() && at > 0 {
                    return; // Already scrolling through the previous rows; the new ones wait for the next visit.
                }
                self.rows = rows;
                self.next = next;
                self.render_rows(env);
                call!(env, self.view(env, id::LIST), "android/widget/ListView.setSelection(I)V", 0);
            }
            Err(e) => {
                crate::jni::log(&format!("load: {e}"));
                if !self.rows.is_empty() {
                    return; // The rows from last time are still useful.
                }
                self.retry = true;
                self.status(env, string::LOAD_FAILED);
            }
        }
    }

    fn render_rows(&mut self, env: Env) {
        MORE.store(self.next.is_some(), Ordering::Relaxed);
        let past = self.page == Some(Page::Recent);
        lock(&LISTS).cells[MAIN as usize] = if past {
            self.past.iter().cloned().map(Cell::Past).collect()
        } else {
            self.rows.iter()
            .map(|r| match r {
                ListRow::Track(t) => track_cell(t),
                ListRow::Collection(c) => Cell::Row {
                    id: String::new(),
                    title: c.title.clone(),
                    sub: c.subtitle.clone(),
                    time: "›".to_owned(), // opens a list instead of playing
                    art: art::url("", c.thumb_url.as_deref(), ROW_PX),
                },
            })
            .collect()
        };
        self.notify(env, MAIN);
        if self.rows.is_empty() && !past {
            self.status(
                env,
                match self.page {
                    Some(Page::Tab(Tab::Offline)) => string::OFFLINE_EMPTY,
                    Some(Page::Search(_)) => string::NO_RESULTS,
                    _ => string::EMPTY,
                },
            );
        } else {
            show(env, self.view(env, id::STATUS), false);
        }
        let title = match &self.page {
            Some(Page::Collection(_, title)) => Some(title.clone()),
            Some(Page::Recent) => Some(text(env, string::RECENT)),
            _ => None,
        };
        show(env, self.view(env, id::HEAD), title.is_some());
        if let Some(title) = title {
            set_text(env, self.view(env, id::HEAD_TITLE), &title);
            show(env, self.view(env, id::HEAD_CLEAR), past);
            let songs = self.rows.iter().any(|r| matches!(r, ListRow::Track(_)));
            show(env, self.view(env, id::HEAD_SHUFFLE), songs);
            show(env, self.view(env, id::HEAD_PLAY), songs);
        }
        let root = self.stack.first().map(|s| &s.0).or(self.page.as_ref());
        for (view, tab) in TABS {
            let on = root == Some(&Page::Tab(tab));
            let v = self.view(env, view);
            set_color(env, v, if on { color::ACCENT } else { color::DIM });
            call!(env, v, "android/view/View.setSelected(Z)V", on);
        }
    }

    fn status(&self, env: Env, msg: i32) {
        let v = self.view(env, id::STATUS);
        set_text(env, v, &text(env, msg));
        show(env, v, true);
    }

    fn open_row(&mut self, env: Env, pos: usize, p: &mut Player) {
        if self.page == Some(Page::Recent) {
            let Some(q) = self.past.get(pos).cloned() else { return };
            self.hide_keyboard(env);
            recent::add(&searches(), &q);
            self.start_search(env, q.clone());
            set_text(env, self.view(env, id::SEARCH), &q);
            return self.fetch_search(false);
        }
        if let Some(Page::Search(q)) = &self.page {
            recent::add(&searches(), q); // It found something.
        }
        match self.rows.get(pos).cloned() {
            Some(ListRow::Collection(c)) => {
                self.hide_keyboard(env);
                cancel(Timer::Suggest);
                cancel(Timer::Settle);
                let list = self.view(env, id::LIST);
                let at = call!(env, list, "android/widget/AdapterView.getFirstVisiblePosition()I").int();
                let rows = std::mem::take(&mut self.rows);
                self.stack.push((self.page.clone().unwrap(), rows, self.next.take(), at));
                self.open(env, Page::Collection(c.browse_id, c.title), false);
            }
            Some(ListRow::Track(t)) => {
                self.hide_keyboard(env);
                // One song from search or home starts a radio; lists play in order.
                if matches!(self.page, Some(Page::Search(_) | Page::Tab(Tab::Home))) {
                    let seed = t.id.clone();
                    p.play_list(env, vec![t], 0);
                    thread::spawn(move || {
                        let cookie = session::cookie();
                        let visitor = fetch::visitor(cookie.as_deref());
                        let agent = innertube::make_agent();
                        match innertube::fetch_radio(&agent, &seed, visitor.as_deref(), cookie.as_deref()) {
                            Ok(tracks) => post(Ev::Radio(seed, tracks)),
                            Err(e) => crate::jni::log(&format!("radio: {e}")),
                        }
                    });
                } else {
                    self.play_page(env, songs(&self.rows[..pos]).len(), p);
                }
            }
            None => {}
        }
    }

    /// Play the songs of this page and of those not loaded yet.
    fn play_page(&self, env: Env, at: usize, p: &mut Player) {
        p.play_list(env, songs(&self.rows), at);
        if let Some(token) = self.next.clone() {
            let list = p.list;
            thread::spawn(move || post(Ev::Rest(list, rest(token))));
        }
    }

    fn back(&mut self, env: Env) {
        if self.web.is_some() {
            self.close_web(env);
        } else if self.now_open {
            self.set_now(env, false);
        } else if let Some((page, rows, next, at)) = self.stack.pop() {
            self.load += 1;
            self.retry = false;
            if rows.is_empty() {
                return self.open(env, page, false); // It was still loading.
            }
            self.page = Some(page);
            self.rows = rows;
            self.next = next;
            self.render_rows(env);
            call!(env, self.view(env, id::LIST), "android/widget/ListView.setSelection(I)V", at);
        } else if matches!(self.page, Some(Page::Search(_) | Page::Recent)) {
            self.leave_search();
            self.page = Some(Page::Tab(Tab::Home)); // Before clearing the box, which reports back.
            set_text(env, self.view(env, id::SEARCH), "");
            self.open(env, Page::Tab(Tab::Home), false);
        } else if let Some(act) = &self.act {
            call!(env, act, "android/app/Activity.moveTaskToBack(Z)Z", true);
        }
    }

    fn click(&mut self, env: Env, view: i32, p: &mut Player) {
        if let Some((_, tab)) = TABS.iter().find(|t| t.0 == view) {
            let again = self.stack.is_empty() && self.page == Some(Page::Tab(*tab));
            self.stack.clear();
            self.hide_keyboard(env);
            self.leave_search();
            self.page = Some(Page::Tab(*tab)); // Before clearing the box, which reports back.
            set_text(env, self.view(env, id::SEARCH), "");
            return self.open(env, Page::Tab(*tab), again);
        }
        match view {
            id::STATUS if self.expired && self.on_library() => self.open_web(env),
            id::STATUS => {
                if let (true, Some(page)) = (self.retry, self.page.clone()) {
                    self.open(env, page, true);
                } else if self.on_library() && innertube::load_cookie_header().is_none()
                {
                    self.open_web(env);
                }
            }
            id::ACCOUNT => self.account_menu(env),
            id::MINI => {
                self.set_now(env, true);
                self.render_now(env, p); // Now the like button matters.
                self.tick(env, p); // While paused nothing else would place the seek bar.
            }
            id::NOW_CLOSE => self.set_now(env, false),
            id::MINI_PLAY | id::PLAY => p.command(env, Cmd::Toggle),
            id::MINI_NEXT | id::NEXT => p.command(env, Cmd::Next),
            id::PREV => p.command(env, Cmd::Prev),
            id::SHUFFLE => p.toggle_shuffle(env),
            id::SEARCH => {
                if self.query.is_empty() && self.page != Some(Page::Recent) && !self.now_open {
                    self.open_recent(env);
                }
            }
            id::HEAD_CLEAR => {
                recent::clear(&searches());
                self.back(env);
            }
            id::HEAD_PLAY | id::HEAD_SHUFFLE => {
                let n = songs(&self.rows).len();
                if n > 0 {
                    let shuffle = view == id::HEAD_SHUFFLE;
                    self.play_page(env, if shuffle { crate::player::random(n) } else { 0 }, p);
                    if shuffle {
                        p.toggle_shuffle(env);
                    }
                }
            }
            id::REPEAT => p.cycle_repeat(env),
            id::NOW_SLEEP => self.sleep_menu(env, p),
            id::NOW_LYRICS => self.toggle_panel(env, Panel::Lyrics, p),
            id::NOW_QUEUE => self.toggle_panel(env, Panel::Queue, p),
            id::NOW_LIKE if self.expired || innertube::load_cookie_header().is_none() => self.open_web(env),
            id::NOW_LIKE => p.command(env, Cmd::Like),
            id::NOW_SAVE => {
                if let Some(mut t) = p.track().cloned() {
                    if t.duration.is_empty() {
                        t.duration = clock(p.duration(env));
                    }
                    self.save(env, t);
                    self.render_now(env, p);
                }
            }
            _ => {}
        }
    }

    // ---- Menus ----

    fn popup(&self, env: Env, anchor: Obj, items: &[(i32, i32)]) {
        let items: Vec<_> = items.iter().map(|(id, label)| (*id, text(env, *label))).collect();
        self.popup_text(env, anchor, &items);
    }

    fn popup_text(&self, env: Env, anchor: Obj, items: &[(i32, String)]) {
        let Some(act) = &self.act else { return };
        let m = new!(env, "android/widget/PopupMenu(Landroid/content/Context;Landroid/view/View;)V", act, anchor);
        let menu = call!(env, m, "android/widget/PopupMenu.getMenu()Landroid/view/Menu;").obj();
        for (id, label) in items {
            call!(
                env,
                menu,
                "android/view/Menu.add(IIILjava/lang/CharSequence;)Landroid/view/MenuItem;",
                0,
                *id,
                0,
                env.str(label)
            );
        }
        call!(
            env,
            m,
            "android/widget/PopupMenu.setOnMenuItemClickListener(Landroid/widget/PopupMenu$OnMenuItemClickListener;)V",
            env.own("On", 0)
        );
        call!(env, m, "android/widget/PopupMenu.show()V");
    }

    /// Profiles of the signed-in account, the active one ticked, then sign in or out and settings.
    fn account_menu(&self, env: Env) {
        let signed_in = innertube::load_cookie_header().is_some();
        let active = auth::load_selected_profile();
        let mut items: Vec<(i32, String)> = Vec::new();
        for (i, p) in self.profiles.iter().enumerate() {
            let on = active.page_id == p.page_id && active.authuser == p.authuser;
            let mut label = if on { format!("✓  {}", p.name) } else { p.name.clone() };
            let detail = if p.handle.is_empty() { &p.byline } else { &p.handle };
            if !detail.is_empty() {
                label += &format!("  ·  {detail}");
            }
            items.push((menu::PROFILE + i as i32, label));
        }
        if signed_in && !self.expired && self.profiles.is_empty() {
            items.push((menu::PROFILES, text(env, string::PROFILES)));
        }
        if !signed_in || self.expired {
            items.push((menu::SIGN_IN, text(env, string::SIGN_IN)));
        }
        if signed_in {
            items.push((menu::SIGN_OUT, text(env, string::SIGN_OUT)));
        }
        items.push((menu::SETTINGS, text(env, string::SETTINGS)));
        self.popup_text(env, self.view(env, id::ACCOUNT), &items);
    }

    fn settings_menu(&self, env: Env, p: &Player) {
        let mut items = vec![(menu::LANGUAGE, text(env, string::LANGUAGE))];
        let mb = settings::cached(&p.loaded()) / 1_000_000;
        if mb > 0 {
            items.push((menu::CLEAR, text(env, string::CLEAR_CACHE).replace("%s", &mb.to_string())));
        }
        self.popup_text(env, self.view(env, id::ACCOUNT), &items);
    }

    fn language_menu(&self, env: Env) {
        let chosen = settings::language();
        let phone = text(env, string::LANGUAGE_PHONE);
        let items: Vec<_> = std::iter::once(("", phone.as_str()))
            .chain(settings::LANGUAGES)
            .zip(menu::LANGUAGES..)
            .map(|((tag, name), id)| (id, if tag == chosen { format!("✓  {name}") } else { name.to_owned() }))
            .collect();
        self.popup_text(env, self.view(env, id::ACCOUNT), &items);
    }

    fn set_language(&self, env: Env, i: usize, p: &mut Player) {
        let tag = i.checked_sub(1).map_or("", |i| settings::LANGUAGES[i].0);
        if tag == settings::language() {
            return;
        }
        settings::set_language(env, tag);
        p.dirty = true; // For the notification.
        if let Some(act) = &self.act {
            call!(env, act, "android/app/Activity.recreate()V");
        }
    }

    fn sleep_menu(&self, env: Env, p: &Player) {
        let mut items = Vec::new();
        if p.sleeping().is_some() {
            let off = match p.sleep_minutes(env) {
                Some(n) => text(env, string::SLEEP_LEFT).replace("%s", &n.to_string()),
                None => text(env, string::SLEEP_OFF),
            };
            items.push((menu::SLEEP_OFF, off));
        }
        items.push((menu::SLEEP_SONG, text(env, string::SLEEP_SONG)));
        items.extend([15, 30, 45, 60].map(|n| (menu::SLEEP + n, format!("{n} min"))));
        self.popup_text(env, self.view(env, id::NOW_SLEEP), &items);
    }

    fn profiles_arrived(&mut self, env: Env, result: Result<Vec<AccountProfile>, String>) {
        match result {
            Ok(list) => {
                self.profiles = list;
                let same = |p: &SelectedProfile| {
                    self.profiles.iter().any(|n| n.page_id == p.page_id && n.authuser == p.authuser)
                };
                if let Some(p) = self.previous.take().filter(same) {
                    if auth::save_selected_profile(&p).is_ok() {
                        toast(env, p.name.as_deref().unwrap_or_default());
                        return self.identity_changed(env);
                    }
                }
            }
            Err(e) => {
                // Still offer to sign out.
                crate::jni::log(&format!("profiles: {e}"));
                toast(env, &text(env, string::PROFILES_FAILED));
            }
        }
        if self.visible && self.act.is_some() && innertube::load_cookie_header().is_some() {
            self.account_menu(env);
        }
    }

    /// Everything account-specific on screen is stale now.
    /// Show the Liked tab from the network the next time it is opened.
    pub fn likes_changed(&mut self) {
        let _ = self.known(Tab::Liked);
        if let Some(l) = self.loaded.as_mut().and_then(|l| l.get_mut(&Tab::Liked)) {
            l.2 = 0;
        }
    }

    fn identity_changed(&mut self, env: Env) {
        self.loaded = None;
        like::forget();
        fetch::forget_pages();
        let page = match self.stack.first().map(|s| s.0.clone()).or(self.page.clone()) {
            Some(Page::Tab(t)) => Page::Tab(t),
            _ => Page::Tab(Tab::Home),
        };
        self.stack.clear();
        self.leave_search();
        self.page = Some(page.clone());
        set_text(env, self.view(env, id::SEARCH), "");
        self.open(env, page, true);
    }

    fn row_menu(&mut self, env: Env, list: i32, pos: usize, view: Global, p: &Player) {
        if list == id::LIST && self.page == Some(Page::Recent) {
            self.forget = self.past.get(pos).cloned();
            return self.popup(env, view.obj(), &[(menu::FORGET, string::FORGET)]);
        }
        let track = if list == id::LIST {
            match self.rows.get(pos) {
                Some(ListRow::Track(t)) => t.clone(),
                _ => return,
            }
        } else {
            match p.queue.get(pos) {
                Some(t) if self.panel == Panel::Queue => t.clone(),
                _ => return,
            }
        };
        let offline = if fetch::is_offline(&track.id) {
            (menu::UNSAVE, string::UNSAVE)
        } else {
            (menu::SAVE, string::SAVE)
        };
        if list == id::LIST {
            let items = [(menu::PLAY_NEXT, string::PLAY_NEXT), (menu::ADD, string::ADD_QUEUE), offline];
            self.popup(env, view.obj(), &items);
        } else if pos == p.pos {
            self.popup(env, view.obj(), &[offline]);
        } else {
            self.popup(env, view.obj(), &[(menu::REMOVE, string::REMOVE_QUEUE), offline]);
        }
        self.target = Some((track, pos));
    }

    fn menu(&mut self, env: Env, item: i32, p: &mut Player) {
        if item == menu::SIGN_OUT {
            let _ = auth::delete_cookie();
            fetch::forget_visitor();
            self.profiles.clear();
            self.expired = false;
            toast(env, &text(env, string::SIGNED_OUT));
            return self.identity_changed(env);
        }
        if item >= menu::PROFILE {
            let Some(profile) = self.profiles.get((item - menu::PROFILE) as usize).cloned() else { return };
            let selected = SelectedProfile {
                page_id: profile.page_id,
                authuser: profile.authuser,
                name: Some(profile.name.clone()),
            };
            if let Err(e) = auth::save_selected_profile(&selected) {
                crate::jni::log(&format!("profile: {e}"));
                return toast(env, &text(env, string::PROFILES_FAILED));
            }
            toast(env, &profile.name);
            return self.identity_changed(env);
        }
        match item {
            menu::PROFILES => {
                toast(env, &text(env, string::LOADING));
                return load_profiles();
            }
            menu::SIGN_IN => return self.open_web(env),
            menu::SETTINGS => return self.settings_menu(env, p),
            menu::LANGUAGE => return self.language_menu(env),
            menu::CLEAR => {
                settings::clear_cached(&p.loaded());
                return toast(env, &text(env, string::CLEARED));
            }
            menu::LANGUAGES.. => return self.set_language(env, (item - menu::LANGUAGES) as usize, p),
            _ => {}
        }
        if item >= menu::SLEEP_OFF {
            let msg = match item {
                menu::SLEEP_OFF => {
                    p.set_sleep(env, None);
                    return;
                }
                menu::SLEEP_SONG => {
                    p.set_sleep(env, Some(Sleep::SongEnd));
                    text(env, string::SLEEP_AFTER)
                }
                _ => {
                    let minutes = item - menu::SLEEP;
                    p.sleep_in(env, minutes as i64);
                    text(env, string::SLEEP_IN).replace("%s", &minutes.to_string())
                }
            };
            return toast(env, &msg);
        }
        if item == menu::FORGET {
            let Some(q) = self.forget.take() else { return };
            recent::remove(&searches(), &q);
            self.past.retain(|s| *s != q);
            if self.page == Some(Page::Recent) {
                if self.past.is_empty() { self.back(env) } else { self.render_rows(env) }
            }
            return;
        }
        let Some((track, pos)) = self.target.take() else { return };
        match item {
            menu::PLAY_NEXT => p.insert_next(env, track),
            menu::ADD => p.push(env, track),
            menu::REMOVE => {
                if p.queue.get(pos).is_some_and(|t| t.id == track.id) {
                    p.remove(env, pos);
                }
            }
            _ => {
                self.save(env, track);
                self.render_now(env, p);
            }
        }
    }

    /// Toggle the offline copy.
    fn save(&mut self, env: Env, track: Track) {
        if fetch::is_offline(&track.id) {
            fetch::remove_offline(&track.id);
            if self.page == Some(Page::Tab(Tab::Offline)) {
                self.open(env, Page::Tab(Tab::Offline), true);
            }
            return;
        }
        toast(env, &text(env, string::SAVING));
        thread::spawn(move || {
            let r = fetch::save_offline(&track);
            if let Err(e) = &r {
                crate::jni::log(&format!("save: {e}"));
            }
            post(Ev::Saved(track.id, r.is_ok()));
        });
    }

    fn hide_keyboard(&self, env: Env) {
        let v = self.view(env, id::SEARCH);
        if v.is_null() {
            return;
        }
        let token = call!(env, v, "android/view/View.getWindowToken()Landroid/os/IBinder;").obj();
        call!(
            env,
            system_service(env, "input_method"),
            "android/view/inputmethod/InputMethodManager.hideSoftInputFromWindow(Landroid/os/IBinder;I)Z",
            token,
            0
        );
        call!(env, v, "android/view/View.clearFocus()V");
    }

    // ---- Now playing ----

    fn set_now(&mut self, env: Env, open: bool) {
        self.now_open = open;
        let now = self.view(env, id::NOW);
        let height = call!(env, self.view(env, id::ROOT), "android/view/View.getHeight()I").int() as f32;
        if open {
            call!(env, now, "android/view/View.setTranslationY(F)V", height);
            show(env, now, true);
            self.hide_keyboard(env);
        }
        // Hide what is underneath from screen readers.
        let hidden = if open { 4 } else { 0 };
        call!(env, self.view(env, id::BROWSE), "android/view/View.setImportantForAccessibility(I)V", hidden);
        let a = call!(env, now, "android/view/View.animate()Landroid/view/ViewPropertyAnimator;").obj();
        call!(
            env,
            a,
            "android/view/ViewPropertyAnimator.translationY(F)Landroid/view/ViewPropertyAnimator;",
            if open { 0.0 } else { height }
        );
        call!(env, a, "android/view/ViewPropertyAnimator.setDuration(J)Landroid/view/ViewPropertyAnimator;", 240i64);
        call!(
            env,
            a,
            "android/view/ViewPropertyAnimator.setInterpolator(Landroid/animation/TimeInterpolator;)Landroid/view/ViewPropertyAnimator;",
            new!(env, "android/view/animation/DecelerateInterpolator(F)V", 2.0f32)
        );
        call!(
            env,
            a,
            "android/view/ViewPropertyAnimator.withEndAction(Ljava/lang/Runnable;)Landroid/view/ViewPropertyAnimator;",
            runnable(Timer::Closed)
        );
    }

    fn toggle_panel(&mut self, env: Env, panel: Panel, p: &mut Player) {
        self.panel = if self.panel == panel { Panel::Art } else { panel };
        self.render_panel(env, p);
        if self.panel == Panel::Queue {
            let v = self.view(env, id::PANEL);
            call!(env, v, "android/widget/ListView.setSelection(I)V", (p.pos as i32 - 1).max(0));
        }
        self.tick(env, p);
    }

    fn lyric_lines(&self) -> &[innertube::LyricLine] {
        match &self.lyrics {
            Some((_, Some(d))) => &d.lines,
            _ => &[],
        }
    }

    fn render_panel(&mut self, env: Env, p: &mut Player) {
        if self.act.is_none() {
            return;
        }
        self.line = None;
        let mut status = None;
        let cells = match self.panel {
            Panel::Art => Vec::new(),
            Panel::Queue => p.queue.iter().map(track_cell).collect(),
            Panel::Lyrics => {
                let current = p.track().map(|t| t.id.clone());
                if self.lyrics.as_ref().map(|l| &l.0) != current.as_ref() {
                    self.lyrics = None;
                    status = Some(string::LOADING);
                    if let Some(t) = p.track().cloned() {
                        load_lyrics(t);
                    }
                } else if self.lyric_lines().is_empty() {
                    status = Some(string::NO_LYRICS);
                }
                self.lyric_lines().iter().map(|l| Cell::Line { text: l.text.clone(), on: false }).collect()
            }
        };
        lock(&LISTS).cells[PANEL as usize] = cells;
        self.notify(env, PANEL);
        if self.panel == Panel::Lyrics {
            call!(env, self.view(env, id::PANEL), "android/widget/ListView.setSelection(I)V", 0);
        }
        show(env, self.view(env, id::PANEL), self.panel != Panel::Art);
        show(env, self.view(env, id::NOW_ART), self.panel == Panel::Art);
        let v = self.view(env, id::PANEL_STATUS);
        show(env, v, status.is_some());
        if let Some(s) = status {
            set_text(env, v, &text(env, s));
        }
        lit(env, self.view(env, id::NOW_LYRICS), self.panel == Panel::Lyrics);
        lit(env, self.view(env, id::NOW_QUEUE), self.panel == Panel::Queue);
    }

    /// Song, queue or play state changed.
    pub fn player_changed(&mut self, env: Env, p: &mut Player) {
        if self.act.is_none() || !self.visible {
            return;
        }
        let id = p.track().map_or(String::new(), |t| t.id.clone());
        let new_song = std::mem::replace(&mut lock(&LISTS).playing, id.clone()) != id;
        if new_song {
            self.notify(env, MAIN);
        }
        self.render_now(env, p);
        let stale_lyrics = self.lyrics.as_ref().is_some_and(|l| l.0 != id);
        if self.panel == Panel::Queue || (self.panel == Panel::Lyrics && (new_song || stale_lyrics)) {
            self.render_panel(env, p);
        }
        self.tick(env, p);
    }

    fn render_now(&mut self, env: Env, p: &Player) {
        let Some(t) = p.track() else { return };
        if self.act.is_none() {
            return;
        }
        show(env, self.view(env, id::MINI), true);
        for (title, sub, art_view, px) in [
            (id::MINI_TITLE, id::MINI_SUB, id::MINI_ART, ROW_PX),
            (id::NOW_TITLE, id::NOW_SUB, id::NOW_ART, HERO_PX),
        ] {
            set_text(env, self.view(env, title), &t.title);
            set_text(env, self.view(env, sub), &t.artist);
            set_art(env, self.view(env, art_view), &art::url(&t.id, t.thumb_url.as_deref(), px));
        }
        let (icon, label) =
            if p.want { (drawable::IC_PAUSE, string::PAUSE) } else { (drawable::IC_PLAY, string::PLAY) };
        set_icon(env, self.view(env, id::MINI_PLAY), icon, label);
        set_icon(env, self.view(env, id::PLAY), icon, label);
        lit(env, self.view(env, id::SHUFFLE), p.shuffled());
        let repeat = self.view(env, id::REPEAT);
        let one = p.repeat == Repeat::One;
        set_icon(env, repeat, if one { drawable::IC_REPEAT_ONE } else { drawable::IC_REPEAT }, string::REPEAT);
        lit(env, repeat, p.repeat != Repeat::Off);
        lit(env, self.view(env, id::NOW_SLEEP), p.sleeping().is_some());
        if self.now_open && self.visible && innertube::load_cookie_header().is_some() {
            like::ask(&t.id);
        }
        let liked = like::get(&t.id) == Some(true);
        let (icon, label) =
            if liked { (drawable::IC_LIKED, string::UNLIKE) } else { (drawable::IC_LIKE, string::LIKE) };
        let v = self.view(env, id::NOW_LIKE);
        set_icon(env, v, icon, label);
        lit(env, v, liked);
        let saved = fetch::is_offline(&t.id);
        let (icon, label) =
            if saved { (drawable::IC_SAVED, string::UNSAVE) } else { (drawable::IC_SAVE, string::SAVE) };
        let v = self.view(env, id::NOW_SAVE);
        set_icon(env, v, icon, label);
        lit(env, v, saved);
        let dur = p.duration(env);
        for bar in [id::SEEK, id::MINI_BAR] {
            call!(env, self.view(env, bar), "android/widget/ProgressBar.setMax(I)V", dur.max(1) as i32);
        }
        set_text(env, self.view(env, id::TIME_END), &clock(dur));
    }

    /// Update the position and sleep until the next second or lyric line, whichever is first.
    /// Never scheduled while paused or off screen.
    fn tick(&mut self, env: Env, p: &Player) {
        cancel(Timer::Tick);
        if !self.visible || self.act.is_none() || p.track().is_none() {
            return;
        }
        let pos = p.position(env);
        let mut wait = 1000 - pos.rem_euclid(1000) + 5;
        if self.now_open {
            if !self.dragging {
                call!(env, self.view(env, id::SEEK), "android/widget/ProgressBar.setProgress(I)V", pos as i32);
                set_text(env, self.view(env, id::TIME_NOW), &clock(pos));
            }
            if self.panel == Panel::Lyrics {
                if let Some(next) = self.highlight(env, pos + LYRIC_LEAD_MS) {
                    wait = wait.min(next - pos - LYRIC_LEAD_MS).max(20);
                }
            }
        } else {
            call!(env, self.view(env, id::MINI_BAR), "android/widget/ProgressBar.setProgress(I)V", pos as i32);
        }
        if p.is_sounding() {
            later(Timer::Tick, wait);
        }
    }

    /// Mark the line sung at `at` and return when the following one starts.
    fn highlight(&mut self, env: Env, at: i64) -> Option<i64> {
        let Some((_, Some(data))) = &self.lyrics else { return None };
        if !data.synced {
            return None;
        }
        let time = |l: &innertube::LyricLine| l.time_ms.unwrap_or(0) as i64;
        let after = data.lines.partition_point(|l| time(l) <= at);
        let next = data.lines.get(after).map(time);
        let line = after.checked_sub(1);
        if line != self.line {
            self.line = line;
            for (i, c) in lock(&LISTS).cells[PANEL as usize].iter_mut().enumerate() {
                if let Cell::Line { on, .. } = c {
                    *on = Some(i) == line;
                }
            }
            self.notify(env, PANEL);
            if let Some(l) = line {
                let v = self.view(env, id::PANEL);
                let third = call!(env, v, "android/view/View.getHeight()I").int() / 3;
                call!(
                    env,
                    v,
                    "android/widget/AbsListView.smoothScrollToPositionFromTop(III)V",
                    l as i32,
                    third,
                    250
                );
            }
        }
        next
    }

    fn art_arrived(&mut self, env: Env, url: &str, p: &mut Player) {
        let hero = p.track().is_some_and(|t| art::url(&t.id, t.thumb_url.as_deref(), HERO_PX) == url);
        if hero {
            p.publish(env);
        }
        if !self.visible || self.act.is_none() {
            return;
        }
        let Some(bmp) = art::get(url) else { return };
        // The same cover can be in several rows, so walk each list instead of stopping at a match.
        let tag = env.str(url);
        let fill = |v: Obj| {
            let t = call!(env, v, "android/view/View.getTag()Ljava/lang/Object;").obj();
            if !t.is_null() && call!(env, tag, "java/lang/Object.equals(Ljava/lang/Object;)Z", t).bool() {
                call!(env, v, "android/widget/ImageView.setImageBitmap(Landroid/graphics/Bitmap;)V", &*bmp);
            }
        };
        fill(self.view(env, id::MINI_ART));
        fill(self.view(env, id::NOW_ART));
        for list in [id::LIST, id::PANEL] {
            let v = self.view(env, list);
            for i in 0..call!(env, v, "android/view/ViewGroup.getChildCount()I").int() {
                env.frame(|| {
                    let row = call!(env, v, "android/view/ViewGroup.getChildAt(I)Landroid/view/View;", i).obj();
                    let a = find(env, row, id::ROW_ART);
                    if !a.is_null() {
                        fill(a);
                    }
                });
            }
        }
    }

    // ---- Sign in ----
    //
    // Google offers no other way to sign in on a phone, so the system WebView is created for this
    // one page and destroyed as soon as the session cookie exists.

    fn open_web(&mut self, env: Env) {
        let Some(act) = &self.act else { return };
        let _ = env.error();
        let w = new!(env, "android/webkit/WebView(Landroid/content/Context;)V", act);
        if w.is_null() || env.error().is_some() {
            // Some systems without Google apps ship no WebView at all.
            return toast(env, &text(env, string::NO_WEBVIEW));
        }
        let s = call!(env, w, "android/webkit/WebView.getSettings()Landroid/webkit/WebSettings;").obj();
        call!(env, s, "android/webkit/WebSettings.setJavaScriptEnabled(Z)V", true);
        call!(env, s, "android/webkit/WebSettings.setDomStorageEnabled(Z)V", true);
        call!(env, s, "android/webkit/WebSettings.setAllowFileAccess(Z)V", false);
        call!(env, s, "android/webkit/WebSettings.setAllowContentAccess(Z)V", false);
        call!(
            env,
            w,
            "android/webkit/WebView.setWebViewClient(Landroid/webkit/WebViewClient;)V",
            env.own("Web", 0)
        );
        let holder = self.view(env, id::WEB);
        call!(env, holder, "android/view/ViewGroup.addView(Landroid/view/View;)V", w);
        show(env, holder, true);
        call!(env, w, "android/webkit/WebView.loadUrl(Ljava/lang/String;)V", env.str(LOGIN_URL));
        self.web = Some(env.global(w));
        self.run_web(env, true);
    }

    /// An unattended page keeps its timers and network going, even with the screen off.
    fn run_web(&self, env: Env, on: bool) {
        let Some(w) = &self.web else { return };
        if on {
            call!(env, w, "android/webkit/WebView.onResume()V");
            call!(env, w, "android/webkit/WebView.resumeTimers()V"); // shared by all WebViews
        } else {
            call!(env, w, "android/webkit/WebView.onPause()V");
            call!(env, w, "android/webkit/WebView.pauseTimers()V");
        }
    }

    fn close_web(&mut self, env: Env) {
        self.run_web(env, false);
        let Some(w) = self.web.take() else { return };
        let holder = self.view(env, id::WEB);
        call!(env, holder, "android/view/ViewGroup.removeAllViews()V");
        show(env, holder, false);
        call!(env, &w, "android/webkit/WebView.destroy()V");
        // The session now lives only in our own private file.
        let none: Obj = std::ptr::null_mut();
        call!(
            env,
            cookies(env),
            "android/webkit/CookieManager.removeAllCookies(Landroid/webkit/ValueCallback;)V",
            none
        );
        let storage = call_static!(env, "android/webkit/WebStorage.getInstance()Landroid/webkit/WebStorage;");
        call!(env, storage.obj(), "android/webkit/WebStorage.deleteAllData()V");
    }

    fn web_page(&mut self, env: Env, url: &str) {
        if self.web.is_none() || !url.starts_with("https://music.youtube.com/") {
            return;
        }
        let c = call!(
            env,
            cookies(env),
            "android/webkit/CookieManager.getCookie(Ljava/lang/String;)Ljava/lang/String;",
            env.str(innertube::ORIGIN_YTM)
        );
        let previous = auth::load_selected_profile(); // Saving a new session forgets it.
        if auth::save_cookie(&env.string(c.obj())).is_err() {
            return; // Not signed in yet.
        }
        self.previous = self.expired.then_some(previous).filter(|p| p.page_id.is_some());
        self.expired = false;
        self.close_web(env);
        fetch::forget_visitor();
        session::check(true); // First, so the requests below use the renewed cookie.
        self.identity_changed(env);
        // Shows the picker, because the music may live on another profile of this account.
        load_profiles();
    }
}

fn cookies(env: Env) -> Obj {
    call_static!(env, "android/webkit/CookieManager.getInstance()Landroid/webkit/CookieManager;").obj()
}

fn load_profiles() {
    thread::spawn(|| {
        let result = match session::cookie() {
            Some(cookie) => {
                let visitor = fetch::visitor(Some(&cookie));
                let web = CLIENTS[3];
                auth::fetch_account_profiles(
                    &innertube::make_agent(),
                    &cookie,
                    visitor.as_deref(),
                    web.user_agent,
                    web.client_id,
                    web.version,
                )
            }
            None => return,
        };
        post(Ev::Profiles(result));
    });
}

fn load_lyrics(track: Track) {
    thread::spawn(move || {
        let cookie = session::cookie();
        let visitor = fetch::visitor(cookie.as_deref());
        let data =
            innertube::fetch_lyrics_data(&innertube::make_agent(), &track, visitor.as_deref(), cookie.as_deref());
        post(Ev::Lyrics(track.id, data));
    });
}
