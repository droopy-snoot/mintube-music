use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
    MouseButton, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph};
use ratatui::Terminal;
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use unicode_width::UnicodeWidthStr;

use crate::audio::{AudioEngine, PlaybackSnapshot};
use crate::auth::{
    check_auth_status, delete_cookie, fetch_account_profiles, rotate_cookies, save_cookie,
    save_selected_profile, AccountProfile, AuthStatus, RotateResult, SelectedProfile,
};
use crate::bar::BarHandle;
use crate::browser_login::open_incognito_music;
use crate::i18n::{self, t, Lang};
use crate::img::decode_to_square_rgba;
use crate::likes::{Change, Likes, Sent};
use crate::innertube::{
    audio_cache_dir, cache_path, cached_audio_for, clearable_audio_in, download_track, ensure_visitor_data, fetch_browse_page, fetch_cover_bytes,
    fetch_liked, set_liked,
    fetch_lyrics_data, fetch_mini_cover_bytes, fetch_radio, invalidate_cached_url,
    list_local_downloads, load_cache, load_cookie_header, load_volume_pct, local_download_for,
    make_agent, prefetch_hls_to_cache, resolve_track, resolve_track_excluding, save_volume_pct,
    search_songs, search_suggestions, tidy_audio_cache, BrowsePage, CachedUrl, Collection, ListRow, LyricLine,
    LyricsData, ResolverCache, Track, CLIENTS,
};
use crate::sixel::{
    compute_art_geometry, compute_mini_side_px, encode_kitty, encode_sixel, encode_sixel_mini,
    kitty_delete_all, kitty_delete_id, query_cell_px, use_kitty_graphics,
};

const LOGO_BYTES: &[u8] = include_bytes!("../assets/mintube.png");
const BG_RGB: [u8; 3] = [0x13, 0x11, 0x15];

// Palette — refined studio obsidian + 3-step mint equalizer gradient
const BG: Color = Color::Rgb(0x13, 0x11, 0x15);
const SIDEBAR_BG: Color = Color::Rgb(0x17, 0x15, 0x1A);
const DOCK_BG: Color = Color::Rgb(0x14, 0x12, 0x17);
const SEL_BG: Color = Color::Rgb(0x25, 0x22, 0x2B);
const LINE_COL: Color = Color::Rgb(0x29, 0x25, 0x30);
const TRACK_COL: Color = Color::Rgb(0x36, 0x31, 0x40);
const FG: Color = Color::Rgb(0xF2, 0xF0, 0xF5);
const FG_SOFT: Color = Color::Rgb(0xA4, 0x9D, 0xAD);
const FG_DIM: Color = Color::Rgb(0x85, 0x7E, 0x8F);
const MINT_1: Color = Color::Rgb(0x14, 0xB8, 0xA6);
const MINT_2: Color = Color::Rgb(0x2D, 0xD4, 0xBF);
const MINT_3: Color = Color::Rgb(0x6E, 0xE7, 0xB7);
const WARN: Color = Color::Rgb(0xF5, 0x9E, 0x0B);
const ERR: Color = Color::Rgb(0xF8, 0x71, 0x71);

const SIDEBAR_WIDTH: u16 = 21;
const RIGHT_PANEL_WIDTH: u16 = 32;
const SPINNER: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
const EQ_GLYPHS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Home,
    Playlists,
    Fav,
    Albums,
    Artists,
    Search,
    Queue,
    Downloads,
}

const SOURCES: [Source; 8] = [
    Source::Home,
    Source::Playlists,
    Source::Fav,
    Source::Albums,
    Source::Artists,
    Source::Search,
    Source::Queue,
    Source::Downloads,
];

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Home => t("Home"),
            Self::Playlists => t("Playlists"),
            Self::Fav => t("Liked"),
            Self::Albums => t("Albums"),
            Self::Artists => t("Artists"),
            Self::Search => t("Search"),
            Self::Queue => t("Queue"),
            Self::Downloads => t("Downloads"),
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Self::Home => "⌂",
            Self::Playlists => "≡",
            Self::Fav => "♡",
            Self::Albums => "◎",
            Self::Artists => "♫",
            Self::Search => "⌕",
            Self::Queue => "▤",
            Self::Downloads => "↓",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Home => "1",
            Self::Playlists => "2",
            Self::Fav => "3",
            Self::Albums => "4",
            Self::Artists => "5",
            Self::Search => "6",
            Self::Queue => "7",
            Self::Downloads => "8",
        }
    }
    fn index(self) -> usize {
        SOURCES.iter().position(|s| *s == self).unwrap_or(0)
    }
    fn browse_info(self) -> Option<(&'static str, bool)> {
        match self {
            Self::Home => Some(("FEmusic_home", false)),
            Self::Playlists => Some(("FEmusic_liked_playlists", true)),
            Self::Fav => Some(("FEmusic_liked_videos", false)),
            Self::Albums => Some(("FEmusic_liked_albums", true)),
            Self::Artists => Some(("FEmusic_library_corpus_track_artists", true)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputMode {
    None,
    Search,
    Filter,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RepeatMode {
    Off,
    All,
    One,
}

/// When the sleep timer stops the music.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sleep {
    /// Minutes chosen, and the deadline on both clocks: the wall clock also counts the time
    /// the computer was suspended, the monotonic one cannot be set back.
    In(u64, SystemTime, Instant),
    EndOfSong,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Lyrics,
    UpNext,
}

struct SubView {
    title: String,
    rows: Rows,
    paging: Paging,
}

/// Where a loaded list goes on.
#[derive(Default)]
struct Paging {
    /// New for every loaded list, so that a late page cannot reach another one.
    id: u64,
    next: Option<String>,
    loading: bool,
    collections: bool,
}

/// Shared, so that a frame can hold the list on screen without copying it.
type Rows = Arc<Vec<ListRow>>;

/// Rows and the token of the page after them.
type Listed = Result<(Vec<ListRow>, Option<String>), String>;

struct StreamMeta {
    itag: i64,
}

#[derive(Clone)]
enum EncodedArt {
    Sixel(String),
    Kitty(crate::img::RgbaImage),
}

enum BgEvent {
    Loaded {
        source: Source,
        sub_title: Option<String>,
        open_seq: u64,
        result: Listed,
    },
    /// A further page of the list with this id.
    More(u64, Listed),
    /// Songs of the pages not loaded yet, for the queue with this number.
    Rest(u64, Vec<Track>),
    Resolved {
        track: Track,
        result: Result<(CachedUrl, u128, bool), String>,
        auto_play: bool,
    },
    Lyrics(String, Option<LyricsData>),
    Cover(String, u32, EncodedArt, Option<EncodedArt>), // (id, side_px, hero, mini)
    MiniCover(String, EncodedArt),
    Media(MediaControlEvent),
    Downloaded(Result<String, String>),
    /// Whether a song is liked, for the profile with this number.
    LikeKnown(u64, String, Result<bool, String>),
    LikeSent(Change, Result<(), String>),
    AuthChecked {
        status: AuthStatus,
        rotated_cookie: Option<String>,
    },
    BrowserOpened(Result<&'static str, String>),
    LoginComplete {
        cookie: String,
        status: AuthStatus,
    },
    ProfilesLoaded(Result<Vec<AccountProfile>, String>),
    RadioLoaded(String, Result<Vec<Track>, String>),
    SearchFound {
        seq: u64,
        quick: bool,
        result: Result<Vec<ListRow>, String>,
    },
}

/// The open settings window.
struct Settings {
    row: usize,
    choice: Option<Lang>,
    cache_bytes: u64,
}

struct App {
    source: Source,
    input_mode: InputMode,
    search_query: String,
    live_query: String,
    recent: Vec<String>,
    recent_path: std::path::PathBuf,
    /// A recent search was picked from within the search box, so Enter runs it.
    recent_picked: bool,
    search_seq: u64,
    search_suggested: u64,
    search_complete: bool,
    suggest_due: Option<Instant>,
    settle_due: Option<Instant>,
    filter_text: String,
    show_help: bool,
    settings: Option<Settings>,
    /// Language, clear cache, close.
    last_settings_btns: [Rect; 3],
    show_login: bool,
    login_msg: String,
    login_err: bool,
    login_busy: bool,
    status_at: Instant,
    last_auth_row: Rect,
    /// Shuffle, previous, play or pause, next, repeat.
    last_controls: [Rect; 5],
    last_volume_bar: Rect,
    auth_hovered: bool,
    last_login_btns: [Rect; 4], // [Open Browser, Paste & Sign In, Refresh, Sign Out]
    last_login_close: Rect,
    profiles: Vec<AccountProfile>,
    profile_cursor: usize,
    profiles_loading: bool,
    last_profile_rows: Vec<(u16, usize)>,
    show_right: bool,
    right_tab: RightTab,
    lyrics_track_id: Option<String>,
    lyrics_lines: Vec<LyricLine>,
    lyrics_synced: bool,
    lyrics_auto_scroll: bool,
    lyrics_wrapped: Vec<(Option<u64>, String)>,
    lyrics_wrap_w: usize,
    lyrics_scroll: usize,
    logo_mini: Vec<Line<'static>>,
    cover_sixel: Option<(String, u32, EncodedArt)>,
    cover_requested: Option<(String, u32)>,
    mini_sixels: HashMap<String, EncodedArt>,
    kitty_gfx: bool,
    cell_px: (u32, u32),
    mini_requested: HashSet<String>,
    mini_tx: Sender<(String, Option<String>)>,
    last_mini_rows: HashMap<u16, (u16, String, bool, bool)>,
    last_show_minis: bool,
    logo_sixel: Option<(u32, EncodedArt)>,
    last_sixel_key: Option<(String, Rect, u32)>,
    last_art_area: Rect,
    needs_sixel_clear: bool,
    busy: bool,
    lists: [Rows; 8],
    paging: [Paging; 8],
    list_seq: u64,
    /// Changes when the user leaves the place a collection was being opened from.
    open_seq: u64,
    /// Changes when another list starts playing.
    queue_seq: u64,
    /// List, row count, selection, scroll and height last checked for the next page.
    last_view: Option<(u64, usize, usize, usize, u16)>,
    sub_view: Option<SubView>,
    queue: Vec<Track>,
    queue_original: Option<Vec<Track>>,
    queue_idx: Option<usize>,
    sleep: Option<Sleep>,
    last_sleep: Rect,
    /// The current song is loaded but not started: play starts it from the beginning.
    cued: bool,
    shuffle: bool,
    repeat: RepeatMode,
    consecutive_failures: u32,
    failed_track_id: Option<String>,
    healed_track_id: Option<String>,
    current_client: Option<String>,
    playing_cache_path: Option<std::path::PathBuf>,
    list_state: ListState,
    current: Option<Track>,
    stream_meta: Option<StreamMeta>,
    status: String,
    status_is_err: bool,
    audio: AudioEngine,
    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
    visitor_data: Option<String>,
    http_client: Arc<crate::http::Client>,
    resolver_cache: Arc<Mutex<ResolverCache>>,
    cookie: Option<String>,
    auth_status: AuthStatus,
    last_auth_refresh: Instant,
    prefetched_for: Option<String>,
    prefetch_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    tick: usize,
    last_list_area: Rect,
    last_lyrics_area: Rect,
    last_wrapped_lyrics_len: usize,
    last_sidebar_rows: Vec<(u16, Source)>,
    last_progress_area: Rect,
    last_volume_area: Rect,
    last_like_area: Rect,
    last_play_all_area: Rect,
    last_shuffle_all_area: Rect,
    likes: Likes,
    /// A like changed, so Fav is reloaded the next time it is opened.
    fav_stale: bool,
    volume_hovered: bool,
    bar: BarHandle,
    media: Option<MediaControls>,
    media_attempted: bool,
    last_media_state: (Option<String>, bool, bool, u64),
}

impl App {
    fn new() -> Self {
        tidy_audio_cache();
        let (tx, rx) = mpsc::channel();
        // Single background worker fetches tiny 64px thumbs so scrolling never spawns thread storms.
        let (mini_tx, mini_rx) = mpsc::channel::<(String, Option<String>)>();
        let mini_out = tx.clone();
        let kitty_gfx = use_kitty_graphics();
        let cell_px = query_cell_px();
        let mini_side = compute_mini_side_px(cell_px.0, cell_px.1, kitty_gfx);
        let http_client = Arc::new(make_agent());
        let mini_agent = Arc::clone(&http_client);
        thread::spawn(move || {
            while let Ok((id, thumb_url)) = mini_rx.recv() {
                let Some(bytes) = fetch_mini_cover_bytes(&mini_agent, &id, thumb_url.as_deref()) else {
                    continue;
                };
                let Some(img) = decode_to_square_rgba(&bytes, mini_side) else {
                    continue;
                };
                let encoded = if kitty_gfx {
                    EncodedArt::Kitty(img)
                } else {
                    EncodedArt::Sixel(encode_sixel_mini(&img, BG_RGB))
                };
                let _ = mini_out.send(BgEvent::MiniCover(id, encoded));
            }
        });
        let mut cache = load_cache();
        let cookie = load_cookie_header();
        ensure_visitor_data(&http_client, &mut cache, cookie.as_deref());
        let init_vd = cache.visitor_data.clone();
        let resolver_cache = Arc::new(Mutex::new(cache));
        let recent_path = cache_path().with_file_name("searches.json");
        let mut list_state = ListState::default();
        list_state.select(Some(0));
        let start_source = if cookie.is_some() {
            Source::Home
        } else {
            Source::Search
        };
        let logo_mini = render_mintube_logo_mini(SIDEBAR_BG);
        let init_vol = load_volume_pct();
        let mut app = Self {
            source: start_source,
            input_mode: if cookie.is_some() {
                InputMode::None
            } else {
                InputMode::Search
            },
            search_query: String::new(),
            recent: crate::recent::list(&recent_path),
            recent_path,
            recent_picked: false,
            live_query: String::new(),
            search_seq: 0,
            search_suggested: 0,
            search_complete: false,
            suggest_due: None,
            settle_due: None,
            filter_text: String::new(),
            show_help: false,
            settings: None,
            last_settings_btns: [Rect::default(); 3],
            show_login: false,
            login_msg: String::new(),
            login_err: false,
            login_busy: false,
            last_auth_row: Rect::default(),
            auth_hovered: false,
            last_login_btns: [Rect::default(); 4],
            last_login_close: Rect::default(),
            profiles: Vec::new(),
            profile_cursor: 0,
            profiles_loading: false,
            last_profile_rows: Vec::new(),
            show_right: true,
            status_at: Instant::now(),
            last_controls: [Rect::default(); 5],
            last_volume_bar: Rect::default(),
            right_tab: RightTab::Lyrics,
            lyrics_track_id: None,
            lyrics_lines: Vec::new(),
            lyrics_synced: false,
            lyrics_auto_scroll: true,
            lyrics_wrapped: Vec::new(),
            lyrics_wrap_w: 0,
            lyrics_scroll: 0,
            logo_mini,
            cover_sixel: None,
            cover_requested: None,
            mini_sixels: HashMap::new(),
            kitty_gfx,
            cell_px,
            mini_requested: HashSet::new(),
            mini_tx,
            last_mini_rows: HashMap::new(),
            last_show_minis: false,
            logo_sixel: None,
            last_sixel_key: None,
            last_art_area: Rect::default(),
            needs_sixel_clear: false,
            busy: false,
            lists: Default::default(),
            paging: Default::default(),
            list_seq: 0,
            open_seq: 0,
            queue_seq: 0,
            last_view: None,
            sub_view: None,
            queue: Vec::new(),
            queue_original: None,
            queue_idx: None,
            sleep: None,
            last_sleep: Rect::default(),
            cued: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            consecutive_failures: 0,
            failed_track_id: None,
            healed_track_id: None,
            current_client: None,
            playing_cache_path: None,
            list_state,
            current: None,
            stream_meta: None,
            status: if cookie.is_some() {
                t("Loading…").to_owned()
            } else {
                String::new()
            },
            status_is_err: false,
            audio: AudioEngine::new(init_vol),
            tx,
            rx,
            visitor_data: init_vd,
            http_client,
            resolver_cache,
            auth_status: if cookie.is_some() {
                AuthStatus::SignedIn {
                    account_name: None,
                    is_premium: false,
                }
            } else {
                AuthStatus::Guest
            },
            cookie,
            last_auth_refresh: Instant::now(),
            prefetched_for: None,
            prefetch_cancel: None,
            tick: 0,
            last_list_area: Rect::default(),
            last_lyrics_area: Rect::default(),
            last_wrapped_lyrics_len: 0,
            last_sidebar_rows: Vec::new(),
            last_progress_area: Rect::default(),
            last_volume_area: Rect::default(),
            last_like_area: Rect::default(),
            last_play_all_area: Rect::default(),
            last_shuffle_all_area: Rect::default(),
            likes: Likes::default(),
            fav_stale: false,
            volume_hovered: false,
            bar: BarHandle::spawn(),
            media: None,
            media_attempted: false,
            last_media_state: (None, false, false, 0),
        };
        app.lists[Source::Downloads.index()] = list_local_downloads().into();
        if app.cookie.is_some() {
            app.load_source(Source::Home, false);
            app.spawn_auth_refresh(false);
        }
        app
    }

    fn spawn_auth_refresh(&mut self, force_rotate: bool) {
        let Some(cookie) = self.cookie.clone() else {
            return;
        };
        self.last_auth_refresh = Instant::now();
        let tx = self.tx.clone();
        let vd = self.visitor_data.clone();
        let agent = Arc::clone(&self.http_client);
        thread::spawn(move || {
            let mut active = cookie;
            let mut rotated_cookie = None;
            if let RotateResult::Updated { cookie: fresh, .. } =
                rotate_cookies(&agent, &active, CLIENTS[3].user_agent, force_rotate)
            {
                active = fresh.clone();
                rotated_cookie = Some(fresh);
            }
            let (status, menu_rotated) = check_auth_status(
                &agent,
                Some(&active),
                vd.as_deref(),
                CLIENTS[3].user_agent,
                CLIENTS[3].client_id,
                CLIENTS[3].version,
            );
            if let Some((fresh, _)) = menu_rotated {
                rotated_cookie = Some(fresh);
            }
            let _ = tx.send(BgEvent::AuthChecked {
                status,
                rotated_cookie,
            });
        });
    }

    fn clearable_audio(&self) -> Vec<(std::path::PathBuf, u64)> {
        let playing = self.playing_cache_path.as_deref().and_then(|p| p.file_stem()?.to_str());
        let current = self.current.as_ref().map(|t| t.id.as_str());
        let keep: Vec<&str> = [playing, current, self.prefetched_for.as_deref()].into_iter().flatten().collect();
        clearable_audio_in(&audio_cache_dir(), &keep)
    }

    fn open_settings(&mut self) {
        self.settings = Some(Settings {
            row: 0,
            choice: i18n::choice(),
            cache_bytes: self.clearable_audio().iter().map(|f| f.1).sum(),
        });
        self.needs_sixel_clear = !self.kitty_gfx;
    }

    fn close_settings(&mut self) {
        self.settings = None;
        self.needs_sixel_clear = !self.kitty_gfx;
        self.last_sixel_key = None;
        self.last_mini_rows.clear();
    }

    /// Enter or a click on a row of the settings window.
    fn change_setting(&mut self, row: usize) {
        let Some(s) = self.settings.as_mut() else {
            return;
        };
        s.row = row;
        if row == 0 {
            s.choice = match s.choice {
                None => Some(Lang::En),
                Some(Lang::En) => Some(Lang::Pt),
                Some(Lang::Pt) => None,
            };
            let choice = s.choice;
            self.set_language(choice);
            return;
        }
        // Listed again: another song may have started since the window opened.
        let freed: u64 = self
            .clearable_audio()
            .into_iter()
            .filter(|(path, _)| std::fs::remove_file(path).is_ok())
            .map(|f| f.1)
            .sum();
        let left = self.clearable_audio().iter().map(|f| f.1).sum();
        if let Some(s) = self.settings.as_mut() {
            s.cache_bytes = left;
        }
        self.set_status(format!("{}: {} MB", t("Cached songs cleared"), megabytes(freed)), false);
    }

    fn set_language(&mut self, choice: Option<Lang>) {
        let no_lyrics = t("No lyrics available");
        i18n::set_choice(choice);
        // Text kept from before the switch.
        for line in self.lyrics_lines.iter_mut().filter(|l| l.text == no_lyrics) {
            line.text = t("No lyrics available").to_owned();
        }
        self.lyrics_wrapped.clear();
        self.lyrics_wrap_w = 0;
        if !self.status_is_err {
            self.show_count();
        }
    }

    fn open_login_modal(&mut self) {
        self.show_help = false;
        self.show_login = true;
        self.needs_sixel_clear = !self.kitty_gfx;
        self.last_sixel_key = None;
        if self.cookie.is_some() {
            self.spawn_fetch_profiles();
        }
        if self.login_msg.is_empty() {
            self.login_msg = if self.cookie.is_some() {
                "Select a profile (↑/↓ + Enter or click), or manage cookies below.".to_owned()
            } else {
                "Click [1] Browser, sign in, copy Cookie header, then Paste & Sign In.".to_owned()
            };
            self.login_err = false;
        }
    }

    fn spawn_fetch_profiles(&mut self) {
        let Some(cookie) = self.cookie.clone() else {
            return;
        };
        if self.profiles_loading {
            return;
        }
        self.profiles_loading = true;
        let tx = self.tx.clone();
        let vd = self.visitor_data.clone();
        let agent = Arc::clone(&self.http_client);
        thread::spawn(move || {
            let res = fetch_account_profiles(
                &agent,
                &cookie,
                vd.as_deref(),
                CLIENTS[3].user_agent,
                CLIENTS[3].client_id,
                CLIENTS[3].version,
            );
            let _ = tx.send(BgEvent::ProfilesLoaded(res));
        });
    }

    fn switch_profile_to(&mut self, idx: usize) {
        let Some(prof) = self.profiles.get(idx).cloned() else {
            return;
        };
        let sel = SelectedProfile {
            page_id: prof.page_id.clone(),
            authuser: prof.authuser.clone(),
            name: Some(prof.name.clone()),
        };
        match save_selected_profile(&sel) {
            Ok(_) => {
                for (i, p) in self.profiles.iter_mut().enumerate() {
                    p.is_selected = i == idx;
                }
                self.profile_cursor = idx;
                self.login_err = false;
                self.login_busy = true;
                self.login_msg = format!("Switched to {} · loading library…", prof.name);
                self.set_status(format!("{} {}", t("Profile:"), prof.name), false);
                self.sub_view = None;
                self.open_seq += 1;
                self.clear_library();
                self.ask_like();
                self.spawn_auth_refresh(false);
                if matches!(
                    self.source,
                    Source::Home | Source::Playlists | Source::Fav | Source::Albums | Source::Artists
                ) {
                    self.load_source(self.source, true);
                } else {
                    self.load_source(Source::Home, true);
                }
            }
            Err(e) => {
                self.login_err = true;
                self.login_msg = e;
            }
        }
    }

    fn spawn_open_browser(&mut self) {
        self.login_busy = true;
        self.login_err = false;
        self.login_msg = "Opening private browser…".to_owned();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(BgEvent::BrowserOpened(open_incognito_music()));
        });
    }

    fn login_from_clipboard(&mut self) {
        let raw = match read_clipboard() {
            Ok(s) => s,
            Err(e) => {
                self.login_err = true;
                self.login_msg = e;
                return;
            }
        };
        let saved = save_cookie(&raw);
        let mut bytes = raw.into_bytes();
        bytes.fill(0);
        match saved {
            Ok(_) => {
                clear_clipboard();
                let Some(cookie) = load_cookie_header() else {
                    self.login_err = true;
                    self.login_msg = "Saved cookie could not be read back.".to_owned();
                    return;
                };
                self.login_busy = true;
                self.login_err = false;
                self.login_msg = "Verifying sign-in with YouTube Music…".to_owned();
                let tx = self.tx.clone();
                let vd = self.visitor_data.clone();
                let agent = Arc::clone(&self.http_client);
                let cache_arc = Arc::clone(&self.resolver_cache);
                thread::spawn(move || {
                    let mut active_vd = vd;
                    if active_vd.is_none() {
                        let mut cache = cache_arc.lock().unwrap_or_else(|e| e.into_inner());
                        ensure_visitor_data(&agent, &mut cache, Some(&cookie));
                        active_vd = cache.visitor_data.clone();
                    }
                    let (status, rotated) = check_auth_status(
                        &agent,
                        Some(&cookie),
                        active_vd.as_deref(),
                        CLIENTS[3].user_agent,
                        CLIENTS[3].client_id,
                        CLIENTS[3].version,
                    );
                    let final_cookie = rotated.map(|(c, _)| c).unwrap_or(cookie);
                    let _ = tx.send(BgEvent::LoginComplete {
                        cookie: final_cookie,
                        status,
                    });
                });
            }
            Err(e) => {
                self.login_err = true;
                self.login_msg = e;
            }
        }
    }

    fn sign_out_in_app(&mut self) {
        match delete_cookie() {
            Ok(_) => {
                self.cookie = None;
                self.auth_status = AuthStatus::Guest;
                self.profiles.clear();
                self.profile_cursor = 0;
                self.profiles_loading = false;
                self.login_err = false;
                self.login_msg = "Signed out. Saved cookies removed.".to_owned();
                self.set_status(t("Signed out"), false);
                self.clear_library();
                self.switch_source(Source::Search);
            }
            Err(e) => {
                self.login_err = true;
                self.login_msg = e;
            }
        }
    }

    /// Row count and paging id of the list on screen.
    fn shown_list(&self) -> (usize, u64) {
        match self.sub_view {
            Some(ref sv) => (sv.rows.len(), sv.paging.id),
            None => (self.lists[self.source.index()].len(), self.paging[self.source.index()].id),
        }
    }

    /// Drops the last message, so that the header counts the list again.
    fn show_count(&mut self) {
        self.set_status("", false);
    }

    /// Whether this screen stays empty until the user signs in.
    fn wants_sign_in(&self) -> bool {
        self.cookie.is_none()
            && self.sub_view.is_none()
            && self.source != Source::Home
            && self.source.browse_info().is_some()
    }

    fn message_expired(&self) -> bool {
        !self.status.is_empty() && !self.status_is_err && !self.busy && self.status_at.elapsed() >= MESSAGE_TIME
    }

    /// "120 songs", or with a filter "3 of 120".
    fn count_text(&self, visible: &[ListRow]) -> String {
        let (total, more) = match (self.source, &self.sub_view) {
            (Source::Queue, _) => (self.queue.len(), false),
            (_, Some(sv)) => (sv.rows.len(), sv.paging.next.is_some()),
            _ => {
                let i = self.source.index();
                (self.lists[i].len(), self.paging[i].next.is_some())
            }
        };
        let plus = if more { "+" } else { "" };
        if total == 0 {
            return String::new();
        }
        if !self.filter_text.trim().is_empty() {
            return format!("{} {} {total}{plus} · {}", visible.len(), t("of"), t("[Esc] clear filter"));
        }
        let songs = visible.iter().all(|r| matches!(r, ListRow::Track(_)));
        let noun = match (songs, total) {
            (true, 1) => t("song"),
            (true, _) => t("songs"),
            (false, 1) => t("item"),
            (false, _) => t("items"),
        };
        format!("{total}{plus} {noun}")
    }

    /// What an empty list says, and the key that helps.
    fn empty_text(&self) -> (String, &'static str) {
        let filter = self.filter_text.trim();
        let query = self.search_query.trim();
        if self.busy {
            (format!("{} {}", SPINNER[self.tick % SPINNER.len()], t("Loading…")), "")
        } else if !filter.is_empty() {
            (format!("{} “{filter}”", t("No match for")), t("[Esc] clear filter"))
        } else if self.wants_sign_in() {
            (t("Sign in to see your library").to_owned(), t("[K] sign in"))
        } else if self.status_is_err {
            (self.status.clone(), t("[L] try again"))
        } else if self.sub_view.is_some() {
            (t("Nothing here yet").to_owned(), t("[Esc] back"))
        } else {
            match self.source {
                Source::Search if self.input_mode == InputMode::Search && query.is_empty() => {
                    (t("Type a song, artist or album").to_owned(), "")
                }
                Source::Search if self.input_mode == InputMode::Search => (String::new(), ""),
                Source::Search if !query.is_empty() => {
                    (format!("{} “{query}”", t("Nothing found for")), t("[S] search again"))
                }
                Source::Search => (t("Find songs, artists and albums").to_owned(), t("[S] search")),
                Source::Downloads => (t("No songs saved yet").to_owned(), t("[d] on a song saves it for offline")),
                Source::Queue => (t("The queue is empty").to_owned(), t("[a] on a song adds it")),
                _ => (t("Nothing here yet").to_owned(), t("[L] refresh")),
            }
        }
    }

    fn over_scroll_bar(&self, x: u16, y: u16, len: usize) -> bool {
        let list = self.last_list_area;
        len > list.height as usize && self.recent_shown().is_empty() && x + 1 == list.right() && list.contains((x, y).into())
    }

    /// Moves to a point of the list, from a click at `row` of the scroll bar.
    fn scroll_to(&mut self, row: u16) {
        let (len, height) = (self.shown_len(), self.last_list_area.height.max(2) as usize);
        let at = (row.saturating_sub(self.last_list_area.y) as usize).min(height - 1);
        if len > 0 {
            self.list_state.select(Some(at * (len - 1) / (height - 1)));
            self.last_view = None;
        }
    }

    fn cycle_repeat(&mut self) {
        self.repeat = match self.repeat {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        };
    }

    fn press_control(&mut self, i: usize) {
        match i {
            0 => self.toggle_shuffle(),
            1 => self.skip(-1, false),
            2 if self.current.is_none() => self.activate_selected(),
            2 => self.play_pause(),
            3 => self.skip(1, false),
            _ => self.cycle_repeat(),
        }
    }

    fn play_pause(&mut self) {
        match self.current.clone() {
            Some(track) if self.cued => self.start_track(track),
            _ => self.audio.toggle_pause(),
        }
    }

    fn step_sleep(&mut self) {
        self.sleep = next_sleep(self.sleep, SystemTime::now(), Instant::now());
        let msg = match self.sleep {
            Some(Sleep::In(mins, ..)) => format!("{} {mins} min", t("Music stops in")),
            Some(Sleep::EndOfSong) => t("Music stops after this song").to_owned(),
            None => t("Sleep timer off").to_owned(),
        };
        self.set_status(msg, false);
    }

    fn sleep_label(&self) -> Option<String> {
        match self.sleep? {
            Sleep::In(_, wall, mono) => {
                let left = sleep_left(wall, mono, SystemTime::now(), Instant::now());
                Some(format!("☾ {}m", minutes_left(left)))
            }
            Sleep::EndOfSong => Some(format!("☾ {}", t("end"))),
        }
    }

    /// The sleep time is up: stop the music, whatever it is doing.
    fn stop_for_sleep(&mut self) {
        let snap = self.audio.snapshot();
        if snap.playing {
            self.audio.pause();
        } else if snap.finished && snap.error.is_none() {
            self.cue_next();
        } else if self.current.is_some() {
            // Still loading, or failed: it must not start by itself.
            self.cue_current();
        }
    }

    /// Makes the next song in the queue the current one without playing it.
    fn cue_next(&mut self) {
        if let Some(next) = self.queue_idx.and_then(|_| self.next_queue_index(1)) {
            let track = self.select_queued(next);
            self.load_track(track.clone());
            self.spawn_cover(track.clone());
            self.spawn_lyrics(track);
        }
        self.cue_current();
    }

    fn cue_current(&mut self) {
        self.audio.clear();
        self.cued = true;
        self.busy = false;
    }

    fn signed_in(&self) -> bool {
        self.cookie.is_some() && !matches!(self.auth_status, AuthStatus::Expired { .. })
    }

    /// Finds out whether the playing song is liked, unless that is known already.
    fn ask_like(&mut self) {
        if !self.signed_in() {
            return;
        }
        let Some(id) = self.current.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        let Some(profile) = self.likes.ask(&id) else {
            return;
        };
        let tx = self.tx.clone();
        let vd = self.visitor_data.clone();
        let cookie = self.cookie.clone();
        let agent = Arc::clone(&self.http_client);
        thread::spawn(move || {
            let result = fetch_liked(&agent, &id, vd.as_deref(), cookie.as_deref());
            let _ = tx.send(BgEvent::LikeKnown(profile, id, result));
        });
    }

    fn toggle_like(&mut self) {
        if !self.signed_in() {
            self.set_status(t("Click ⚷ (or press K) to sign in"), true);
            return;
        }
        let Some(id) = self.current.as_ref().map(|t| t.id.clone()) else {
            return;
        };
        if let Some(change) = self.likes.toggle(&id) {
            self.send_like(change);
        }
    }

    fn send_like(&self, change: Change) {
        let Some(cookie) = self.cookie.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let vd = self.visitor_data.clone();
        let agent = Arc::clone(&self.http_client);
        thread::spawn(move || {
            let result = set_liked(&agent, &change.id, change.liked, vd.as_deref(), &cookie);
            let _ = tx.send(BgEvent::LikeSent(change, result));
        });
    }

    fn clear_library(&mut self) {
        self.likes.forget();
        self.fav_stale = false;
        for src in [Source::Home, Source::Playlists, Source::Fav, Source::Albums, Source::Artists] {
            self.lists[src.index()] = Rows::default();
            self.paging[src.index()] = Paging::default();
        }
    }

    fn visible_rows(&self) -> Rows {
        let raw: Rows = if self.source == Source::Queue {
            Arc::new(self.queue.iter().cloned().map(ListRow::Track).collect())
        } else if let Some(ref sv) = self.sub_view {
            sv.rows.clone()
        } else {
            self.lists[self.source.index()].clone()
        };
        let f = self.filter_text.trim().to_ascii_lowercase();
        if f.is_empty() {
            raw
        } else {
            Arc::new(raw.iter().filter(|r| matches_filter(r, &f)).cloned().collect())
        }
    }

    /// The recent searches, when they are what the list area shows; empty otherwise.
    fn recent_shown(&self) -> &[String] {
        let rows_empty = self.lists[Source::Search.index()].is_empty();
        if shows_recent(self.source, self.sub_view.is_some(), &self.search_query, rows_empty) {
            &self.recent
        } else {
            &[]
        }
    }

    /// How many lines of the list area can be selected.
    fn shown_len(&self) -> usize {
        match self.recent_shown().len() {
            0 => self.visible_rows().len(),
            n => n,
        }
    }

    fn remember_search(&mut self) {
        if self.live_query.is_empty() {
            return;
        }
        if let Some(dir) = self.recent_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        crate::recent::add(&self.recent_path, &self.live_query);
        self.recent = crate::recent::list(&self.recent_path);
    }

    fn run_recent(&mut self, at: usize) {
        let Some(q) = self.recent_shown().get(at).cloned() else {
            return;
        };
        self.input_mode = InputMode::None;
        self.search_query = q;
        self.list_state.select(Some(0));
        self.spawn_search();
        self.remember_search();
    }

    fn remove_selected_recent(&mut self) {
        let at = self.list_state.selected().unwrap_or(0);
        let Some(q) = self.recent_shown().get(at) else {
            return;
        };
        crate::recent::remove(&self.recent_path, q);
        self.recent = crate::recent::list(&self.recent_path);
        self.list_state.select(self.recent.len().checked_sub(1).map(|last| at.min(last)));
    }

    fn clear_recent(&mut self) {
        crate::recent::clear(&self.recent_path);
        self.recent = crate::recent::list(&self.recent_path);
        self.list_state.select(None);
    }

    fn set_status(&mut self, msg: impl Into<String>, is_err: bool) {
        self.status = msg.into();
        self.status_at = Instant::now();
        self.status_is_err = is_err;
    }

    fn switch_source(&mut self, src: Source) {
        self.source = src;
        self.sub_view = None;
        self.open_seq += 1;
        self.filter_text.clear();
        self.needs_sixel_clear = !self.kitty_gfx;
        if src == Source::Fav && self.fav_stale {
            self.lists[src.index()] = Rows::default();
            self.paging[src.index()] = Paging::default();
        }
        if src == Source::Downloads {
            self.lists[src.index()] = list_local_downloads().into();
            self.show_count();
        } else if src == Source::Queue {
            self.show_count();
        } else if src != Source::Search && self.lists[src.index()].is_empty() {
            self.load_source(src, false);
        } else {
            self.show_count();
        }
        let len = self.shown_len();
        self.list_state.select((len > 0).then_some(0));
    }

    fn load_source(&mut self, src: Source, force: bool) {
        if src == Source::Downloads {
            self.lists[src.index()] = list_local_downloads().into();
            self.show_count();
            return;
        }
        if src == Source::Search {
            self.spawn_search();
            return;
        }
        let Some((browse_id, prefer_col)) = src.browse_info() else {
            return;
        };
        if !force && !self.lists[src.index()].is_empty() {
            return;
        }
        if self.cookie.is_none() && src != Source::Home {
            self.show_count();
            return;
        }
        if src == Source::Fav {
            self.fav_stale = false;
        }
        self.busy = true;
        self.set_status(t("Loading…"), false);
        // Home stops at its first page. Elsewhere that page is taken whole, or the rows
        // between it and the next one would be lost.
        let limit = if src == Source::Home { 80 } else { PAGE_ROWS };
        self.spawn_first_page(src, None, browse_id.to_owned(), prefer_col, limit);
    }

    fn open_collection(&mut self, browse_id: String, title: String) {
        self.busy = true;
        self.set_status(t("Loading…"), false);
        self.open_seq += 1;
        self.spawn_first_page(self.source, Some(title), browse_id, false, PAGE_ROWS);
    }

    fn spawn_first_page(
        &self,
        source: Source,
        sub_title: Option<String>,
        browse_id: String,
        collections: bool,
        limit: usize,
    ) {
        let tx = self.tx.clone();
        let vd = self.visitor_data.clone();
        let cookie = self.cookie.clone();
        let agent = Arc::clone(&self.http_client);
        let open_seq = self.open_seq;
        thread::spawn(move || {
            let result = fetch_browse_page(
                &agent,
                BrowsePage::First(&browse_id),
                vd.as_deref(),
                cookie.as_deref(),
                collections,
                limit,
            );
            let _ = tx.send(BgEvent::Loaded {
                source,
                sub_title,
                open_seq,
                result,
            });
        });
    }

    /// Asks for the next page of the list on screen when the selection or the last visible row
    /// is near its end. Does nothing until one of them or the list changes, so that a failed
    /// page is only asked for again when the user moves.
    fn load_more_if_near_end(&mut self, shown: usize) {
        let selected = self.list_state.selected().unwrap_or(0);
        let offset = self.list_state.offset();
        let height = self.last_list_area.height;
        let (len, paging) = match self.sub_view {
            Some(ref mut sv) => (sv.rows.len(), &mut sv.paging),
            None => {
                let i = self.source.index();
                (self.lists[i].len(), &mut self.paging[i])
            }
        };
        let view = Some((paging.id, len, selected, offset, height));
        if self.last_view == view {
            return;
        }
        self.last_view = view;
        if paging.loading || !near_end(selected, offset, height as usize, shown) {
            return;
        }
        let Some(token) = paging.next.clone() else {
            return;
        };
        paging.loading = true;
        let (id, collections) = (paging.id, paging.collections);
        let tx = self.tx.clone();
        let vd = self.visitor_data.clone();
        let cookie = self.cookie.clone();
        let agent = Arc::clone(&self.http_client);
        thread::spawn(move || {
            let result = next_page(&agent, &token, vd.as_deref(), cookie.as_deref(), collections);
            let _ = tx.send(BgEvent::More(id, result));
        });
    }

    /// Fetches the pages not loaded yet of the list that has just started playing.
    fn spawn_rest(&self, token: String) {
        let tx = self.tx.clone();
        let vd = self.visitor_data.clone();
        let cookie = self.cookie.clone();
        let agent = Arc::clone(&self.http_client);
        let seq = self.queue_seq;
        let filter = self.filter_text.trim().to_ascii_lowercase();
        thread::spawn(move || {
            let tracks = rest_tracks(token, &filter, |token| {
                next_page(&agent, token, vd.as_deref(), cookie.as_deref(), false)
            });
            let _ = tx.send(BgEvent::Rest(seq, tracks));
        });
    }

    fn typed_search(&mut self) {
        let q = self
            .search_query
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if q.chars().count() < 2 {
            self.leave_search();
            if q.is_empty() && self.source == Source::Search && self.sub_view.is_none() {
                self.lists[Source::Search.index()] = Rows::default();
                self.list_state.select(Some(0));
            }
            return;
        }
        if q != self.live_query {
            self.start_search(q);
            let now = Instant::now();
            self.suggest_due = Some(now + SUGGEST_DELAY);
            self.settle_due = Some(now + SETTLE_DELAY);
        }
    }

    fn leave_search(&mut self) {
        self.suggest_due = None;
        self.settle_due = None;
        self.live_query.clear();
        self.search_seq += 1;
        self.search_suggested = self.search_seq;
        self.search_complete = false;
        self.busy = false;
    }

    fn start_search(&mut self, q: String) {
        self.search_seq += 1;
        self.open_seq += 1;
        self.search_complete = false;
        self.live_query = q;
        let refining = self.source == Source::Search && self.sub_view.is_none();
        self.source = Source::Search;
        self.sub_view = None;
        self.filter_text.clear();
        if !refining {
            self.lists[Source::Search.index()] = Rows::default();
            self.list_state.select(Some(0));
            self.needs_sixel_clear = !self.kitty_gfx;
        }
        if self.lists[Source::Search.index()].is_empty() {
            self.busy = true;
            self.set_status(t("Searching…"), false);
        }
    }

    fn fetch_search(&mut self, quick: bool) {
        if self.live_query.is_empty() {
            return;
        }
        if !quick {
            self.suggest_due = None;
            self.settle_due = None;
        }
        let q = self.live_query.clone();
        let seq = self.search_seq;
        let tx = self.tx.clone();
        let vd = self.visitor_data.clone();
        let cookie = self.cookie.clone();
        let agent = Arc::clone(&self.http_client);
        thread::spawn(move || {
            let result = if quick {
                search_suggestions(&agent, &q, vd.as_deref(), cookie.as_deref())
            } else {
                search_songs(&agent, &q, vd.as_deref(), cookie.as_deref(), 40)
            };
            let _ = tx.send(BgEvent::SearchFound {
                seq,
                quick,
                result,
            });
        });
    }

    fn next_search_wait_ms(&self) -> Option<u64> {
        let now = Instant::now();
        [self.suggest_due, self.settle_due]
            .into_iter()
            .flatten()
            .map(|due| due.saturating_duration_since(now).as_millis() as u64)
            .min()
    }

    fn spawn_search(&mut self) {
        self.typed_search();
        if !self.search_complete && !self.live_query.is_empty() {
            self.fetch_search(false);
        }
    }

    fn spawn_resolve(&self, track: Track, auto_play: bool) {
        let tx = self.tx.clone();
        let cookie = self.cookie.clone();
        let agent = Arc::clone(&self.http_client);
        let cache_arc = Arc::clone(&self.resolver_cache);
        thread::spawn(move || {
            let result = {
                let mut cache = cache_arc.lock().unwrap_or_else(|e| e.into_inner());
                resolve_track(&agent, &mut cache, &track.id, cookie.as_deref())
                    .map(|r| (r.entry, r.api_ms, r.from_cache))
            };
            let _ = tx.send(BgEvent::Resolved {
                track,
                result,
                auto_play,
            });
        });
    }

    fn spawn_self_heal(&self, track: Track, failed_client: Option<String>) {
        let tx = self.tx.clone();
        let cookie = self.cookie.clone();
        let agent = Arc::clone(&self.http_client);
        let cache_arc = Arc::clone(&self.resolver_cache);
        thread::spawn(move || {
            let result = {
                let mut cache = cache_arc.lock().unwrap_or_else(|e| e.into_inner());
                invalidate_cached_url(&mut cache, &track.id, failed_client.as_deref());
                resolve_track_excluding(
                    &agent,
                    &mut cache,
                    &track.id,
                    cookie.as_deref(),
                    failed_client.as_deref(),
                )
                .map(|r| (r.entry, r.api_ms, r.from_cache))
            };
            let _ = tx.send(BgEvent::Resolved {
                track,
                result,
                auto_play: true,
            });
        });
    }

    fn spawn_lyrics(&self, track: Track) {
        let tx = self.tx.clone();
        let vd = self.visitor_data.clone();
        let cookie = self.cookie.clone();
        let id = track.id.clone();
        let agent = Arc::clone(&self.http_client);
        thread::spawn(move || {
            let data = fetch_lyrics_data(&agent, &track, vd.as_deref(), cookie.as_deref());
            let _ = tx.send(BgEvent::Lyrics(id, data));
        });
    }

    fn spawn_cover(&mut self, track: Track) {
        let art_w = if self.last_art_area.width > 0 {
            self.last_art_area.width
        } else {
            35
        };
        let art_h = if self.last_art_area.height > 0 {
            self.last_art_area.height
        } else {
            10
        };
        let (side_px, _, _) =
            compute_art_geometry(art_w, art_h, self.cell_px.0, self.cell_px.1, self.kitty_gfx);
        if self.cover_sixel.as_ref().map(|(id, s, _)| (id.as_str(), *s))
            == Some((track.id.as_str(), side_px))
            || self.cover_requested.as_ref().map(|(id, s)| (id.as_str(), *s))
                == Some((track.id.as_str(), side_px))
        {
            return;
        }
        self.cover_requested = Some((track.id.clone(), side_px));
        let mini_side = compute_mini_side_px(self.cell_px.0, self.cell_px.1, self.kitty_gfx);
        let kitty_gfx = self.kitty_gfx;
        let tx = self.tx.clone();
        let agent = Arc::clone(&self.http_client);
        thread::spawn(move || {
            let Some(bytes) = fetch_cover_bytes(&agent, &track) else {
                return;
            };
            let Some(img) = decode_to_square_rgba(&bytes, side_px) else {
                return;
            };
            let (hero, mini) = if kitty_gfx {
                let mini_img = decode_to_square_rgba(&bytes, mini_side).map(EncodedArt::Kitty);
                (EncodedArt::Kitty(img), mini_img)
            } else {
                let hero = EncodedArt::Sixel(encode_sixel(&img, BG_RGB));
                let mini = decode_to_square_rgba(&bytes, mini_side)
                    .map(|m| EncodedArt::Sixel(encode_sixel_mini(&m, BG_RGB)));
                (hero, mini)
            };
            let _ = tx.send(BgEvent::Cover(track.id, side_px, hero, mini));
        });
    }

    fn spawn_radio(&self, seed: String) {
        let tx = self.tx.clone();
        let agent = Arc::clone(&self.http_client);
        let vd = self.visitor_data.clone();
        let cookie = self.cookie.clone();
        thread::spawn(move || {
            let res = fetch_radio(&agent, &seed, vd.as_deref(), cookie.as_deref());
            let _ = tx.send(BgEvent::RadioLoaded(seed, res));
        });
    }

    fn activate_selected(&mut self) {
        if !self.recent_shown().is_empty() {
            if let Some(at) = self.list_state.selected() {
                self.run_recent(at);
            }
            return;
        }
        let rows = self.visible_rows();
        let Some(idx) = self.list_state.selected() else {
            return;
        };
        let Some(row) = rows.get(idx).cloned() else {
            return;
        };
        if self.source == Source::Search && self.sub_view.is_none() {
            self.remember_search();
        }
        match row {
            ListRow::Collection(c) => self.open_collection(c.browse_id, c.title),
            ListRow::Track(track) => self.play_track(rows, track, false),
        }
    }

    /// Plays `track`, with the songs of `rows` as the queue unless it is on screen already.
    fn play_track(&mut self, rows: Rows, track: Track, shuffled: bool) {
        self.consecutive_failures = 0;
        self.failed_track_id = None;
        // One song from Search or Home starts a radio queue; playlists/albums play in order.
        let start_radio = self.sub_view.is_none()
            && matches!(self.source, Source::Search | Source::Home);
        let mut rest = None;
        if self.source != Source::Queue {
            self.queue_seq += 1;
            self.queue_original = None;
            self.shuffle = false;
            if start_radio {
                self.queue = vec![track.clone()];
                self.queue_idx = Some(0);
            } else {
                let tracks = tracks_of(&rows);
                let pos = tracks.iter().position(|t| t.id == track.id).unwrap_or(0);
                self.queue = tracks;
                self.queue_idx = Some(pos);
                if shuffled {
                    self.shuffle = true;
                    self.queue_original = Some(self.queue.clone());
                    shuffle_queue_keeping_current_first(&mut self.queue, pos, shuffle_seed());
                    self.queue_idx = Some(0);
                }
                rest = match self.sub_view {
                    Some(ref sv) => sv.paging.next.clone(),
                    None => self.paging[self.source.index()].next.clone(),
                };
            }
        } else {
            self.queue_idx = self.queue.iter().position(|t| t.id == track.id);
        }
        self.start_track(track.clone());
        if start_radio {
            self.spawn_radio(track.id);
        }
        if let Some(token) = rest {
            self.spawn_rest(token);
        }
    }

    /// Plays the whole list on screen, from its first song or shuffled from a random one.
    fn play_all(&mut self, shuffled: bool) {
        if !plays_whole_list(self.source, self.sub_view.is_some()) {
            return;
        }
        let rows = self.visible_rows();
        let tracks = tracks_of(&rows);
        let at = if shuffled { random_index(shuffle_seed(), tracks.len()) } else { 0 };
        if let Some(track) = tracks.get(at).cloned() {
            self.play_track(rows, track, shuffled);
        }
    }

    /// Makes `track` the current song and drops whatever was playing.
    fn load_track(&mut self, track: Track) {
        self.current = Some(track.clone());
        self.ask_like();
        self.lyrics_track_id = Some(track.id.clone());
        self.lyrics_lines.clear();
        self.lyrics_synced = false;
        self.lyrics_auto_scroll = true;
        self.lyrics_wrapped.clear();
        self.lyrics_wrap_w = 0;
        self.lyrics_scroll = 0;
        let bar_title = if track.artist.is_empty() {
            track.title.clone()
        } else {
            format!("{} — {}", track.title, track.artist)
        };
        self.bar.set_title(&bar_title);

        self.failed_track_id = None;
        self.healed_track_id = None;
        self.current_client = None;
        self.playing_cache_path = None;
        self.cued = false;
        self.audio.stop();
    }

    fn start_track(&mut self, track: Track) {
        self.load_track(track.clone());
        let offline = track.local_path.clone().or_else(|| local_download_for(&track.id));
        if let Some(p) = offline {
            self.busy = false;
            self.stream_meta = Some(StreamMeta {
                itag: 0,
            });
            self.set_status(t("Playing offline"), false);
            self.audio.play_local(p);
        } else if let Some(cached_path) = cached_audio_for(&track.id) {
            self.busy = false;
            self.playing_cache_path = Some(cached_path.clone());
            self.stream_meta = Some(StreamMeta {
                itag: 0,
            });
            self.set_status(t("Cached · disk"), false);
            self.audio.play_local(cached_path);
        } else {
            self.busy = true;
            self.set_status(t("Resolving…"), false);
            self.spawn_resolve(track.clone(), true);
        }
        self.spawn_cover(track.clone());
        self.spawn_lyrics(track);
        self.prefetch_next_in_queue();
    }

    fn cancel_audio_prefetch(&mut self) {
        if let Some(flag) = self.prefetch_cancel.take() {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn spawn_audio_prefetch(&mut self, track_id: String, entry: CachedUrl) {
        if entry.hls_url.is_none()
            || local_download_for(&track_id).is_some()
            || cached_audio_for(&track_id).is_some()
        {
            return;
        }
        self.cancel_audio_prefetch();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.prefetch_cancel = Some(Arc::clone(&cancel));
        let agent = Arc::clone(&self.http_client);
        thread::spawn(move || {
            let _ = prefetch_hls_to_cache(&agent, &track_id, &entry, &cancel);
        });
    }

    fn prefetch_next_in_queue(&mut self) {
        let Some(next_idx) = self.next_queue_index(1) else {
            self.cancel_audio_prefetch();
            self.prefetched_for = None;
            return;
        };
        let Some(next) = self.queue.get(next_idx).cloned() else {
            return;
        };
        if next.local_path.is_some() || local_download_for(&next.id).is_some() {
            self.cancel_audio_prefetch();
            self.prefetched_for = Some(next.id);
            return;
        }
        if self.prefetched_for.as_deref() != Some(&next.id) {
            self.cancel_audio_prefetch();
            self.prefetched_for = Some(next.id.clone());
            self.spawn_resolve(next, false);
        }
    }

    fn toggle_shuffle(&mut self) {
        if let Some(original) = self.queue_original.take() {
            let cur_id = self.current.as_ref().map(|t| t.id.clone());
            self.queue_idx = cur_id
                .as_deref()
                .and_then(|id| original.iter().position(|t| t.id == id))
                .or_else(|| (!original.is_empty()).then_some(0));
            self.queue = original;
            self.shuffle = false;
            self.set_status(t("Shuffle off"), false);
        } else {
            self.shuffle = true;
            if !self.queue.is_empty() {
                self.queue_original = Some(self.queue.clone());
                let cur = self.queue_idx.unwrap_or(0).min(self.queue.len() - 1);
                shuffle_queue_keeping_current_first(&mut self.queue, cur, shuffle_seed());
                self.queue_idx = Some(0);
            }
            self.set_status(t("Shuffle on"), false);
        }
        if self.source == Source::Queue {
            self.list_state.select(self.queue_idx);
        }
        self.prefetch_next_in_queue();
    }

    fn next_queue_index(&self, delta: isize) -> Option<usize> {
        if self.queue.is_empty() {
            return None;
        }
        let cur = self.queue_idx.unwrap_or(0) as isize;
        let next = cur + delta;
        if next < 0 {
            match self.repeat {
                RepeatMode::All => Some(self.queue.len() - 1),
                _ => Some(0),
            }
        } else if next as usize >= self.queue.len() {
            match self.repeat {
                RepeatMode::All => Some(0),
                _ => None,
            }
        } else {
            Some(next as usize)
        }
    }

    fn handle_track_failure(&mut self, err: String) {
        let cur_id = self.current.as_ref().map(|t| t.id.clone());
        if cur_id.is_some() && self.failed_track_id == cur_id {
            return;
        }
        // Corrupt disk cache entry? Delete it and retry once over the network.
        if let Some(bad_cache) = self.playing_cache_path.take() {
            let _ = std::fs::remove_file(bad_cache);
            if let Some(t) = self.current.clone() {
                self.start_track(t);
                return;
            }
        }
        // Self-heal once per failing remote stream: evict poisoned URL, penalize client,
        // re-resolve on a healthy alternate client (or refreshed metadata / clients.json).
        if let Some(track) = self.current.clone() {
            if self.healed_track_id.as_deref() != Some(track.id.as_str()) {
                self.healed_track_id = Some(track.id.clone());
                let bad_client = self.current_client.take();
                self.audio.stop();
                self.busy = true;
                self.set_status(t("Healing stream…"), false);
                self.spawn_self_heal(track, bad_client);
                return;
            }
        }
        self.failed_track_id = cur_id;
        self.busy = false;
        self.audio.stop();
        let has_next = self.next_queue_index(1).is_some();
        let (count, do_skip) = should_skip_after_failure(self.consecutive_failures, self.repeat, has_next);
        self.consecutive_failures = count;
        if do_skip {
            self.set_status(
                format!("Skipped ({count}/{MAX_CONSECUTIVE_FAILURES}): {}", truncate_w(&err, 26)),
                true,
            );
            self.skip(1, true);
        } else {
            self.set_status(truncate_w(&err, 40), true);
        }
    }

    fn skip(&mut self, delta: isize, auto_end: bool) {
        if !auto_end {
            self.consecutive_failures = 0;
            self.failed_track_id = None;
        }
        if auto_end && self.sleep == Some(Sleep::EndOfSong) {
            self.sleep = None;
            self.cue_next();
            return;
        }
        if auto_end && self.repeat == RepeatMode::One {
            if let Some(t) = self.current.clone() {
                self.start_track(t);
            }
            return;
        }
        let Some(next) = self.next_queue_index(delta) else {
            return;
        };
        let track = self.select_queued(next);
        self.start_track(track);
    }

    fn select_queued(&mut self, at: usize) -> Track {
        self.queue_idx = Some(at);
        if self.source == Source::Queue {
            self.list_state.select(Some(at));
        }
        self.queue[at].clone()
    }

    fn queue_selected(&mut self, play_next: bool) {
        let rows = self.visible_rows();
        let Some(idx) = self.list_state.selected() else {
            return;
        };
        let Some(ListRow::Track(track)) = rows.get(idx).cloned() else {
            return;
        };
        if play_next {
            let at = self
                .queue_idx
                .map(|i| i + 1)
                .unwrap_or(0)
                .min(self.queue.len());
            self.set_status(format!("{} {}", t("Up next:"), truncate_w(&track.title, 24)), false);
            if let Some(orig) = &mut self.queue_original {
                orig.push(track.clone());
            }
            self.queue.insert(at, track);
        } else {
            self.set_status(format!("{} {}", t("Queued:"), truncate_w(&track.title, 24)), false);
            if let Some(orig) = &mut self.queue_original {
                orig.push(track.clone());
            }
            self.queue.push(track);
        }
    }

    fn remove_selected_from_queue(&mut self) {
        if self.source != Source::Queue || self.sub_view.is_some() {
            return;
        }
        let Some(at) = self.list_state.selected() else {
            return;
        };
        if Some(at) == self.queue_idx {
            self.set_status(t("Can't remove playing track"), false);
            return;
        }
        let Some(gone) = remove_queue_track(
            &mut self.queue,
            &mut self.queue_original,
            &mut self.queue_idx,
            at,
        ) else {
            return;
        };
        self.list_state
            .select((!self.queue.is_empty()).then_some(at.min(self.queue.len() - 1)));
        self.needs_sixel_clear = !self.kitty_gfx;
        self.prefetch_next_in_queue();
        self.set_status(format!("{} {}", t("Removed:"), truncate_w(&gone.title, 24)), false);
    }

    fn download_selected(&mut self) {
        let rows = self.visible_rows();
        let Some(idx) = self.list_state.selected() else {
            return;
        };
        let Some(ListRow::Track(track)) = rows.get(idx).cloned() else {
            return;
        };
        self.busy = true;
        self.set_status(format!("{} {}", t("Saving"), truncate_w(&track.title, 24)), false);
        let tx = self.tx.clone();
        let cookie = self.cookie.clone();
        thread::spawn(move || {
            let res = download_track(&track, cookie.as_deref())
                .map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned());
            let _ = tx.send(BgEvent::Downloaded(res));
        });
    }

    fn move_sel(&mut self, delta: isize) {
        let len = self.shown_len();
        if len == 0 {
            self.list_state.select(None);
            return;
        }
        let cur = self.list_state.selected().unwrap_or(0) as isize;
        let next = (cur + delta).clamp(0, len as isize - 1) as usize;
        self.list_state.select(Some(next));
        self.last_view = None;
    }

    fn ensure_media_controls(&mut self) {
        if self.media_attempted {
            return;
        }
        #[cfg(windows)]
        let Some(hwnd) = self.bar.hwnd() else {
            return;
        };
        #[cfg(not(windows))]
        let hwnd = None;
        self.media_attempted = true;
        let config = PlatformConfig {
            dbus_name: "mintube",
            display_name: "MinTube Music",
            #[cfg(windows)]
            hwnd: Some(hwnd),
            #[cfg(not(windows))]
            hwnd,
        };
        let Ok(mut controls) = MediaControls::new(config) else {
            return;
        };
        let tx = self.tx.clone();
        if controls
            .attach(move |evt| {
                let _ = tx.send(BgEvent::Media(evt));
            })
            .is_ok()
        {
            self.media = Some(controls);
        }
    }

    fn sync_media_controls(&mut self) {
        self.ensure_media_controls();
        let snap = self.audio.snapshot();
        let cur_id = self.current.as_ref().map(|t| t.id.clone());
        let state_key = (cur_id.clone(), snap.playing, snap.paused, snap.duration_secs);
        if state_key == self.last_media_state && self.tick % 40 != 0 {
            return;
        }
        let Some(ref mut mc) = self.media else {
            return;
        };
        if cur_id != self.last_media_state.0 || snap.duration_secs != self.last_media_state.3 {
            if let Some(ref t) = self.current {
                let cover_url = t
                    .thumb_url
                    .clone()
                    .or_else(|| (t.id.len() == 11).then(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", t.id)));
                let _ = mc.set_metadata(MediaMetadata {
                    title: Some(&t.title),
                    artist: (!t.artist.is_empty()).then_some(t.artist.as_str()),
                    cover_url: cover_url.as_deref(),
                    duration: (snap.duration_secs > 0).then(|| Duration::from_secs(snap.duration_secs)),
                    ..Default::default()
                });
            }
        }
        let progress = Some(MediaPosition(Duration::from_secs(snap.position_secs)));
        let pb = if !snap.playing {
            MediaPlayback::Stopped
        } else if snap.paused {
            MediaPlayback::Paused { progress }
        } else {
            MediaPlayback::Playing { progress }
        };
        let _ = mc.set_playback(pb);
        self.last_media_state = state_key;
    }

    fn handle_bg(&mut self) -> bool {
        let mut dirty = false;
        while let Ok(evt) = self.rx.try_recv() {
            dirty = true;
            match evt {
                BgEvent::Loaded {
                    sub_title: Some(_),
                    open_seq,
                    ..
                } if open_seq != self.open_seq => {
                    self.busy = false;
                }
                BgEvent::Loaded {
                    source,
                    sub_title,
                    result: Ok((rows, next)),
                    ..
                } => {
                    self.busy = false;
                    let count = rows.len();
                    self.list_seq += 1;
                    let paging = Paging {
                        id: self.list_seq,
                        next: next.filter(|_| source != Source::Home || sub_title.is_some()),
                        loading: false,
                        collections: sub_title.is_none() && source.browse_info().is_some_and(|b| b.1),
                    };
                    if let Some(title) = sub_title {
                        self.filter_text.clear();
                        self.sub_view = Some(SubView { title, rows: rows.into(), paging });
                        self.list_state.select((count > 0).then_some(0));
                        self.needs_sixel_clear = !self.kitty_gfx;
                    } else {
                        self.lists[source.index()] = rows.into();
                        self.paging[source.index()] = paging;
                        if self.source == source && self.sub_view.is_none() {
                            self.list_state.select((count > 0).then_some(0));
                            self.needs_sixel_clear = !self.kitty_gfx;
                        }
                    }
                    self.show_count();
                }
                BgEvent::Loaded { result: Err(e), .. } => {
                    self.busy = false;
                    self.set_status(truncate_w(&e, 40), true);
                }
                BgEvent::More(id, result) => {
                    let done = apply_more(&mut self.lists, &mut self.paging, &mut self.sub_view, id, result);
                    if done == Some(false) {
                        self.set_status(t("Could not load more"), true);
                    } else if done.is_some() && self.shown_list().1 == id {
                        self.show_count();
                    }
                }
                BgEvent::Rest(seq, tracks) => {
                    if seq == self.queue_seq {
                        extend_queue(
                            &mut self.queue,
                            &mut self.queue_original,
                            self.queue_idx,
                            tracks,
                            shuffle_seed(),
                        );
                        self.prefetch_next_in_queue();
                    }
                }
                BgEvent::Resolved {
                    track,
                    result: Ok((entry, api_ms, _)),
                    auto_play: true,
                } => {
                    if !self.cued && self.current.as_ref().map(|t| t.id.as_str()) == Some(track.id.as_str()) {
                        self.busy = false;
                        self.current_client = Some(entry.client.clone());
                        self.stream_meta = Some(StreamMeta {
                            itag: entry.itag,
                        });
                        self.show_count();
                        self.audio.play_with_cache(track.id, entry, api_ms);
                    }
                }
                BgEvent::Resolved {
                    track,
                    result: Err(e),
                    auto_play: true,
                } => {
                    if !self.cued && self.current.as_ref().map(|t| t.id.as_str()) == Some(track.id.as_str()) {
                        self.handle_track_failure(e);
                    }
                }
                BgEvent::Resolved {
                    track,
                    result: Ok((entry, _, _)),
                    auto_play: false,
                } => {
                    if self.prefetched_for.as_deref() == Some(track.id.as_str()) {
                        self.spawn_audio_prefetch(track.id, entry);
                    }
                }
                BgEvent::Resolved { auto_play: false, .. } => {}
                BgEvent::Lyrics(id, maybe_data) => {
                    if self.lyrics_track_id.as_deref() == Some(id.as_str()) {
                        match maybe_data {
                            Some(data) => {
                                self.lyrics_synced = data.synced;
                                self.lyrics_lines = data.lines;
                            }
                            None => {
                                self.lyrics_synced = false;
                                self.lyrics_lines = vec![LyricLine {
                                    time_ms: None,
                                    text: t("No lyrics available").to_owned(),
                                }];
                            }
                        }
                        self.lyrics_auto_scroll = true;
                        self.lyrics_wrapped.clear();
                        self.lyrics_wrap_w = 0;
                        self.lyrics_scroll = 0;
                    }
                }
                BgEvent::Cover(id, side_px, hero, mini) => {
                    if let Some(m) = mini {
                        if self.mini_sixels.len() >= 96 {
                            self.mini_sixels.clear();
                        }
                        self.mini_sixels.insert(id.clone(), m);
                    }
                    if self.current.as_ref().map(|t| t.id.as_str()) == Some(id.as_str()) {
                        self.cover_sixel = Some((id, side_px, hero));
                    }
                }
                BgEvent::MiniCover(id, encoded) => {
                    if self.mini_sixels.len() >= 96 {
                        self.mini_sixels.clear();
                    }
                    self.mini_sixels.insert(id, encoded);
                }
                BgEvent::Media(evt) => {
                    let snap = self.audio.snapshot();
                    match evt {
                        MediaControlEvent::Play => {
                            if self.cued || (snap.playing && snap.paused) {
                                self.play_pause();
                            }
                        }
                        MediaControlEvent::Pause => {
                            if snap.playing && !snap.paused {
                                self.audio.toggle_pause();
                            }
                        }
                        MediaControlEvent::Toggle => {
                            if snap.playing {
                                self.audio.toggle_pause();
                            } else if self.current.is_some() {
                                if let Some(t) = self.current.clone() {
                                    self.start_track(t);
                                }
                            }
                        }
                        MediaControlEvent::Next => self.skip(1, false),
                        MediaControlEvent::Previous => self.skip(-1, false),
                        MediaControlEvent::Stop => self.audio.stop(),
                        MediaControlEvent::SetPosition(MediaPosition(dur)) => {
                            self.audio.seek_relative(dur.as_secs() as i64 - snap.position_secs as i64);
                        }
                        _ => {}
                    }
                }
                BgEvent::Downloaded(Ok(name)) => {
                    self.busy = false;
                    self.lists[Source::Downloads.index()] = list_local_downloads().into();
                    self.set_status(format!("{} {}", t("Saved"), truncate_w(&name, 26)), false);
                }
                BgEvent::Downloaded(Err(e)) => {
                    self.busy = false;
                    self.set_status(truncate_w(&e, 40), true);
                }
                BgEvent::LikeKnown(profile, id, result) => {
                    if let Some(change) = self.likes.fetched(profile, id, result.ok()) {
                        self.send_like(change);
                    }
                }
                BgEvent::LikeSent(change, result) => {
                    match (self.likes.sent(change, result.is_ok()), result) {
                        (Sent::Accepted(next), _) => {
                            self.fav_stale = true;
                            if let Some(change) = next {
                                self.send_like(change);
                            }
                        }
                        (Sent::Refused, Err(e)) => {
                            self.set_status(t("Could not change the like"), true);
                            if e == "HTTP 401" || e == "HTTP 403" {
                                self.spawn_auth_refresh(false);
                            }
                        }
                        _ => {}
                    }
                }
                BgEvent::AuthChecked {
                    status,
                    rotated_cookie,
                } => {
                    if let Some(fresh) = rotated_cookie {
                        self.cookie = Some(fresh);
                    }
                    if matches!(status, AuthStatus::Expired { .. }) {
                        self.set_status(t("Session expired · click ⚷ to sign in"), true);
                        if self.show_login {
                            self.login_err = true;
                            self.login_msg = "Session expired. Follow steps 1–3 to sign in again.".to_owned();
                        }
                    } else if let AuthStatus::Unknown { reason } = &status {
                        if self.show_login {
                            self.login_err = true;
                            self.login_msg = format!("Could not check the session: {}", truncate_w(reason, 40));
                        }
                    } else if self.show_login {
                        self.login_err = false;
                        self.login_msg = match &status {
                            AuthStatus::SignedIn {
                                is_premium: true,
                                account_name,
                            } => format!(
                                "Signed in as {} · Premium active!",
                                account_name.as_deref().unwrap_or("Account")
                            ),
                            AuthStatus::SignedIn { account_name, .. } => format!(
                                "Signed in as {} · credentials refreshed.",
                                account_name.as_deref().unwrap_or("Account")
                            ),
                            _ => "Session updated.".to_owned(),
                        };
                    }
                    self.auth_status = status.or(&self.auth_status);
                    self.login_busy = false;
                }
                BgEvent::BrowserOpened(Ok(label)) => {
                    self.login_busy = false;
                    self.login_err = false;
                    self.login_msg = format!("Opened {label}. Sign in, copy Cookie (F12), then click Paste.");
                }
                BgEvent::BrowserOpened(Err(e)) => {
                    self.login_busy = false;
                    self.login_err = true;
                    self.login_msg = truncate_w(&e, 58);
                }
                BgEvent::LoginComplete { cookie, status } => {
                    self.login_busy = false;
                    self.cookie = Some(cookie);
                    let ok = matches!(status, AuthStatus::SignedIn { .. });
                    // Taken as signed in until YouTube says otherwise, like at start.
                    let unchecked = AuthStatus::SignedIn { account_name: None, is_premium: false };
                    self.auth_status = status.clone().or(&unchecked);
                    // Possibly another account.
                    self.likes.forget();
                    if ok {
                        self.ask_like();
                    }
                    if ok {
                        self.login_err = false;
                        let label = match &status {
                            AuthStatus::SignedIn {
                                account_name,
                                is_premium: true,
                            } => format!(
                                "Signed in as {} · Premium! Loading Home…",
                                account_name.as_deref().unwrap_or("Account")
                            ),
                            AuthStatus::SignedIn { account_name, .. } => format!(
                                "Signed in as {}! Clipboard cleared. Loading Home…",
                                account_name.as_deref().unwrap_or("Account")
                            ),
                            _ => "Signed in!".to_owned(),
                        };
                        self.login_msg = label;
                        self.set_status(t("Signed in"), false);
                        self.spawn_fetch_profiles();
                        self.load_source(Source::Home, true);
                        self.switch_source(Source::Home);
                    } else if matches!(status, AuthStatus::Unknown { .. }) {
                        self.login_err = true;
                        self.login_msg = "Cookie saved, but YouTube could not be reached to check it.".to_owned();
                    } else {
                        self.login_err = true;
                        self.login_msg = "Cookie saved, but YouTube rejected it. Copy Cookie again.".to_owned();
                    }
                }
                BgEvent::ProfilesLoaded(Ok(list)) => {
                    self.profiles_loading = false;
                    if let Some(sel_idx) = list.iter().position(|p| p.is_selected) {
                        self.profile_cursor = sel_idx;
                    } else {
                        self.profile_cursor = 0;
                    }
                    self.profiles = list;
                }
                BgEvent::ProfilesLoaded(Err(e)) => {
                    self.profiles_loading = false;
                    if self.show_login && self.profiles.is_empty() {
                        self.login_msg = format!("Could not load profiles: {}", truncate_w(&e, 42));
                    }
                }
                BgEvent::RadioLoaded(seed, Ok(tracks)) => {
                    if self.queue.len() == 1
                        && self.current.as_ref().map(|t| t.id.as_str()) == Some(seed.as_str())
                    {
                        let added = merge_radio_tracks(&mut self.queue, tracks.clone());
                        if let Some(orig) = &mut self.queue_original {
                            merge_radio_tracks(orig, tracks);
                        }
                        if added > 0 {
                            self.set_status(format!("+{added} {}", t("songs in the queue")), false);
                            self.prefetch_next_in_queue();
                        }
                    }
                }
                BgEvent::RadioLoaded(_, Err(_)) => {}
                BgEvent::SearchFound {
                    seq,
                    quick,
                    result,
                } => {
                    let mut reset_sel = false;
                    let mut new_status: Option<(String, bool)> = None;
                    let mut clear_busy = false;
                    let changed = apply_search_found(
                        Arc::make_mut(&mut self.lists[Source::Search.index()]),
                        self.search_seq,
                        &mut self.search_suggested,
                        &mut self.search_complete,
                        self.live_query.is_empty(),
                        self.sub_view.is_some(),
                        seq,
                        quick,
                        result,
                        &mut reset_sel,
                        &mut new_status,
                        &mut clear_busy,
                    );
                    if clear_busy {
                        self.busy = false;
                    }
                    if let Some((msg, is_err)) = new_status {
                        self.set_status(msg, is_err);
                    }
                    if changed && self.source == Source::Search && self.sub_view.is_none() {
                        self.needs_sixel_clear = !self.kitty_gfx;
                        if reset_sel {
                            self.list_state
                                .select((!self.lists[Source::Search.index()].is_empty()).then_some(0));
                        }
                    }
                }
            }
        }

        let now = Instant::now();
        if self.suggest_due.is_some_and(|due| now >= due) {
            self.suggest_due = None;
            self.fetch_search(true);
            dirty = true;
        }
        if self.settle_due.is_some_and(|due| now >= due) {
            self.settle_due = None;
            self.fetch_search(false);
            dirty = true;
        }

        // Keep YouTube Music / Premium cookies fresh in the background (~12 min interval, zero WebView).
        if self.cookie.is_some() && self.last_auth_refresh.elapsed() >= Duration::from_secs(720) {
            self.spawn_auth_refresh(false);
        }

        if let Some(Sleep::In(_, wall, mono)) = self.sleep {
            if sleep_left(wall, mono, SystemTime::now(), Instant::now()).is_zero() {
                self.sleep = None;
                self.stop_for_sleep();
                dirty = true;
            }
        }

        let snap = self.audio.snapshot();
        if snap.error.is_none() && snap.first_audio_ms.is_some() {
            self.consecutive_failures = 0;
        }
        if snap.finished && snap.error.is_none() && self.current.is_some() {
            if self.sleep == Some(Sleep::EndOfSong)
                || self.repeat == RepeatMode::One
                || self.repeat == RepeatMode::All
                || self
                    .queue_idx
                    .map(|i| i + 1 < self.queue.len())
                    .unwrap_or(false)
            {
                self.skip(1, true);
                dirty = true;
            }
        } else if let Some(err) = snap.error {
            self.handle_track_failure(err);
            dirty = true;
        }
        self.sync_media_controls();
        dirty
    }
}

/// Truncate by real terminal display columns (handles emoji, CJK, accents).
fn truncate_w(s: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    if s.width() <= max_cols {
        return s.to_owned();
    }
    if max_cols == 1 {
        return "…".to_owned();
    }
    let budget = max_cols - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let mut buf = [0u8; 4];
        let cw = ch.encode_utf8(&mut buf).width();
        if used + cw > budget {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

/// Pad or truncate a string to exact terminal display columns.
fn pad_w(s: &str, cols: usize) -> String {
    let t = truncate_w(s, cols);
    let w = t.width();
    if w < cols {
        format!("{t}{}", " ".repeat(cols - w))
    } else {
        t
    }
}

fn fmt_time(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Word-wrap text to terminal display columns, preserving blank stanza lines.
fn wrap_w(s: &str, max_cols: usize) -> Vec<String> {
    if max_cols == 0 {
        return vec![String::new()];
    }
    let trimmed = s.trim_end();
    if trimmed.is_empty() {
        return vec![String::new()];
    }
    if trimmed.width() <= max_cols {
        return vec![trimmed.to_owned()];
    }
    let mut out = Vec::new();
    let mut line = String::new();
    let mut used = 0usize;
    for word in trimmed.split_whitespace() {
        let ww = word.width();
        if used == 0 {
            if ww <= max_cols {
                line.push_str(word);
                used = ww;
            } else {
                out.push(truncate_w(word, max_cols));
            }
        } else if used + 1 + ww <= max_cols {
            line.push(' ');
            line.push_str(word);
            used += 1 + ww;
        } else {
            out.push(std::mem::take(&mut line));
            if ww <= max_cols {
                line.push_str(word);
                used = ww;
            } else {
                out.push(truncate_w(word, max_cols));
                used = 0;
            }
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

/// Extract clean collection kind pill from YouTube Music subtitle.
/// Find the active synced LRC line for `pos_ms` (with +250ms visual anticipation).
fn lyrics_synced_line(lines: &[(Option<u64>, String)], pos_ms: u64) -> Option<usize> {
    let target = pos_ms.saturating_add(250);
    let mut best: Option<usize> = None;
    for (i, (t, text)) in lines.iter().enumerate() {
        if let Some(ms) = *t {
            if ms <= target {
                if !text.is_empty() {
                    best = Some(i);
                }
            } else {
                break;
            }
        }
    }
    best
}

/// Map a playback position to its estimated lyrics line (exact inverse of `lyrics_target_secs`).
fn lyrics_est_line(pos_secs: u64, dur_secs: u64, total_lines: usize) -> Option<usize> {
    (dur_secs > 0 && total_lines > 0).then(|| {
        let ratio = pos_secs.min(dur_secs) as f64 / dur_secs as f64;
        ((ratio * total_lines as f64).floor() as usize).min(total_lines - 1)
    })
}

/// Target the midpoint of the clicked line's time bucket so coarse seeks stay on that exact line.
fn lyrics_target_secs(line_idx: usize, dur_secs: u64, total_lines: usize) -> i64 {
    if dur_secs == 0 || total_lines == 0 {
        return 0;
    }
    let idx = line_idx.min(total_lines - 1);
    (((idx as f64 + 0.5) / total_lines as f64) * dur_secs as f64).round() as i64
}

fn collection_kind(c: &Collection) -> &'static str {
    match c.subtitle.split('•').next().unwrap_or("").trim() {
        "Album" => t("Album"),
        "Single" => "Single",
        "EP" => "EP",
        _ if c.browse_id.starts_with("MPRE") => t("Album"),
        _ if c.browse_id.starts_with("UC") => t("Artist"),
        _ => "Playlist",
    }
}

/// First row and height of the scroll bar's thumb, or nothing if the whole list fits.
fn scroll_thumb(first: usize, height: usize, len: usize) -> Option<(usize, usize)> {
    if height == 0 || len <= height {
        return None;
    }
    let thumb = (height * height / len).max(1);
    Some((first.min(len - height) * (height - thumb) / (len - height), thumb))
}

fn render_mintube_logo_mini(matte: Color) -> Vec<Line<'static>> {
    // Clean borderless 3-bar mint mark sized to fit the narrow sidebar.
    let c = |top: Color, bot: Color| Span::styled("▀", Style::default().fg(top).bg(bot));
    let bar = |x: usize, y: usize| -> Color {
        match (x, y) {
            (0, 2) | (0, 3) => MINT_1,
            (2, 0) | (2, 1) | (2, 2) | (2, 3) | (2, 4) | (2, 5) => MINT_2,
            (4, 1) | (4, 2) | (4, 3) | (4, 4) => MINT_3,
            _ => matte,
        }
    };
    (0..3)
        .map(|row| {
            Line::from(
                (0..5)
                    .map(|col| c(bar(col, row * 2), bar(col, row * 2 + 1)))
                    .collect::<Vec<_>>(),
            )
        })
        .collect()
}

fn level_glyph(v: f32) -> char {
    let idx = ((v.clamp(0.0, 1.0)) * (EQ_GLYPHS.len() - 1) as f32).round() as usize;
    EQ_GLYPHS[idx.min(EQ_GLYPHS.len() - 1)]
}

fn eq_inline(playing: bool, eq: [f32; 3]) -> String {
    if !playing {
        return "▁▁▁".to_owned();
    }
    eq.iter().map(|v| level_glyph(*v)).collect()
}

fn wave_spans(wave: [f32; 16], playing: bool) -> Vec<Span<'static>> {
    wave.iter()
        .enumerate()
        .map(|(i, v)| {
            let g = if playing { level_glyph(*v) } else { '▁' };
            let col = if !playing {
                TRACK_COL
            } else if i < 5 {
                MINT_1
            } else if i < 11 {
                MINT_2
            } else {
                MINT_3
            };
            Span::styled(g.to_string(), Style::default().fg(col))
        })
        .collect()
}

fn bar_spans(pos: u64, dur: u64, width: usize, active_col: Color, bg: Color) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let filled = if dur == 0 {
        0
    } else {
        ((pos.min(dur) as f64 / dur as f64) * width as f64).round() as usize
    }
    .min(width);
    let mut out = Vec::with_capacity(3);
    if filled > 0 {
        out.push(Span::styled("━".repeat(filled), Style::default().fg(active_col).bg(bg)));
    }
    if filled < width {
        out.push(Span::styled(
            if dur == 0 { "─" } else { "●" },
            Style::default().fg(if dur == 0 { TRACK_COL } else { MINT_3 }).bg(bg),
        ));
        let rest = width - filled - 1;
        if rest > 0 {
            out.push(Span::styled("─".repeat(rest), Style::default().fg(TRACK_COL).bg(bg)));
        }
    }
    out
}

fn draw_sidebar(f: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let mut lines: Vec<Line> = Vec::new();
    app.last_sidebar_rows.clear();
    let iw = area.width.saturating_sub(1) as usize;

    // Top logo block: crisp 3-bar MinTube pill mark + wordmark
    if app.logo_mini.len() == 3 {
        let mut r0 = vec![Span::styled("  ", Style::default().bg(SIDEBAR_BG))];
        r0.extend(app.logo_mini[0].spans.iter().cloned());
        r0.push(Span::styled(" ".repeat(iw.saturating_sub(7)), Style::default().bg(SIDEBAR_BG)));
        lines.push(Line::from(r0));

        let mut r1 = vec![Span::styled("  ", Style::default().bg(SIDEBAR_BG))];
        r1.extend(app.logo_mini[1].spans.iter().cloned());
        r1.push(Span::styled("  ", Style::default().bg(SIDEBAR_BG)));
        r1.push(Span::styled(
            "mintube",
            Style::default()
                .fg(FG)
                .bg(SIDEBAR_BG)
                .add_modifier(Modifier::BOLD),
        ));
        r1.push(Span::styled(" ".repeat(iw.saturating_sub(16)), Style::default().bg(SIDEBAR_BG)));
        lines.push(Line::from(r1));

        let mut r2 = vec![Span::styled("  ", Style::default().bg(SIDEBAR_BG))];
        r2.extend(app.logo_mini[2].spans.iter().cloned());
        r2.push(Span::styled(" ".repeat(iw.saturating_sub(7)), Style::default().bg(SIDEBAR_BG)));
        lines.push(Line::from(r2));
    } else {
        lines.push(Line::from(Span::styled(" ".repeat(iw), Style::default().bg(SIDEBAR_BG))));
        lines.push(Line::from(vec![
            Span::styled("  ", Style::default().bg(SIDEBAR_BG)),
            Span::styled("mintube", Style::default().fg(MINT_2).bg(SIDEBAR_BG).add_modifier(Modifier::BOLD)),
            Span::styled(" ".repeat(iw.saturating_sub(9)), Style::default().bg(SIDEBAR_BG)),
        ]));
        lines.push(Line::from(Span::styled(" ".repeat(iw), Style::default().bg(SIDEBAR_BG))));
    }
    lines.push(Line::from(Span::styled(" ".repeat(iw), Style::default().bg(SIDEBAR_BG))));

    let mut push_nav = |src: Source, lines: &mut Vec<Line>| {
        let active = app.source == src;
        let row_y = area.y + lines.len() as u16;
        app.last_sidebar_rows.push((row_y, src));
        let bg = if active { SEL_BG } else { SIDEBAR_BG };
        let accent_bar = if active { "▎" } else { " " };
        let icon = src.icon();
        let name = src.name();
        let used = 1 + 2 + icon.width() + name.width() + 3;
        let pad = iw.saturating_sub(used);
        lines.push(Line::from(vec![
            Span::styled(accent_bar, Style::default().fg(MINT_2).bg(bg)),
            Span::styled(
                format!(" {icon} "),
                Style::default()
                    .fg(if active { MINT_2 } else { FG_DIM })
                    .bg(bg),
            ),
            Span::styled(
                format!("{name}{}", " ".repeat(pad)),
                Style::default()
                    .fg(if active { FG } else { FG_SOFT })
                    .bg(bg)
                    .add_modifier(if active { Modifier::BOLD } else { Modifier::empty() }),
            ),
            Span::styled(format!("{}  ", src.key()), Style::default().fg(FG_DIM).bg(bg)),
        ]));
    };

    let roomy = area.height >= 28;
    for (i, src) in SOURCES[..5].iter().enumerate() {
        push_nav(*src, &mut lines);
        if roomy && i < 4 {
            lines.push(Line::from(Span::styled(" ".repeat(iw), Style::default().bg(SIDEBAR_BG))));
        }
    }
    if roomy {
        lines.push(Line::from(Span::styled(
            format!("  {}  ", "─".repeat(iw.saturating_sub(4))),
            Style::default().fg(LINE_COL).bg(SIDEBAR_BG),
        )));
    } else {
        lines.push(Line::from(Span::styled(" ".repeat(iw), Style::default().bg(SIDEBAR_BG))));
    }
    for (i, src) in SOURCES[5..].iter().enumerate() {
        push_nav(*src, &mut lines);
        if roomy && i < 2 {
            lines.push(Line::from(Span::styled(" ".repeat(iw), Style::default().bg(SIDEBAR_BG))));
        }
    }

    // Bottom pinned shortcut legend
    let footer_rows = 7u16;
    let used = lines.len() as u16;
    if area.height > used + footer_rows {
        for _ in 0..(area.height - used - footer_rows) {
            lines.push(Line::from(Span::styled(" ".repeat(iw), Style::default().bg(SIDEBAR_BG))));
        }
        lines.push(Line::from(Span::styled(
            format!("  {}  ", "─".repeat(iw.saturating_sub(4))),
            Style::default().fg(LINE_COL).bg(SIDEBAR_BG),
        )));
        for (lbl, k) in [
            (t("Search"), "S"),
            (t("Filter"), "/"),
            (t("Lyrics"), "y"),
            (t("Up Next"), "u"),
            (t("Help"), "?"),
        ] {
            let gap = iw.saturating_sub(2 + lbl.width() + k.len() + 2);
            lines.push(Line::from(vec![
                Span::styled(format!("  {lbl}"), Style::default().fg(FG_DIM).bg(SIDEBAR_BG)),
                Span::styled(" ".repeat(gap), Style::default().bg(SIDEBAR_BG)),
                Span::styled(format!("{k}  "), Style::default().fg(FG_SOFT).bg(SIDEBAR_BG)),
            ]));
        }
        let (auth_col, auth_txt) = match &app.auth_status {
            AuthStatus::SignedIn {
                is_premium: true, ..
            } => (MINT_3, "Premium"),
            AuthStatus::SignedIn {
                is_premium: false, ..
            } => (MINT_2, t("Signed in")),
            AuthStatus::Expired { .. } => (WARN, t("Expired")),
            AuthStatus::Unknown { .. } => (FG_DIM, "…"),
            AuthStatus::Guest => (FG_DIM, t("Guest")),
        };
        let row_y = area.y + lines.len() as u16;
        app.last_auth_row = Rect {
            x: area.x,
            y: row_y,
            width: area.width,
            height: 1,
        };
        let row_bg = if app.auth_hovered { SEL_BG } else { SIDEBAR_BG };
        let key_col = if app.auth_hovered || matches!(app.auth_status, AuthStatus::Guest | AuthStatus::Expired { .. }) {
            MINT_2
        } else {
            FG_SOFT
        };
        let left_len = 4 + auth_txt.width();
        let gap = iw.saturating_sub(left_len + 4);
        lines.push(Line::from(vec![
            Span::styled("  ● ", Style::default().fg(auth_col).bg(row_bg)),
            Span::styled(
                auth_txt,
                Style::default()
                    .fg(if app.auth_hovered { FG } else { FG_SOFT })
                    .bg(row_bg),
            ),
            Span::styled(" ".repeat(gap), Style::default().bg(row_bg)),
            Span::styled(
                "⚷  ",
                Style::default()
                    .fg(key_col)
                    .bg(row_bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    let widget = Paragraph::new(lines)
        .style(Style::default().bg(SIDEBAR_BG))
        .block(
            Block::default()
                .borders(Borders::RIGHT)
                .border_style(Style::default().fg(LINE_COL)),
        );
    f.render_widget(widget, area);
}

fn draw_right_panel(f: &mut ratatui::Frame, area: Rect, app: &mut App, snap: &PlaybackSnapshot) {
    let inner_x = area.x + 1;
    let iw = area.width.saturating_sub(1);
    let inner = Rect {
        x: inner_x,
        y: area.y,
        width: iw,
        height: area.height,
    };

    // Draw crisp left hairline border + dark fill
    let border = Block::default()
        .borders(Borders::LEFT)
        .border_style(Style::default().fg(LINE_COL))
        .style(Style::default().bg(BG));
    f.render_widget(border, area);

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(16), // Album cover (20x10) / MinTube logo + live waveform + title
            Constraint::Length(2),  // Tab divider header (Lyrics / Up Next)
            Constraint::Min(3),     // Lyrics or Up Next content
        ])
        .split(inner);

    // Reserve 10 blank BG rows for crisp full-color Sixel art (cover or exact mintube.png logo).
    let playing = snap.playing && !snap.paused;
    let art_rows = 10u16;
    let art_top = sections[0].y + 1;
    app.last_art_area = Rect {
        x: sections[0].x,
        y: art_top,
        width: sections[0].width,
        height: art_rows,
    };
    let mut hero_lines: Vec<Line> = vec![Line::from("")];
    for _ in 0..art_rows {
        hero_lines.push(Line::from(""));
    }
    hero_lines.push(Line::from(""));
    hero_lines.push(Line::from(wave_spans(snap.wave, playing)));
    let iw_us = iw.saturating_sub(4) as usize;
    if let Some(ref track) = app.current {
        hero_lines.push(Line::from(Span::styled(
            truncate_w(&track.title, iw_us),
            Style::default().fg(FG).add_modifier(Modifier::BOLD),
        )));
        let sub = if let Some(ref m) = app.stream_meta {
            let codec = match m.itag {
                140 | 234 | 233 => "AAC",
                251 => "Opus",
                0 => "Local",
                _ => "Audio",
            };
            let suffix = format!(" · {codec}");
            let artist_max = iw_us.saturating_sub(suffix.len());
            if artist_max >= 6 {
                format!("{}{suffix}", truncate_w(&track.artist, artist_max))
            } else {
                codec.to_owned()
            }
        } else {
            truncate_w(&track.artist, iw_us)
        };
        hero_lines.push(Line::from(Span::styled(sub, Style::default().fg(FG_DIM))));
    } else {
        hero_lines.push(Line::from(Span::styled(
            "MinTube Music",
            Style::default().fg(FG).add_modifier(Modifier::BOLD),
        )));
        hero_lines.push(Line::from(Span::styled(
            "pure rust · zero yt-dlp",
            Style::default().fg(FG_DIM),
        )));
    }
    f.render_widget(
        Paragraph::new(hero_lines)
            .alignment(Alignment::Center)
            .style(Style::default().bg(BG)),
        sections[0],
    );

    app.last_lyrics_area = sections[2];
    if app.current.is_none() && app.right_tab == RightTab::Lyrics {
        app.last_wrapped_lyrics_len = 0;
        return;
    }

    // Tab divider header
    let div_w = iw.saturating_sub(4) as usize;
    let (tab_left, mut hint_right) = match app.right_tab {
        RightTab::Lyrics => (t("Lyrics"), t("[u] next  [y] hide")),
        RightTab::UpNext => (t("Up Next"), t("[u] lyrics  [y] hide")),
    };
    if tab_left.width() + hint_right.width() + 2 > div_w {
        hint_right = "[u] [y]";
    }
    let gap = div_w.saturating_sub(tab_left.width() + hint_right.width()).max(1);
    let tab_hdr = Paragraph::new(vec![
        Line::from(vec![
            Span::raw("  "),
            Span::styled(tab_left, Style::default().fg(FG).add_modifier(Modifier::BOLD)),
            Span::raw(" ".repeat(gap)),
            Span::styled(hint_right, Style::default().fg(FG_DIM)),
            Span::raw("  "),
        ]),
        Line::from(Span::styled(
            format!("  {}", "─".repeat(div_w)),
            Style::default().fg(LINE_COL),
        )),
    ])
    .style(Style::default().bg(BG));
    f.render_widget(tab_hdr, sections[1]);

    // Body: Lyrics (word-wrapped, mouse-scrollable, click-to-seek!) or Up Next
    let body_w = iw.saturating_sub(4) as usize;
    let body_h = sections[2].height as usize;
    app.last_lyrics_area = sections[2];
    match app.right_tab {
        RightTab::Lyrics => {
            if app.lyrics_lines.is_empty() {
                app.last_wrapped_lyrics_len = 0;
                f.render_widget(
                    Paragraph::new(vec![
                        Line::from(""),
                        Line::from(Span::styled(t("Fetching lyrics…"), Style::default().fg(FG_DIM))),
                    ])
                    .alignment(Alignment::Center)
                    .style(Style::default().bg(BG)),
                    sections[2],
                );
            } else {
                if app.lyrics_wrap_w != body_w || app.lyrics_wrapped.is_empty() {
                    app.lyrics_wrapped = app
                        .lyrics_lines
                        .iter()
                        .flat_map(|l| {
                            let t = l.time_ms;
                            wrap_w(&l.text, body_w).into_iter().map(move |w| (t, w))
                        })
                        .collect();
                    app.lyrics_wrap_w = body_w;
                }
                let total = app.lyrics_wrapped.len();
                app.last_wrapped_lyrics_len = total;
                let max_scroll = total.saturating_sub(body_h);
                // Exact LRC active line when synced; proportional estimate for unsynced YTM lyrics.
                let active_line = if app.lyrics_synced {
                    lyrics_synced_line(&app.lyrics_wrapped, snap.position_ms)
                } else {
                    lyrics_est_line(snap.position_secs, snap.duration_secs, total)
                };
                if app.lyrics_synced && app.lyrics_auto_scroll && snap.playing {
                    if let Some(idx) = active_line {
                        let desired = idx.saturating_sub(body_h / 3);
                        app.lyrics_scroll = desired.min(max_scroll);
                    }
                }
                if app.lyrics_scroll > max_scroll {
                    app.lyrics_scroll = max_scroll;
                }
                let start = app.lyrics_scroll;
                let lines: Vec<Line> = app
                    .lyrics_wrapped
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(body_h)
                    .map(|(idx, (_, l))| {
                        let is_active = active_line == Some(idx) && !l.is_empty();
                        let style = if is_active {
                            Style::default().fg(MINT_2).add_modifier(Modifier::BOLD)
                        } else if app.lyrics_synced && active_line.is_some_and(|a| idx < a) {
                            Style::default().fg(FG_DIM)
                        } else {
                            Style::default().fg(FG_SOFT)
                        };
                        Line::from(Span::styled(format!("  {l}"), style))
                    })
                    .collect();
                f.render_widget(Paragraph::new(lines).style(Style::default().bg(BG)), sections[2]);
            }
        }
        RightTab::UpNext => {
            let start = app.queue_idx.map(|i| i + 1).unwrap_or(0);
            let upcoming: Vec<&Track> = app.queue.iter().skip(start).take(body_h / 2 + 1).collect();
            if upcoming.is_empty() {
                f.render_widget(
                    Paragraph::new(vec![
                        Line::from(""),
                        Line::from(Span::styled(t("The queue is empty"), Style::default().fg(FG_DIM))),
                    ])
                    .alignment(Alignment::Center)
                    .style(Style::default().bg(BG)),
                    sections[2],
                );
            } else {
                let mut lines = Vec::new();
                for t in upcoming {
                    lines.push(Line::from(Span::styled(
                        format!("  {}", truncate_w(&t.title, body_w)),
                        Style::default().fg(FG),
                    )));
                    lines.push(Line::from(Span::styled(
                        format!("  {}", truncate_w(&t.artist, body_w)),
                        Style::default().fg(FG_DIM),
                    )));
                }
                f.render_widget(Paragraph::new(lines).style(Style::default().bg(BG)), sections[2]);
            }
        }
    }
}

fn draw_main(f: &mut ratatui::Frame, area: Rect, app: &mut App, visible: &[ListRow]) {
    let show_input = app.input_mode != InputMode::None;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(if show_input { 3 } else { 0 }),
            Constraint::Length(1),
            Constraint::Min(3),
        ])
        .split(area);

    let title = if let Some(ref sv) = app.sub_view {
        format!("‹ {}", sv.title)
    } else if app.source == Source::Search && !app.search_query.trim().is_empty() {
        format!("{} · “{}”", t("Search"), app.search_query.trim())
    } else {
        app.source.name().to_owned()
    };
    let status_txt = if app.busy {
        format!("{} {}", SPINNER[app.tick % SPINNER.len()], app.status)
    } else if app.status.is_empty() || app.message_expired() {
        app.count_text(visible)
    } else {
        app.status.clone()
    };
    let status_col = if app.status_is_err {
        ERR
    } else if app.busy {
        MINT_2
    } else {
        FG_DIM
    };
    let hdr_w = chunks[0].width as usize;
    let left_t = truncate_w(&title, hdr_w.saturating_sub(24));
    let right_t = truncate_w(&status_txt, hdr_w.saturating_sub(left_t.width() + 6));
    let mut gap = hdr_w.saturating_sub(2 + left_t.width() + right_t.width() + 2);
    let mut title_line = vec![Span::styled(
        format!("  {left_t}"),
        Style::default().fg(FG).add_modifier(Modifier::BOLD),
    )];
    // "Play all" and "Shuffle all" follow the title of an open collection, as icons if the
    // words do not fit.
    app.last_play_all_area = Rect::default();
    app.last_shuffle_all_area = Rect::default();
    if app.sub_view.is_some() && visible.iter().any(|r| matches!(r, ListRow::Track(_))) {
        let mut play = format!("▶ {}", t("Play all"));
        let mut shuffle = format!("⇄ {}", t("Shuffle all"));
        if gap < play.width() + shuffle.width() + 8 {
            (play, shuffle) = (" ▶ ".to_owned(), " ⇄ ".to_owned());
        }
        // Three columns before each control, and two at least before the status.
        let used = play.width() + shuffle.width() + 6;
        if chunks[0].height > 1 && gap >= used + 2 {
            let mut x = chunks[0].x + 2 + left_t.width() as u16;
            for (label, hit) in [
                (play, &mut app.last_play_all_area),
                (shuffle, &mut app.last_shuffle_all_area),
            ] {
                x += 3;
                *hit = Rect::new(x, chunks[0].y + 1, label.width() as u16, 1);
                x += hit.width;
                title_line.push(Span::raw("   "));
                title_line.push(Span::styled(label, Style::default().fg(MINT_2)));
            }
            gap -= used;
        }
    }
    title_line.push(Span::raw(" ".repeat(gap)));
    title_line.push(Span::styled(format!("{right_t}  "), Style::default().fg(status_col)));
    let header = Paragraph::new(vec![
        Line::from(""),
        Line::from(title_line),
        Line::from(Span::styled(
            format!("  {}", "─".repeat(hdr_w.saturating_sub(4))),
            Style::default().fg(LINE_COL),
        )),
    ])
    .style(Style::default().bg(BG));
    f.render_widget(header, chunks[0]);

    if show_input {
        let (lbl, val) = match app.input_mode {
            InputMode::Search => (t(" Search YouTube Music "), app.search_query.as_str()),
            InputMode::Filter => (t(" Filter list "), app.filter_text.as_str()),
            InputMode::None => ("", ""),
        };
        let hint = match app.input_mode {
            InputMode::Search => t(" Enter search · Esc close "),
            InputMode::Filter => t(" Enter keep · Esc clear "),
            InputMode::None => "",
        };
        let input = Paragraph::new(Line::from(vec![
            Span::styled(" ⌕ ", Style::default().fg(MINT_2)),
            Span::styled(val, Style::default().fg(FG)),
            Span::styled("▍", Style::default().fg(MINT_2)),
        ]))
        .style(Style::default().bg(SIDEBAR_BG))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(MINT_2))
                .title(Span::styled(lbl, Style::default().fg(MINT_2)))
                .title_bottom(
                    Line::from(Span::styled(hint, Style::default().fg(FG_DIM)))
                        .alignment(Alignment::Right),
                ),
        );
        f.render_widget(input, chunks[1]);
    }

    // Exact Unicode-width column layout (prevents emoji/CJK shift)
    let w = chunks[3].width as usize;
    let show_minis = w >= 56;
    app.last_show_minis = show_minis;
    let mini_slot = if show_minis { 3usize } else { 0usize }; // 2-col Sixel miniature + 1 space
    let num_w = visible.len().to_string().len().max(2);
    let lead_w = 1 + mini_slot + num_w + 3; // "▎" + "[art] " + "  1  " / "  ▶  " / "  ▸  "
    let tail_w = 2usize; // "● " or "  "
    let kinds = visible.iter().any(|r| matches!(r, ListRow::Collection(_)));
    let dur_w = if kinds { 8usize } else { 5 }; // "Playlist" / " 4:09"
    let right_pad = 2usize;
    let col_gap = 2usize;
    let body_w = w.saturating_sub(lead_w + col_gap + tail_w + dur_w + right_pad);
    let title_w = (body_w * 60 / 100).max(10);
    let artist_w = body_w.saturating_sub(title_w).max(8);
    let has_any_dur = visible.iter().any(|r| match r {
        ListRow::Track(t) => !t.duration.trim().is_empty(),
        ListRow::Collection(_) => false,
    });
    let hdr_right = if has_any_dur { t("TIME") } else { "" };

    let recent = app.recent_shown().to_vec();
    let col_hdr = Line::from(vec![
        Span::raw(" ".repeat(lead_w)),
        Span::styled(pad_w(t("TITLE"), title_w), Style::default().fg(FG_DIM)),
        Span::raw(" ".repeat(col_gap)),
        Span::styled(pad_w(t("ARTIST"), artist_w), Style::default().fg(FG_DIM)),
        Span::raw(" ".repeat(tail_w)),
        Span::styled(format!("{:>width$}", hdr_right, width = dur_w), Style::default().fg(FG_DIM)),
        Span::raw(" ".repeat(right_pad)),
    ]);
    app.last_list_area = chunks[3];
    if !recent.is_empty() {
        let heading = t("Recent searches");
        // The keys are letters, so they are only offered outside the search box.
        let hint = if app.input_mode == InputMode::None { t("[x] remove  [C] clear") } else { "" };
        let gap = w.saturating_sub(lead_w + heading.width() + hint.width() + right_pad);
        let mut line = vec![
            Span::raw(" ".repeat(lead_w)),
            Span::styled(heading, Style::default().fg(FG_SOFT).add_modifier(Modifier::BOLD)),
        ];
        if gap >= col_gap {
            line.push(Span::raw(" ".repeat(gap)));
            line.push(Span::styled(hint, Style::default().fg(FG_DIM)));
        }
        f.render_widget(Paragraph::new(Line::from(line)).style(Style::default().bg(BG)), chunks[2]);
        let text_w = w.saturating_sub(lead_w + right_pad);
        let items: Vec<ListItem> = recent
            .iter()
            .enumerate()
            .map(|(i, search)| {
                let is_sel = app.list_state.selected() == Some(i)
                    && (app.recent_picked || app.input_mode == InputMode::None);
                let bg = if is_sel { SEL_BG } else { BG };
                ListItem::new(Line::from(vec![
                    Span::styled(if is_sel { "▎" } else { " " }, Style::default().fg(MINT_2).bg(bg)),
                    Span::styled(" ".repeat(mini_slot), Style::default().bg(bg)),
                    Span::styled("  ⌕  ", Style::default().fg(MINT_2).bg(bg)),
                    Span::styled(pad_w(search, text_w), Style::default().fg(FG).bg(bg)),
                    Span::styled(" ".repeat(right_pad), Style::default().bg(bg)),
                ]))
            })
            .collect();
        f.render_stateful_widget(List::new(items).style(Style::default().bg(BG)), chunks[3], &mut app.list_state);
        return;
    }
    if visible.is_empty() {
        let (msg, hint) = app.empty_text();
        f.render_widget(Paragraph::new("").style(Style::default().bg(BG)), chunks[2]);
        let empty = Paragraph::new(vec![
            Line::from(""),
            Line::from(""),
            Line::from(Span::styled(msg, Style::default().fg(FG_SOFT))),
            Line::from(""),
            Line::from(Span::styled(hint, Style::default().fg(FG_DIM))),
        ])
        .alignment(Alignment::Center)
        .style(Style::default().bg(BG));
        f.render_widget(empty, chunks[3]);
        return;
    }

    f.render_widget(Paragraph::new(col_hdr).style(Style::default().bg(BG)), chunks[2]);
    let cur_id = app.current.as_ref().map(|c| c.id.as_str());
    let selected = app.list_state.selected();
    // Only the rows on screen are built: a list can have thousands, and this runs for every frame.
    let height = chunks[3].height as usize;
    let first = first_row(app.list_state.offset(), selected, height, visible.len());
    *app.list_state.offset_mut() = first;
    let items: Vec<ListItem> = visible
        .iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(i, row)| {
            let is_sel = selected == Some(i);
            let bg = if is_sel { SEL_BG } else { BG };
            let bar = Span::styled(if is_sel { "▎" } else { " " }, Style::default().fg(MINT_2).bg(bg));
            let mini_pad = Span::styled(" ".repeat(mini_slot), Style::default().bg(bg));
            match row {
                ListRow::Track(t) => {
                    let is_cur = cur_id == Some(t.id.as_str());
                    let lead = if is_cur {
                        format!("{:>num_w$}  ", "▶")
                    } else {
                        format!("{:>num_w$}  ", i + 1)
                    };
                    let lead_col = if is_cur { MINT_2 } else { FG_DIM };
                    let title_col = if is_cur { MINT_2 } else { FG };
                    let dl = if t.local_path.is_some() { "● " } else { "  " };
                    let dur_txt = t.duration.trim();
                    ListItem::new(Line::from(vec![
                        bar,
                        mini_pad,
                        Span::styled(format!(" {lead}"), Style::default().fg(lead_col).bg(bg)),
                        Span::styled(
                            pad_w(&t.title, title_w),
                            Style::default()
                                .fg(title_col)
                                .bg(bg)
                                .add_modifier(if is_cur || is_sel { Modifier::BOLD } else { Modifier::empty() }),
                        ),
                        Span::styled(" ".repeat(col_gap), Style::default().bg(bg)),
                        Span::styled(pad_w(&t.artist, artist_w), Style::default().fg(FG_SOFT).bg(bg)),
                        Span::styled(dl, Style::default().fg(MINT_2).bg(bg)),
                        Span::styled(format!("{:>width$}", dur_txt, width = dur_w), Style::default().fg(FG_DIM).bg(bg)),
                        Span::styled(" ".repeat(right_pad), Style::default().bg(bg)),
                    ]))
                }
                ListRow::Collection(c) => {
                    let kind = collection_kind(c);
                    let clean_sub = c
                        .subtitle
                        .split_once(" • ")
                        .filter(|(h, _)| matches!(*h, "Album" | "Single" | "EP"))
                        .map(|(_, rest)| rest)
                        .unwrap_or(&c.subtitle);
                    ListItem::new(Line::from(vec![
                        bar,
                        mini_pad,
                        Span::styled(format!(" {:>num_w$}  ", "▸"), Style::default().fg(MINT_2).bg(bg)),
                        Span::styled(
                            pad_w(&c.title, title_w),
                            Style::default().fg(FG).bg(bg).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" ".repeat(col_gap), Style::default().bg(bg)),
                        Span::styled(pad_w(clean_sub, artist_w), Style::default().fg(FG_SOFT).bg(bg)),
                        Span::styled("  ", Style::default().bg(bg)),
                        Span::styled(format!("{:>width$}", kind, width = dur_w), Style::default().fg(FG_DIM).bg(bg)),
                        Span::styled(" ".repeat(right_pad), Style::default().bg(bg)),
                    ]))
                }
            }
        })
        .collect();

    f.render_widget(List::new(items).style(Style::default().bg(BG)), chunks[3]);
    if let Some((top, thumb)) = scroll_thumb(first, height, visible.len()) {
        let bar = Rect { x: chunks[3].right() - 1, y: chunks[3].y + top as u16, width: 1, height: thumb as u16 };
        let lines = vec![Line::from("▐"); thumb];
        f.render_widget(Paragraph::new(lines).style(Style::default().fg(FG_DIM)), bar);
    }
}

fn draw_player_dock(
    f: &mut ratatui::Frame,
    area: Rect,
    app: &mut App,
    right_panel_w: Option<u16>,
    snap: &PlaybackSnapshot,
) {
    let playing = snap.playing && !snap.paused;
    let w = area.width as usize;

    // Row 0: crisp hairline divider with exact ┴ junctions matching vertical borders
    let mut div_chars = vec!['─'; w];
    let left_j = SIDEBAR_WIDTH.saturating_sub(1) as usize;
    if left_j < w {
        div_chars[left_j] = '┴';
    }
    if let Some(rw) = right_panel_w {
        let right_j = w.saturating_sub(rw as usize);
        if right_j < w && right_j > left_j {
            div_chars[right_j] = '┴';
        }
    }
    let div_str: String = div_chars.into_iter().collect();
    let divider = Line::from(Span::styled(div_str, Style::default().fg(LINE_COL).bg(DOCK_BG)));

    // Row 1: Now playing + live 3-band equalizer on left, pills + hover-scrollable volume on right
    let eq = eq_inline(playing, snap.eq);
    let (now_title, now_artist) = app
        .current
        .as_ref()
        .map(|t| (t.title.as_str(), t.artist.as_str()))
        .unwrap_or((t("Nothing playing"), ""));

    // Only play or pause where there is no room for all five.
    let all = w >= 64;
    let lit = |on: bool| if on { MINT_2 } else { FG_DIM };
    let controls = [
        (if all { " ⇄ " } else { "" }, lit(app.shuffle)),
        (if all { " ◂◂ " } else { "" }, FG_SOFT),
        (if playing { " ❚❚ " } else { " ▶  " }, FG),
        (if all { " ▸▸ " } else { "" }, FG_SOFT),
        (
            match app.repeat {
                _ if !all => "",
                RepeatMode::One => " ↻1 ",
                _ => " ↻  ",
            },
            lit(app.repeat != RepeatMode::Off),
        ),
    ];
    let controls_w: usize = controls.iter().map(|c| c.0.width()).sum::<usize>() + 2;
    let vol_cells = 8usize;
    let vol_filled = if snap.muted {
        0
    } else {
        ((snap.volume_pct as f64 / 100.0) * vol_cells as f64).round() as usize
    }
    .min(vol_cells);
    let vol_pct = if snap.muted {
        "MUTE".to_owned()
    } else {
        format!("{:>3}%", snap.volume_pct)
    };
    let vol_part_w = vol_pct.len() + 1 + vol_cells + 2;
    let mut right_w = controls_w + vol_part_w;
    let mut x = area.x + w.saturating_sub(right_w) as u16;
    for ((label, _), hit) in controls.iter().zip(&mut app.last_controls) {
        *hit = Rect { x, y: area.y + 1, width: label.width() as u16, height: 1 };
        x += hit.width;
    }
    // The sleep timer, left of the buttons; left out where it would squeeze the title.
    let sleep = app
        .sleep_label()
        .map(|s| format!("{s}  "))
        .filter(|s| w >= right_w + s.width() + 24)
        .unwrap_or_default();
    app.last_sleep = Rect {
        x: area.x + w.saturating_sub(right_w + sleep.width()) as u16,
        y: area.y + 1,
        width: sleep.trim_end().width() as u16,
        height: 1,
    };
    right_w += sleep.width();
    app.last_volume_bar = Rect {
        x: area.x + w.saturating_sub(vol_cells + 2) as u16,
        y: area.y + 1,
        width: vol_cells as u16,
        height: 1,
    };
    app.last_volume_area = Rect {
        x: area.x + (w.saturating_sub(vol_part_w + 3)) as u16,
        y: area.y + 1,
        width: (vol_part_w + 3) as u16,
        height: 1,
    };
    // A slot before the title, kept while the state is unknown so that the title does not move.
    // Left out where the terminal is too narrow for it.
    let heart_w = if app.signed_in() && app.current.is_some() && w >= right_w + 24 { 2 } else { 0 };
    let liked = app.current.as_ref().and_then(|t| app.likes.get(&t.id));
    let (heart, heart_col) = match liked {
        _ if heart_w == 0 => ("", FG_DIM),
        Some(true) => ("♥ ", MINT_2),
        Some(false) => ("♡ ", FG_SOFT),
        None => ("  ", FG_DIM),
    };
    app.last_like_area = if heart_w > 0 && liked.is_some() {
        Rect { x: area.x + (2 + eq.width() + 2) as u16, y: area.y + 1, width: 2, height: 1 }
    } else {
        Rect::default()
    };
    let left_budget = w.saturating_sub(right_w + 10 + heart_w);
    let t_trunc = truncate_w(now_title, (left_budget * 60 / 100).max(12));
    let a_trunc = if now_artist.is_empty() {
        String::new()
    } else {
        truncate_w(now_artist, left_budget.saturating_sub(t_trunc.width() + 4))
    };
    let sep = if a_trunc.is_empty() { "" } else { "  ·  " };
    let left_w = 2 + eq.width() + 2 + heart_w + t_trunc.width() + sep.width() + a_trunc.width();
    let gap = w.saturating_sub(left_w + right_w);
    let vol_txt_col = if app.volume_hovered { FG } else { FG_DIM };
    let vol_bar_col = if snap.muted {
        FG_DIM
    } else if app.volume_hovered {
        MINT_3
    } else {
        MINT_2
    };

    let mut line1 = vec![
        Span::styled(
            format!("  {eq}  "),
            Style::default()
                .fg(if playing { MINT_2 } else { FG_DIM })
                .bg(DOCK_BG),
        ),
        Span::styled(heart, Style::default().fg(heart_col).bg(DOCK_BG)),
        Span::styled(
            t_trunc,
            Style::default()
                .fg(if app.current.is_some() { FG } else { FG_SOFT })
                .bg(DOCK_BG)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("{sep}{a_trunc}"), Style::default().fg(FG_SOFT).bg(DOCK_BG)),
        Span::styled(" ".repeat(gap), Style::default().bg(DOCK_BG)),
        Span::styled(sleep, Style::default().fg(MINT_2).bg(DOCK_BG)),
    ];
    line1.extend(controls.map(|(label, col)| Span::styled(label, Style::default().fg(col).bg(DOCK_BG))));
    line1.extend([
        Span::styled(format!("  {vol_pct} "), Style::default().fg(vol_txt_col).bg(DOCK_BG)),
        Span::styled("━".repeat(vol_filled), Style::default().fg(vol_bar_col).bg(DOCK_BG)),
        Span::styled("━".repeat(vol_cells - vol_filled), Style::default().fg(TRACK_COL).bg(DOCK_BG)),
        Span::styled("  ", Style::default().bg(DOCK_BG)),
    ]);

    // Row 2: Exact edge-to-edge clickable progress bar (never wraps!)
    let left_t = fmt_time(snap.position_secs);
    let right_t = fmt_time(snap.duration_secs);
    let bar_w = w.saturating_sub(2 + left_t.len() + 2 + 2 + right_t.len() + 2);
    app.last_progress_area = Rect {
        x: area.x + (2 + left_t.len() + 2) as u16,
        y: area.y + 2,
        width: bar_w as u16,
        height: 1,
    };
    let mut line2 = vec![Span::styled(format!("  {left_t}  "), Style::default().fg(FG_SOFT).bg(DOCK_BG))];
    line2.extend(bar_spans(snap.position_secs, snap.duration_secs, bar_w, MINT_2, DOCK_BG));
    line2.push(Span::styled(format!("  {right_t}  "), Style::default().fg(FG_DIM).bg(DOCK_BG)));

    let dock = Paragraph::new(vec![divider, Line::from(line1), Line::from(line2)]).style(Style::default().bg(DOCK_BG));
    f.render_widget(dock, area);
}

fn read_clipboard() -> Result<String, String> {
    #[cfg(windows)]
    {
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", "Get-Clipboard -Raw"])
            .output()
            .map_err(|e| format!("Clipboard read failed: {e}"))?;
        if !out.status.success() {
            return Err("Could not read Windows clipboard.".to_owned());
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if s.is_empty() {
            return Err("Clipboard is empty. Copy the Cookie header first.".to_owned());
        }
        Ok(s)
    }
    #[cfg(not(windows))]
    {
        for (bin, args) in [
            ("wl-paste", &["--no-newline"][..]),
            ("xclip", &["-o", "-selection", "clipboard"][..]),
            ("xsel", &["-ob"][..]),
        ] {
            if let Ok(out) = std::process::Command::new(bin).args(args).output() {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    if !s.is_empty() {
                        return Ok(s);
                    }
                }
            }
        }
        Err("Clipboard empty or missing wl-paste/xclip. Copy Cookie header first.".to_owned())
    }
}

fn clear_clipboard() {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", "Set-Clipboard -Value ''"])
            .output();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("wl-copy").arg("--clear").status();
        let _ = std::process::Command::new("xclip")
            .args(["-i", "-selection", "clipboard"])
            .stdin(std::process::Stdio::null())
            .status();
    }
}

fn draw_help(f: &mut ratatui::Frame, area: Rect) {
    let pw = 68.min(area.width);
    let ph = 18.min(area.height);
    let popup = Rect {
        x: area.width.saturating_sub(pw) / 2,
        y: area.height.saturating_sub(ph) / 2,
        width: pw,
        height: ph,
    };
    f.render_widget(Clear, popup);
    let row = |k1: &'static str, d1: &'static str, k2: &'static str, d2: &'static str| {
        Line::from(vec![
            Span::styled(format!("  {k1:<10}"), Style::default().fg(MINT_2).add_modifier(Modifier::BOLD)),
            Span::styled(format!("{d1:<22}"), Style::default().fg(FG_SOFT)),
            Span::styled(format!("{k2:<10}"), Style::default().fg(MINT_2).add_modifier(Modifier::BOLD)),
            Span::styled(d2, Style::default().fg(FG_SOFT)),
        ])
    };
    let help = Paragraph::new(vec![
        Line::from(""),
        row("1-8", t("Switch source"), "Space", t("Play / Pause")),
        row("Tab", t("Next source"), "n / p", t("Next / Prev track")),
        row("j / k", t("Move down / up"), "f / b", t("Seek +5s / -5s")),
        row("g / G", t("Top / Bottom"), "+ / -", t("Volume up / down")),
        row("Enter/l", t("Play / Open"), "m", t("Mute toggle")),
        row("Esc/h", t("Back"), "s / r", t("Shuffle / Repeat")),
        row("S / /", t("Search / Filter"), "a/e/x/C", t("Queue ops")),
        row("y / u", t("Lyrics / Up Next"), "d", t("Save offline")),
        row("[ / ]", t("Scroll lyrics"), "L", t("Refresh view")),
        row("K / ⚷", t("Sign in / Account"), "q", t("Quit")),
        row("F / ♥", t("Like / Unlike"), "P / R", t("Play / Shuffle all")),
        row("x / C", t("Forget searches"), "PgUp/PgDn", t("Page up / down")),
        row("t", t("Sleep timer"), ",", t("Settings")),
        Line::from(""),
        Line::from(Span::styled(t("  Press any key to close"), Style::default().fg(FG_DIM))),
    ])
    .style(Style::default().bg(SIDEBAR_BG))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(MINT_2))
            .title(Span::styled(t(" Keyboard Shortcuts "), Style::default().fg(FG).add_modifier(Modifier::BOLD))),
    );
    f.render_widget(help, popup);
}

fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1024 * 1024)
}

fn draw_settings(f: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let Some(s) = app.settings.as_ref() else {
        return;
    };
    let pw = 56.min(area.width);
    let ph = 9.min(area.height);
    let popup = Rect {
        x: area.width.saturating_sub(pw) / 2,
        y: area.height.saturating_sub(ph) / 2,
        width: pw,
        height: ph,
    };
    f.render_widget(Clear, popup);
    let inner_w = pw.saturating_sub(2) as usize;
    let row = |i: usize, text: String| {
        let (mark, style) = if s.row == i {
            ("▎", Style::default().fg(FG).bg(SEL_BG).add_modifier(Modifier::BOLD))
        } else {
            (" ", Style::default().fg(FG_SOFT))
        };
        Line::from(Span::styled(pad_w(&format!("{mark} {text}"), inner_w), style))
    };
    let language = match s.choice {
        None => t("Same as the system"),
        Some(Lang::En) => "English",
        Some(Lang::Pt) => "Português",
    };
    let note = if i18n::forced() { t("MINTUBE_LANG is set and wins") } else { "" };
    let close = t(" [Esc] Close ");
    let lines = vec![
        Line::from(""),
        row(0, format!("{}{language}", pad_w(t("Language"), 30))),
        row(1, format!("{} ({} MB)", t("Clear cached songs"), megabytes(s.cache_bytes))),
        Line::from(""),
        Line::from(Span::styled(format!("  {note}"), Style::default().fg(FG_DIM))),
        Line::from(""),
        Line::from(vec![Span::raw("  "), Span::styled(close, Style::default().fg(FG_DIM))]),
    ];
    let at = |x: u16, line: u16, width: u16| Rect { x: popup.x + x, y: popup.y + 1 + line, width, height: 1 };
    app.last_settings_btns =
        [at(1, 1, inner_w as u16), at(1, 2, inner_w as u16), at(3, 6, close.width() as u16)];
    let card = Paragraph::new(lines).style(Style::default().bg(SIDEBAR_BG)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(MINT_2))
            .title(Span::styled(t(" Settings "), Style::default().fg(FG).add_modifier(Modifier::BOLD))),
    );
    f.render_widget(card, popup);
}

fn draw_login_modal(f: &mut ratatui::Frame, area: Rect, app: &mut App) {
    let signed_in = app.cookie.is_some();
    let max_prof_rows = if signed_in {
        app.profiles.len().clamp(1, 6)
    } else {
        0
    };
    let desired_h: u16 = if signed_in {
        (14 + max_prof_rows as u16).min(22)
    } else {
        19
    };
    let pw = 76.min(area.width.saturating_sub(2));
    let ph = desired_h.min(area.height.saturating_sub(2));
    let popup = Rect {
        x: area.width.saturating_sub(pw) / 2,
        y: area.height.saturating_sub(ph) / 2,
        width: pw,
        height: ph,
    };
    f.render_widget(Clear, popup);

    let inner_w = pw.saturating_sub(4) as usize;
    let (badge_col, badge_txt) = match &app.auth_status {
        AuthStatus::SignedIn {
            account_name,
            is_premium: true,
        } => (
            MINT_3,
            format!(
                "● Signed in as {} · YouTube Premium",
                account_name.as_deref().unwrap_or("Account")
            ),
        ),
        AuthStatus::SignedIn { account_name, .. } => (
            MINT_2,
            format!(
                "● Signed in as {}",
                account_name.as_deref().unwrap_or("Account")
            ),
        ),
        AuthStatus::Expired { .. } => (WARN, "● Session expired — sign in again".to_owned()),
        AuthStatus::Unknown { .. } => (FG_SOFT, "● Session not checked".to_owned()),
        AuthStatus::Guest => (
            FG_SOFT,
            t("● Guest mode — sign in for Home, Playlists & Premium").to_owned(),
        ),
    };

    let msg_col = if app.login_err {
        ERR
    } else if app.login_busy {
        MINT_2
    } else {
        MINT_3
    };
    let msg_prefix = if app.login_busy {
        format!("{} ", SPINNER[app.tick % SPINNER.len()])
    } else {
        String::new()
    };

    let btn_open = t(" [1] ↗ Browser ");
    let btn_paste = if signed_in { t(" [2] Paste Cookie ") } else { t(" [2] Paste & Sign In ") };
    let btn_refresh = t(" [r] Refresh ");
    let btn_out = t(" [x] Out ");
    let btn_close = t(" [Esc] Close ");

    app.last_profile_rows.clear();
    let mut lines: Vec<Line> = vec![
        Line::from(""),
        Line::from(Span::styled(
            format!("  {}", truncate_w(&badge_txt, inner_w)),
            Style::default().fg(badge_col).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("  {}", "─".repeat(inner_w.saturating_sub(2))),
            Style::default().fg(LINE_COL),
        )),
    ];

    if signed_in {
        lines.push(Line::from(vec![
            Span::styled("  PROFILES  ", Style::default().fg(MINT_2).add_modifier(Modifier::BOLD)),
            Span::styled("↑/↓ + Enter or click to switch channel / Brand Account", Style::default().fg(FG_DIM)),
        ]));
        if app.profiles_loading && app.profiles.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("  {} Loading account profiles…", SPINNER[app.tick % SPINNER.len()]),
                Style::default().fg(FG_SOFT),
            )));
        } else if app.profiles.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No alternate profiles returned (press [r] to refresh).",
                Style::default().fg(FG_DIM),
            )));
        } else {
            let total = app.profiles.len();
            let win = max_prof_rows.min(total);
            let start = if app.profile_cursor >= win {
                (app.profile_cursor + 1).saturating_sub(win)
            } else {
                0
            };
            for idx in start..(start + win) {
                let p = &app.profiles[idx];
                let row_y = popup.y + 1 + lines.len() as u16;
                app.last_profile_rows.push((row_y, idx));
                let is_cur = idx == app.profile_cursor;
                let bg = if is_cur { SEL_BG } else { SIDEBAR_BG };
                let bar = if is_cur { "▎" } else { " " };
                let dot = if p.is_selected { "●" } else { "○" };
                let dot_col = if p.is_selected { MINT_3 } else { FG_DIM };
                let mut meta = String::new();
                if !p.handle.is_empty() {
                    meta.push_str("  ");
                    meta.push_str(&p.handle);
                }
                if !p.byline.is_empty() {
                    meta.push_str(" · ");
                    meta.push_str(&p.byline);
                }
                let label = format!("{}. {}{}", idx + 1, p.name, meta);
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(bar, Style::default().fg(MINT_2).bg(bg)),
                    Span::styled(format!(" {dot} "), Style::default().fg(dot_col).bg(bg)),
                    Span::styled(
                        pad_w(&label, inner_w.saturating_sub(7)),
                        Style::default()
                            .fg(if p.is_selected { MINT_3 } else if is_cur { FG } else { FG_SOFT })
                            .bg(bg)
                            .add_modifier(if p.is_selected || is_cur { Modifier::BOLD } else { Modifier::empty() }),
                    ),
                ]));
            }
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  Tip: To re-authenticate, click [1] Browser, copy Cookie (F12), then [2].",
            Style::default().fg(FG_DIM),
        )));
        lines.push(Line::from(""));
    } else {
        lines.extend([
            Line::from(vec![
                Span::styled("  STEP 1  ", Style::default().fg(MINT_2).add_modifier(Modifier::BOLD)),
                Span::styled("Click ", Style::default().fg(FG_SOFT)),
                Span::styled("[1] ↗ Browser", Style::default().fg(FG).add_modifier(Modifier::BOLD)),
                Span::styled(" & sign in to music.youtube.com", Style::default().fg(FG_SOFT)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled("  STEP 2  ", Style::default().fg(MINT_2).add_modifier(Modifier::BOLD)),
                Span::styled("In that browser window, copy your Cookie header:", Style::default().fg(FG)),
            ]),
            Line::from(vec![
                Span::styled("          1. Press ", Style::default().fg(FG_SOFT)),
                Span::styled("F12", Style::default().fg(MINT_3).add_modifier(Modifier::BOLD)),
                Span::styled(" → click ", Style::default().fg(FG_SOFT)),
                Span::styled("Network", Style::default().fg(MINT_3).add_modifier(Modifier::BOLD)),
                Span::styled(" → press ", Style::default().fg(FG_SOFT)),
                Span::styled("F5", Style::default().fg(MINT_3).add_modifier(Modifier::BOLD)),
                Span::styled(" to reload", Style::default().fg(FG_SOFT)),
            ]),
            Line::from(vec![
                Span::styled("          2. Click any ", Style::default().fg(FG_SOFT)),
                Span::styled("music.youtube.com", Style::default().fg(FG).add_modifier(Modifier::BOLD)),
                Span::styled(" request → ", Style::default().fg(FG_SOFT)),
                Span::styled("Headers", Style::default().fg(MINT_3).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(vec![
                Span::styled("          3. Right-click ", Style::default().fg(FG_SOFT)),
                Span::styled("Cookie", Style::default().fg(MINT_3).add_modifier(Modifier::BOLD)),
                Span::styled(" (under Request Headers) → ", Style::default().fg(FG_SOFT)),
                Span::styled("Copy Value", Style::default().fg(FG).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(Span::styled(
                "          4. Close the private window WITHOUT signing out",
                Style::default().fg(FG_DIM),
            )),
            Line::from(""),
            Line::from(vec![
                Span::styled("  STEP 3  ", Style::default().fg(MINT_2).add_modifier(Modifier::BOLD)),
                Span::styled("Click ", Style::default().fg(FG_SOFT)),
                Span::styled("Paste & Sign In", Style::default().fg(FG).add_modifier(Modifier::BOLD)),
                Span::styled(" (clipboard is cleared right after save)", Style::default().fg(FG_DIM)),
            ]),
            Line::from(""),
        ]);
    }

    lines.push(Line::from(Span::styled(
        format!("  {}", truncate_w(&format!("{msg_prefix}{}", app.login_msg), inner_w)),
        Style::default().fg(msg_col),
    )));
    lines.push(Line::from(""));

    let btn_row_y = popup.y + 1 + lines.len() as u16;
    lines.push(Line::from(vec![
        Span::raw("  "),
        Span::styled(
            btn_open,
            Style::default()
                .fg(BG)
                .bg(MINT_2)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            btn_paste,
            Style::default()
                .fg(FG)
                .bg(SEL_BG)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            if signed_in { btn_refresh } else { "" },
            Style::default().fg(FG_SOFT).bg(DOCK_BG),
        ),
        Span::raw(if signed_in { "  " } else { "" }),
        Span::styled(
            if signed_in { btn_out } else { "" },
            Style::default().fg(ERR).bg(DOCK_BG),
        ),
        Span::raw("  "),
        Span::styled(btn_close, Style::default().fg(FG_DIM).bg(SIDEBAR_BG)),
    ]));

    let mut bx = popup.x + 1 + 2;
    app.last_login_btns[0] = Rect {
        x: bx,
        y: btn_row_y,
        width: btn_open.width() as u16,
        height: 1,
    };
    bx += btn_open.width() as u16 + 2;
    app.last_login_btns[1] = Rect {
        x: bx,
        y: btn_row_y,
        width: btn_paste.width() as u16,
        height: 1,
    };
    bx += btn_paste.width() as u16 + 2;
    if signed_in {
        app.last_login_btns[2] = Rect {
            x: bx,
            y: btn_row_y,
            width: btn_refresh.width() as u16,
            height: 1,
        };
        bx += btn_refresh.width() as u16 + 2;
        app.last_login_btns[3] = Rect {
            x: bx,
            y: btn_row_y,
            width: btn_out.width() as u16,
            height: 1,
        };
        bx += btn_out.width() as u16 + 2;
    } else {
        app.last_login_btns[2] = Rect::default();
        app.last_login_btns[3] = Rect::default();
    }
    app.last_login_close = Rect {
        x: bx,
        y: btn_row_y,
        width: btn_close.width() as u16,
        height: 1,
    };

    let card = Paragraph::new(lines).style(Style::default().bg(SIDEBAR_BG)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(MINT_2))
            .title(Span::styled(
                t(" ⚷ Sign in to YouTube Music "),
                Style::default().fg(FG).add_modifier(Modifier::BOLD),
            )),
    );
    f.render_widget(card, popup);
}

pub fn run() -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    // Enable SGR any-motion tracking so hovering the volume slider lights up cleanly.
    let _ = stdout.write_all(b"\x1b[?1003h");
    let _ = stdout.flush();
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new();
    let res = (|| -> io::Result<()> {
        let mut needs_draw = true;
        let mut sleep_shown = None;
        loop {
            if app.handle_bg() {
                needs_draw = true;
            }
            let snap = app.audio.snapshot();
            let active_anim = (snap.playing && !snap.paused) || app.busy;
            if app.message_expired() {
                app.show_count();
                needs_draw = true;
            }
            let sleep_label = app.sleep_label();
            if sleep_label != sleep_shown {
                sleep_shown = sleep_label;
                needs_draw = true;
            }
            if needs_draw || active_anim {
                needs_draw = false;
                if app.needs_sixel_clear {
                    app.needs_sixel_clear = false;
                    let _ = terminal.clear();
                    app.last_sixel_key = None;
                    app.last_mini_rows.clear();
                }
                let visible = app.visible_rows();
                let mut drew_right = false;
                let mut term_area = Rect::default();
                terminal.draw(|f| {
                    let area = f.area();
                    term_area = area;
                    let root = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints([Constraint::Min(8), Constraint::Length(3)])
                        .split(area);

                    let right_w = if app.show_right && area.width >= 118 {
                        Some(if area.width >= 134 { 36 } else { RIGHT_PANEL_WIDTH })
                    } else {
                        None
                    };
                    let body = if let Some(rw) = right_w {
                        Layout::default()
                            .direction(Direction::Horizontal)
                            .constraints([
                                Constraint::Length(SIDEBAR_WIDTH),
                                Constraint::Min(30),
                                Constraint::Length(rw),
                            ])
                            .split(root[0])
                    } else {
                        Layout::default()
                            .direction(Direction::Horizontal)
                            .constraints([Constraint::Length(SIDEBAR_WIDTH), Constraint::Min(24)])
                            .split(root[0])
                    };

                    draw_sidebar(f, body[0], &mut app);
                    draw_main(f, body[1], &mut app, &visible);
                    if right_w.is_some() {
                        drew_right = true;
                        draw_right_panel(f, body[2], &mut app, &snap);
                    }
                    draw_player_dock(f, root[1], &mut app, right_w, &snap);

                    if app.show_help {
                        draw_help(f, area);
                    }
                    if app.show_login {
                        draw_login_modal(f, area, &mut app);
                    }
                    draw_settings(f, area, &mut app);
                })?;
                app.load_more_if_near_end(visible.len());

                // Emit full-color album art / exact MinTube logo (Kitty lossless RGBA or Sixel).
                if drew_right && !app.show_help && !app.show_login && app.settings.is_none() && term_area.width > 0 && term_area.height > 0 {
                    let art = app.last_art_area;
                    let (cell_w, cell_h) = app.cell_px;
                    let (side_px, _, _) =
                        compute_art_geometry(art.width, art.height, cell_w, cell_h, app.kitty_gfx);
                    // Re-decode cover at the exact cell-pixel size if layout changed (e.g. after resize).
                    if let Some(cur_track) = app.current.clone() {
                        if app
                            .cover_sixel
                            .as_ref()
                            .map(|(id, s, _)| id == &cur_track.id && *s != side_px)
                            .unwrap_or(false)
                        {
                            app.spawn_cover(cur_track);
                        }
                    }
                    let matched_cover = app.current.as_ref().and_then(|t| {
                        app.cover_sixel
                            .as_ref()
                            .filter(|(id, _, _)| id == &t.id)
                            .map(|(id, s, d)| (id.clone(), *s, d.clone()))
                    });
                    let (cur_key, draw_side_px, cover_override) = match matched_cover {
                        Some((id, s, d)) => (id, s, Some(d)),
                        None => ("__logo__".to_owned(), side_px, None),
                    };
                    let full_key = (cur_key.clone(), art, draw_side_px);
                    if app.last_sixel_key.as_ref() != Some(&full_key) {
                        let art_data = if let Some(d) = cover_override {
                            Some(d)
                        } else {
                            if app.logo_sixel.as_ref().map(|(s, _)| *s) != Some(side_px) {
                                app.logo_sixel = decode_to_square_rgba(LOGO_BYTES, side_px).map(|im| {
                                    let enc = if app.kitty_gfx {
                                        EncodedArt::Kitty(im)
                                    } else {
                                        EncodedArt::Sixel(encode_sixel(&im, BG_RGB))
                                    };
                                    (side_px, enc)
                                });
                            }
                            app.logo_sixel.as_ref().map(|(_, d)| d.clone())
                        };
                        if let Some(art_data) = art_data {
                            let draw_cols = draw_side_px.div_ceil(cell_w).min(art.width as u32) as u16;
                            let draw_rows = draw_side_px.div_ceil(cell_h).min(art.height as u32) as u16;
                            let col = art.x + art.width.saturating_sub(draw_cols) / 2 + 1;
                            let row = art.y + art.height.saturating_sub(draw_rows) / 2 + 1;
                            let out = terminal.backend_mut();
                            let _ = write!(out, "\x1b7");
                            if app.kitty_gfx {
                                let _ = write!(out, "{}", kitty_delete_id(1));
                            }
                            let blank = " ".repeat(art.width as usize);
                            for dy in 0..art.height {
                                let _ = write!(
                                    out,
                                    "\x1b[{};{}H\x1b[48;2;19;17;21m{blank}",
                                    art.y + dy + 1,
                                    art.x + 1
                                );
                            }
                            let payload = match art_data {
                                EncodedArt::Sixel(s) => s,
                                EncodedArt::Kitty(img) => encode_kitty(&img, 1, draw_cols, draw_rows),
                            };
                            let _ = write!(out, "\x1b[{row};{col}H{payload}\x1b[0m\x1b8");
                            let _ = out.flush();
                        }
                        app.last_sixel_key = Some(full_key);
                    }
                } else if app.last_sixel_key.take().is_some() {
                    if app.kitty_gfx {
                        let out = terminal.backend_mut();
                        let _ = write!(out, "{}", kitty_delete_all());
                        let _ = out.flush();
                    } else {
                        let _ = terminal.clear();
                    }
                }

                // Blit album miniatures (2x1 cells each) beside visible picker rows.
                if app.last_show_minis && !app.show_help && !app.show_login && app.settings.is_none() && !visible.is_empty() && app.last_list_area.height > 0 {
                    let la = app.last_list_area;
                    let mini_col = la.x + 2;
                    let offset = app.list_state.offset();
                    let mut active_rows = HashSet::new();
                    let mut buf_out = String::new();
                    for dy in 0..la.height {
                        let idx = offset + dy as usize;
                        let row_y = la.y + dy + 1;
                        let Some(item) = visible.get(idx) else {
                            if let Some((old_col, _, _, _)) = app.last_mini_rows.remove(&row_y) {
                                use std::fmt::Write as _;
                                if app.kitty_gfx {
                                    let _ = write!(buf_out, "{}", kitty_delete_id(100 + row_y as u32));
                                }
                                let _ = write!(buf_out, "\x1b[{row_y};{old_col}H\x1b[48;2;19;17;21m  ");
                            }
                            continue;
                        };
                        let (id, thumb) = match item {
                            ListRow::Track(t) => (&t.id, t.thumb_url.as_deref()),
                            ListRow::Collection(c) => (&c.browse_id, c.thumb_url.as_deref()),
                        };
                        let is_sel = app.list_state.selected() == Some(idx);
                        let is_cur = app.current.as_ref().map(|t| t.id.as_str()) == Some(id.as_str());
                        active_rows.insert(row_y);
                        if let Some(mini) = app.mini_sixels.get(id) {
                            let key_same = app
                                .last_mini_rows
                                .get(&row_y)
                                .map(|(c, oid, sel, cur)| *c == mini_col && oid == id && *sel == is_sel && *cur == is_cur)
                                .unwrap_or(false);
                            if !key_same {
                                use std::fmt::Write as _;
                                let bg_sgr = if is_sel { "37;34;43" } else { "19;17;21" };
                                let payload = match mini {
                                    EncodedArt::Sixel(s) => s.clone(),
                                    EncodedArt::Kitty(img) => encode_kitty(img, 100 + row_y as u32, 2, 1),
                                };
                                let _ = write!(
                                    buf_out,
                                    "\x1b[{row_y};{mini_col}H\x1b[48;2;{bg_sgr}m  \x1b[{row_y};{mini_col}H{payload}"
                                );
                                app.last_mini_rows.insert(row_y, (mini_col, id.clone(), is_sel, is_cur));
                            }
                        } else {
                            if let Some((old_col, _, _, _)) = app.last_mini_rows.remove(&row_y) {
                                use std::fmt::Write as _;
                                let bg_sgr = if is_sel { "37;34;43" } else { "19;17;21" };
                                if app.kitty_gfx {
                                    let _ = write!(buf_out, "{}", kitty_delete_id(100 + row_y as u32));
                                }
                                let _ = write!(buf_out, "\x1b[{row_y};{old_col}H\x1b[48;2;{bg_sgr}m  ");
                            }
                            if (thumb.is_some() || id.len() == 11) && app.mini_requested.insert(id.clone()) {
                                let _ = app.mini_tx.send((id.clone(), thumb.map(str::to_owned)));
                            }
                        }
                    }
                    let stale: Vec<u16> = app
                        .last_mini_rows
                        .keys()
                        .copied()
                        .filter(|r| !active_rows.contains(r))
                        .collect();
                    for r in stale {
                        if let Some((old_col, _, _, _)) = app.last_mini_rows.remove(&r) {
                            use std::fmt::Write as _;
                            if app.kitty_gfx {
                                let _ = write!(buf_out, "{}", kitty_delete_id(100 + r as u32));
                            }
                            let _ = write!(buf_out, "\x1b[{r};{old_col}H\x1b[48;2;19;17;21m  ");
                        }
                    }
                    if !buf_out.is_empty() {
                        let out = terminal.backend_mut();
                        let _ = write!(out, "\x1b7{buf_out}\x1b[0m\x1b8");
                        let _ = out.flush();
                    }
                } else if !app.last_mini_rows.is_empty() {
                    let out = terminal.backend_mut();
                    if app.kitty_gfx {
                        let mut del = String::new();
                        for r in app.last_mini_rows.keys().copied() {
                            del.push_str(&kitty_delete_id(100 + r as u32));
                        }
                        let _ = write!(out, "{del}");
                    } else {
                        use std::fmt::Write as _;
                        let mut clr = String::new();
                        for (&r, &(old_col, _, _, _)) in &app.last_mini_rows {
                            let _ = write!(clr, "\x1b[{r};{old_col}H\x1b[48;2;19;17;21m  ");
                        }
                        let _ = write!(out, "\x1b7{clr}\x1b[0m\x1b8");
                    }
                    let _ = out.flush();
                    app.last_mini_rows.clear();
                }
            }

            let mut poll_ms = if active_anim { 65 } else { 250 };
            if let Some(wait) = app.next_search_wait_ms() {
                poll_ms = poll_ms.min(wait.max(10));
            }
            if event::poll(Duration::from_millis(poll_ms))? {
                needs_draw = true;
                let visible = app.visible_rows();
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        if app.show_help {
                            app.show_help = false;
                            app.needs_sixel_clear = !app.kitty_gfx;
                            continue;
                        }
                        if app.show_login {
                            match key.code {
                                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('K') => {
                                    app.show_login = false;
                                    app.needs_sixel_clear = !app.kitty_gfx;
                                    app.last_sixel_key = None;
                                    app.last_mini_rows.clear();
                                }
                                KeyCode::Up | KeyCode::Char('k') if !app.profiles.is_empty() => {
                                    app.profile_cursor = app.profile_cursor.saturating_sub(1);
                                }
                                KeyCode::Down | KeyCode::Char('j') if !app.profiles.is_empty() => {
                                    if app.profile_cursor + 1 < app.profiles.len() {
                                        app.profile_cursor += 1;
                                    }
                                }
                                KeyCode::Enter if app.cookie.is_some() && !app.profiles.is_empty() => {
                                    app.switch_profile_to(app.profile_cursor);
                                }
                                KeyCode::Char('1') | KeyCode::Char('o') => app.spawn_open_browser(),
                                KeyCode::Char('2') | KeyCode::Char('p') | KeyCode::Enter => {
                                    app.login_from_clipboard();
                                }
                                KeyCode::Char('r') if app.cookie.is_some() => {
                                    app.login_busy = true;
                                    app.login_err = false;
                                    app.login_msg = "Refreshing session & profiles…".to_owned();
                                    app.spawn_auth_refresh(true);
                                    app.spawn_fetch_profiles();
                                }
                                KeyCode::Char('x') if app.cookie.is_some() => {
                                    app.sign_out_in_app();
                                }
                                _ => {}
                            }
                            continue;
                        }
                        if let Some(row) = app.settings.as_ref().map(|s| s.row) {
                            match key.code {
                                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char(',') => app.close_settings(),
                                KeyCode::Up | KeyCode::Char('k') | KeyCode::Down | KeyCode::Char('j') => {
                                    let down = matches!(key.code, KeyCode::Down | KeyCode::Char('j'));
                                    if let Some(s) = app.settings.as_mut() {
                                        s.row = usize::from(down);
                                    }
                                }
                                KeyCode::Enter => app.change_setting(row),
                                _ => {}
                            }
                            continue;
                        }
                        if app.input_mode != InputMode::None {
                            match key.code {
                                KeyCode::Esc => {
                                    if app.input_mode == InputMode::Filter {
                                        app.filter_text.clear();
                                        app.needs_sixel_clear = !app.kitty_gfx;
                                    }
                                    app.input_mode = InputMode::None;
                                }
                                KeyCode::Enter => {
                                    let mode = app.input_mode;
                                    app.input_mode = InputMode::None;
                                    if mode == InputMode::Search {
                                        if app.recent_shown().is_empty() {
                                            app.spawn_search();
                                            app.remember_search();
                                        } else if app.recent_picked {
                                            app.activate_selected();
                                        }
                                    }
                                }
                                KeyCode::Down | KeyCode::Up
                                    if app.input_mode == InputMode::Search && !app.recent_shown().is_empty() =>
                                {
                                    if app.recent_picked {
                                        app.move_sel(if key.code == KeyCode::Down { 1 } else { -1 });
                                    } else {
                                        app.recent_picked = true;
                                        app.list_state.select(Some(0));
                                    }
                                }
                                KeyCode::Backspace => match app.input_mode {
                                    InputMode::Search => {
                                        app.search_query.pop();
                                        app.recent_picked = false;
                                        app.typed_search();
                                    }
                                    InputMode::Filter => {
                                        app.filter_text.pop();
                                        app.list_state.select(Some(0));
                                        app.needs_sixel_clear = !app.kitty_gfx;
                                    }
                                    InputMode::None => {}
                                },
                                KeyCode::Char(c) => match app.input_mode {
                                    InputMode::Search => {
                                        app.search_query.push(c);
                                        app.recent_picked = false;
                                        app.typed_search();
                                    }
                                    InputMode::Filter => {
                                        app.filter_text.push(c);
                                        app.list_state.select(Some(0));
                                        app.needs_sixel_clear = !app.kitty_gfx;
                                    }
                                    InputMode::None => {}
                                },
                                _ => {}
                            }
                            continue;
                        }
                        match key.code {
                            KeyCode::Char('q') => break,
                            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                            KeyCode::Char('?') => {
                                app.show_help = true;
                                app.needs_sixel_clear = !app.kitty_gfx;
                            }
                            KeyCode::Char(',') => app.open_settings(),
                            KeyCode::Char('1') => app.switch_source(Source::Home),
                            KeyCode::Char('2') => app.switch_source(Source::Playlists),
                            KeyCode::Char('3') => app.switch_source(Source::Fav),
                            KeyCode::Char('4') => app.switch_source(Source::Albums),
                            KeyCode::Char('5') => app.switch_source(Source::Artists),
                            KeyCode::Char('6') => app.switch_source(Source::Search),
                            KeyCode::Char('7') => app.switch_source(Source::Queue),
                            KeyCode::Char('8') => app.switch_source(Source::Downloads),
                            KeyCode::Tab => {
                                let i = (app.source.index() + 1) % SOURCES.len();
                                app.switch_source(SOURCES[i]);
                            }
                            KeyCode::BackTab => {
                                let i = (app.source.index() + SOURCES.len() - 1) % SOURCES.len();
                                app.switch_source(SOURCES[i]);
                            }
                            KeyCode::Char('S') => {
                                app.filter_text.clear();
                                app.input_mode = InputMode::Search;
                                app.recent_picked = false;
                            }
                            KeyCode::Char('/') => app.input_mode = InputMode::Filter,
                            KeyCode::Char('y') => app.show_right = !app.show_right,
                            KeyCode::Char('u') => {
                                app.right_tab = match app.right_tab {
                                    RightTab::Lyrics => RightTab::UpNext,
                                    RightTab::UpNext => RightTab::Lyrics,
                                };
                            }
                            KeyCode::Char(']') => {
                                let max_s = app
                                    .last_wrapped_lyrics_len
                                    .saturating_sub(app.last_lyrics_area.height as usize);
                                app.lyrics_scroll = (app.lyrics_scroll + 2).min(max_s);
                                app.lyrics_auto_scroll = false;
                            }
                            KeyCode::Char('[') => {
                                app.lyrics_scroll = app.lyrics_scroll.saturating_sub(2);
                                app.lyrics_auto_scroll = false;
                            }
                            KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('h') => {
                                if !app.filter_text.is_empty() {
                                    app.filter_text.clear();
                                    app.list_state.select((app.shown_len() > 0).then_some(0));
                                    app.needs_sixel_clear = !app.kitty_gfx;
                                } else if app.sub_view.take().is_some() {
                                    app.open_seq += 1;
                                    app.show_count();
                                    app.list_state.select(Some(0));
                                    app.needs_sixel_clear = !app.kitty_gfx;
                                }
                            }
                            KeyCode::Char('j') | KeyCode::Down => app.move_sel(1),
                            KeyCode::Char('k') | KeyCode::Up => app.move_sel(-1),
                            KeyCode::PageDown => app.move_sel(app.last_list_area.height.max(2) as isize - 1),
                            KeyCode::PageUp => app.move_sel(1 - app.last_list_area.height.max(2) as isize),
                            KeyCode::Char('g') | KeyCode::Home => app.list_state.select((app.shown_len() > 0).then_some(0)),
                            KeyCode::Char('G') | KeyCode::End => {
                                app.list_state.select(app.shown_len().checked_sub(1));
                                app.last_view = None;
                            }
                            KeyCode::Enter | KeyCode::Char('l') => app.activate_selected(),
                            KeyCode::Char(' ') => app.play_pause(),
                            KeyCode::Char('t') => app.step_sleep(),
                            KeyCode::Char('n') => app.skip(1, false),
                            KeyCode::Char('p') => app.skip(-1, false),
                            KeyCode::Char('f') => app.audio.seek_relative(5),
                            KeyCode::Char('F') => app.toggle_like(),
                            KeyCode::Char('b') => app.audio.seek_relative(-5),
                            KeyCode::Char('+') | KeyCode::Char('=') => {
                                save_volume_pct(app.audio.adjust_volume(5));
                            }
                            KeyCode::Char('-') => {
                                save_volume_pct(app.audio.adjust_volume(-5));
                            }
                            KeyCode::Char('m') => app.audio.toggle_mute(),
                            KeyCode::Char('a') => app.queue_selected(false),
                            KeyCode::Char('e') => app.queue_selected(true),
                            KeyCode::Char('x') | KeyCode::Delete => {
                                if app.recent_shown().is_empty() {
                                    app.remove_selected_from_queue();
                                } else {
                                    app.remove_selected_recent();
                                }
                            }
                            KeyCode::Char('C') if !app.recent_shown().is_empty() => app.clear_recent(),
                            KeyCode::Char('C') => {
                                app.queue.clear();
                                app.queue_seq += 1;
                                app.queue_original = None;
                                app.shuffle = false;
                                app.queue_idx = None;
                                app.needs_sixel_clear = !app.kitty_gfx;
                                app.set_status(t("Queue cleared"), false);
                            }
                            KeyCode::Char('s') => app.toggle_shuffle(),
                            KeyCode::Char('P') => app.play_all(false),
                            KeyCode::Char('R') => app.play_all(true),
                            KeyCode::Char('r') => app.cycle_repeat(),
                            KeyCode::Char('L') => app.load_source(app.source, true),
                            KeyCode::Char('d') => app.download_selected(),
                            KeyCode::Char('K') => app.open_login_modal(),
                            _ => {}
                        }
                    }
                    Event::Resize(_, _) => {
                        app.cell_px = query_cell_px();
                        app.logo_sixel = None;
                        app.needs_sixel_clear = !app.kitty_gfx;
                        app.last_sixel_key = None;
                        app.last_mini_rows.clear();
                    }
                    Event::Mouse(me) => {
                        let va = app.last_volume_area;
                        let lya = app.last_lyrics_area;
                        let ar = app.last_auth_row;
                        let over_vol = me.row == va.y && me.column >= va.x && me.column < va.x + va.width;
                        let over_auth = me.row == ar.y && me.column >= ar.x && me.column < ar.x + ar.width;
                        let over_lyrics = app.show_right
                            && app.right_tab == RightTab::Lyrics
                            && app.last_wrapped_lyrics_len > 0
                            && me.column >= lya.x
                            && me.column < lya.x + lya.width
                            && me.row >= lya.y
                            && me.row < lya.y + lya.height;
                        app.volume_hovered = over_vol;
                        app.auth_hovered = over_auth;
                        if app.settings.is_some() {
                            if let MouseEventKind::Down(MouseButton::Left) = me.kind {
                                let at = (me.column, me.row).into();
                                match app.last_settings_btns.iter().position(|r| r.contains(at)) {
                                    Some(2) => app.close_settings(),
                                    Some(row) => app.change_setting(row),
                                    None => {}
                                }
                            }
                            continue;
                        }
                        if app.show_login {
                            if let MouseEventKind::Down(MouseButton::Left) = me.kind {
                                let hit = |r: Rect| {
                                    r.width > 0
                                        && me.column >= r.x
                                        && me.column < r.x + r.width
                                        && me.row >= r.y
                                        && me.row < r.y + r.height
                                };
                                if let Some(&(_, pidx)) = app
                                    .last_profile_rows
                                    .iter()
                                    .find(|(y, _)| *y == me.row)
                                {
                                    app.switch_profile_to(pidx);
                                } else if hit(app.last_login_btns[0]) {
                                    app.spawn_open_browser();
                                } else if hit(app.last_login_btns[1]) {
                                    app.login_from_clipboard();
                                } else if hit(app.last_login_btns[2]) && app.cookie.is_some() {
                                    app.login_busy = true;
                                    app.login_err = false;
                                    app.login_msg = "Refreshing session & profiles…".to_owned();
                                    app.spawn_auth_refresh(true);
                                    app.spawn_fetch_profiles();
                                } else if hit(app.last_login_btns[3]) && app.cookie.is_some() {
                                    app.sign_out_in_app();
                                } else if hit(app.last_login_close) {
                                    app.show_login = false;
                                    app.needs_sixel_clear = !app.kitty_gfx;
                                    app.last_sixel_key = None;
                                    app.last_mini_rows.clear();
                                }
                            }
                            continue;
                        }
                        match me.kind {
                        MouseEventKind::Moved => {}
                        MouseEventKind::ScrollDown => {
                            if over_vol {
                                save_volume_pct(app.audio.adjust_volume(-5));
                            } else if over_lyrics {
                                let max_s = app.last_wrapped_lyrics_len.saturating_sub(lya.height as usize);
                                app.lyrics_scroll = (app.lyrics_scroll + 3).min(max_s);
                                app.lyrics_auto_scroll = false;
                            } else {
                                app.move_sel(3);
                            }
                        }
                        MouseEventKind::ScrollUp => {
                            if over_vol {
                                save_volume_pct(app.audio.adjust_volume(5));
                            } else if over_lyrics {
                                app.lyrics_scroll = app.lyrics_scroll.saturating_sub(3);
                                app.lyrics_auto_scroll = false;
                            } else {
                                app.move_sel(-3);
                            }
                        }
                        MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Drag(MouseButton::Left)
                            if app.over_scroll_bar(me.column, me.row, visible.len()) =>
                        {
                            app.scroll_to(me.row);
                        }
                        MouseEventKind::Down(MouseButton::Left) => {
                            let pa = app.last_progress_area;
                            let la = app.last_list_area;
                            if over_lyrics {
                                let snap = app.audio.snapshot();
                                if snap.duration_secs > 0 && app.last_wrapped_lyrics_len > 0 {
                                    let clicked = (app.lyrics_scroll + (me.row - lya.y) as usize)
                                        .min(app.last_wrapped_lyrics_len.saturating_sub(1));
                                    let target = if app.lyrics_synced {
                                        app.lyrics_wrapped
                                            .get(clicked)
                                            .and_then(|(ms, _)| *ms)
                                            .map(|ms| (ms / 1000) as i64)
                                            .unwrap_or_else(|| {
                                                lyrics_target_secs(
                                                    clicked,
                                                    snap.duration_secs,
                                                    app.last_wrapped_lyrics_len,
                                                )
                                            })
                                    } else {
                                        lyrics_target_secs(
                                            clicked,
                                            snap.duration_secs,
                                            app.last_wrapped_lyrics_len,
                                        )
                                    };
                                    app.lyrics_auto_scroll = true;
                                    app.audio.seek_relative(target - snap.position_secs as i64);
                                }
                            } else if me.row == pa.y
                                && me.column >= pa.x
                                && me.column < pa.x + pa.width
                                && pa.width > 0
                            {
                                let snap = app.audio.snapshot();
                                if snap.duration_secs > 0 {
                                    let ratio = (me.column - pa.x) as f64 / pa.width as f64;
                                    let target = (ratio * snap.duration_secs as f64) as i64;
                                    app.audio.seek_relative(target - snap.position_secs as i64);
                                }
                            } else if over_auth {
                                app.open_login_modal();
                            } else if let Some(i) =
                                app.last_controls.iter().position(|c| c.contains((me.column, me.row).into()))
                            {
                                app.press_control(i);
                            } else if app.last_sleep.contains((me.column, me.row).into()) {
                                app.step_sleep();
                            } else if app.last_volume_bar.contains((me.column, me.row).into()) {
                                let cell = (me.column - app.last_volume_bar.x + 1) as i32;
                                let want = cell * 100 / app.last_volume_bar.width as i32;
                                let now = app.audio.snapshot().volume_pct as i32;
                                save_volume_pct(app.audio.adjust_volume(want - now));
                            } else if app.last_like_area.contains((me.column, me.row).into()) {
                                app.toggle_like();
                            } else if app.last_play_all_area.contains((me.column, me.row).into()) {
                                app.play_all(false);
                            } else if app.last_shuffle_all_area.contains((me.column, me.row).into()) {
                                app.play_all(true);
                            } else if let Some(&(_, src)) = app
                                .last_sidebar_rows
                                .iter()
                                .find(|(y, _)| *y == me.row && me.column < SIDEBAR_WIDTH)
                            {
                                app.switch_source(src);
                            } else if me.column >= la.x
                                && me.column < la.x + la.width
                                && me.row >= la.y
                                && me.row < la.y + la.height
                            {
                                let clicked = app.list_state.offset() + (me.row - la.y) as usize;
                                if !app.recent_shown().is_empty() {
                                    app.run_recent(clicked);
                                } else if visible.is_empty() && app.wants_sign_in() {
                                    app.open_login_modal();
                                } else if clicked < visible.len() {
                                    if app.list_state.selected() == Some(clicked) {
                                        app.activate_selected();
                                    } else {
                                        app.list_state.select(Some(clicked));
                                    }
                                }
                            }
                        }
                        MouseEventKind::Down(MouseButton::Right) => {
                            let la = app.last_list_area;
                            if me.column >= la.x
                                && me.column < la.x + la.width
                                && me.row >= la.y
                                && me.row < la.y + la.height
                            {
                                let clicked = app.list_state.offset() + (me.row - la.y) as usize;
                                if clicked < visible.len() {
                                    app.list_state.select(Some(clicked));
                                    app.queue_selected(false);
                                }
                            }
                        }
                        _ => {}
                    }
                    },
                    _ => {}
                }
            }
            app.tick = app.tick.wrapping_add(1);
            // Re-blit once after startup in case Windows Terminal dropped the first Sixel frame during --focus chrome setup.
            if app.tick == 15 {
                app.last_sixel_key = None;
                app.last_mini_rows.clear();
            }
        }
        Ok(())
    })();

    app.audio.stop();
    drop(app.media);
    drop(app.bar);
    let _ = disable_raw_mode();
    let _ = terminal.backend_mut().write_all(b"\x1b[?1003l");
    let _ = terminal.backend_mut().flush();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen, DisableMouseCapture);
    let _ = terminal.show_cursor();
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> Track {
        Track {
            id: id.to_owned(),
            title: id.to_owned(),
            artist: String::new(),
            duration: String::new(),
            local_path: None,
            thumb_url: None,
        }
    }

    fn songs(ids: &[&str]) -> Vec<ListRow> {
        ids.iter().map(|id| ListRow::Track(song(id))).collect()
    }

    fn ids(rows: &[ListRow]) -> Vec<&str> {
        rows.iter().map(|r| r.title()).collect()
    }

    fn page(rows: &[&str], next: Option<&str>) -> Listed {
        Ok((songs(rows), next.map(str::to_owned)))
    }

    #[test]
    fn the_sleep_timer_steps_through_every_choice_and_off() {
        let (wall, mono) = (SystemTime::now(), Instant::now());
        let mut sleep = None;
        for mins in [15, 30, 45, 60] {
            sleep = next_sleep(sleep, wall, mono);
            let span = Duration::from_secs(mins * 60);
            assert_eq!(sleep, Some(Sleep::In(mins, wall + span, mono + span)));
        }
        sleep = next_sleep(sleep, wall, mono);
        assert_eq!(sleep, Some(Sleep::EndOfSong));
        assert_eq!(next_sleep(sleep, wall, mono), None);
    }

    #[test]
    fn minutes_left_round_up() {
        assert_eq!(minutes_left(Duration::from_secs(15 * 60)), 15);
        assert_eq!(minutes_left(Duration::from_secs(14 * 60 + 1)), 15);
        assert_eq!(minutes_left(Duration::from_millis(1)), 1);
        assert_eq!(minutes_left(Duration::ZERO), 0);
    }

    #[test]
    fn the_sleep_timer_is_due_when_either_clock_gets_there() {
        let (wall, mono) = (SystemTime::now(), Instant::now());
        let (min, hour) = (Duration::from_secs(60), Duration::from_secs(3600));
        let left = |w, m| sleep_left(wall + hour, mono + hour, wall + w, mono + m);
        assert_eq!(left(min, min), hour - min);
        assert!(left(hour, hour).is_zero());
        // Suspended: only the wall clock moved.
        assert!(left(hour * 2, min).is_zero());
        // Wall clock set back.
        assert!(sleep_left(wall + hour, mono + hour, wall - hour, mono + hour).is_zero());
    }

    #[test]
    fn a_further_page_reaches_only_the_list_that_asked_for_it() {
        let mut lists: [Rows; 8] = Default::default();
        let mut paging: [Paging; 8] = Default::default();
        let fav = Source::Fav.index();
        lists[fav] = songs(&["a", "b"]).into();
        paging[fav] = Paging { id: 1, next: Some("p2".into()), loading: true, collections: false };
        let mut sub = Some(SubView {
            title: "list".into(),
            rows: songs(&["x"]).into(),
            paging: Paging { id: 2, next: Some("q2".into()), loading: true, collections: false },
        });

        // Repeated rows are skipped, and only the asking list grows.
        let done = apply_more(&mut lists, &mut paging, &mut sub, 2, page(&["x", "y", "y"], Some("q3")));
        assert_eq!(done, Some(true));
        assert_eq!(ids(&sub.as_ref().unwrap().rows), ["x", "y"]);
        assert_eq!(sub.as_ref().unwrap().paging.next.as_deref(), Some("q3"));
        assert_eq!(ids(&lists[fav]), ["a", "b"]);

        // A failure keeps rows and token.
        let done = apply_more(&mut lists, &mut paging, &mut sub, 1, Err("offline".into()));
        assert_eq!(done, Some(false));
        assert_eq!(ids(&lists[fav]), ["a", "b"]);
        assert_eq!(paging[fav].next.as_deref(), Some("p2"));
        assert!(!paging[fav].loading);

        // A page with nothing new ends the list.
        apply_more(&mut lists, &mut paging, &mut sub, 1, page(&["b"], Some("p3")));
        assert_eq!(paging[fav].next, None);

        // After going back, the late page of the closed list is dropped.
        sub = None;
        let done = apply_more(&mut lists, &mut paging, &mut sub, 2, page(&["z"], None));
        assert_eq!(done, None);
        assert_eq!(ids(&lists[fav]), ["a", "b"]);
    }

    #[test]
    fn the_rest_of_a_list_is_bounded_and_survives_a_failure() {
        let mut n = 0;
        let tracks = rest_tracks("t".into(), "", |_| {
            n += 1;
            page(&[&format!("s{n}")], Some("t"))
        });
        assert_eq!((n, tracks.len()), (QUEUE_PAGES, QUEUE_PAGES));

        let tracks = rest_tracks("t1".into(), "a", |token| match token {
            "t1" => page(&["a1", "b1"], Some("t2")),
            _ => Err("offline".into()),
        });
        assert_eq!(tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["a1"]);
    }

    #[test]
    fn the_rest_of_a_list_keeps_the_unshuffled_order() {
        let order = |q: &[Track]| q.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        let mut queue = vec![song("a"), song("b")];
        extend_queue(&mut queue, &mut None, Some(0), vec![song("b"), song("c"), song("d")], 7);
        assert_eq!(order(&queue), ["a", "b", "c", "d"]);

        // Shuffled: played and current songs stay put.
        let mut queue = vec![song("b"), song("a"), song("c")];
        let mut orig = Some(vec![song("a"), song("b"), song("c")]);
        extend_queue(&mut queue, &mut orig, Some(1), vec![song("d"), song("e")], 7);
        assert_eq!(order(orig.as_ref().unwrap()), ["a", "b", "c", "d", "e"]);
        assert_eq!(order(&queue)[..2], ["b", "a"]);
        let mut all = order(&queue);
        all.sort();
        assert_eq!(all, ["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn a_whole_list_is_played_from_a_collection_fav_or_downloads_only() {
        for source in SOURCES {
            let own = matches!(source, Source::Fav | Source::Downloads);
            assert_eq!(plays_whole_list(source, false), own);
            assert_eq!(plays_whole_list(source, true), source != Source::Queue);
        }
    }

    #[test]
    fn recent_searches_show_in_an_empty_search_only() {
        assert!(shows_recent(Source::Search, false, "", true));
        assert!(shows_recent(Source::Search, false, "  ", true));
        assert!(!shows_recent(Source::Search, false, "a", true));
        assert!(!shows_recent(Source::Search, false, "", false));
        assert!(!shows_recent(Source::Search, true, "", true));
        assert!(!shows_recent(Source::Queue, false, "", true));
    }

    #[test]
    fn a_shuffled_start_can_be_any_song() {
        // Clock seeds are odd, and a coarse clock gives multiples of a hundred.
        let starts: HashSet<usize> = (0..200u64).map(|n| random_index(n * 100 | 1, 4)).collect();
        assert_eq!(starts.len(), 4);
        assert_eq!(random_index(7, 0), 0);
    }

    #[test]
    fn the_scroll_bar_reaches_both_ends() {
        assert_eq!(scroll_thumb(0, 10, 10), None);
        assert_eq!(scroll_thumb(0, 10, 20), Some((0, 5)));
        assert_eq!(scroll_thumb(10, 10, 20), Some((5, 5)));
        assert_eq!(scroll_thumb(1990, 10, 2000), Some((9, 1)));
        assert_eq!(scroll_thumb(5000, 10, 2000), Some((9, 1)));
    }

    #[test]
    fn the_first_row_matches_the_list_widget() {
        use ratatui::{buffer::Buffer, widgets::StatefulWidget};
        for len in [1usize, 5, 30] {
            for height in [1u16, 4, 10] {
                for offset in 0..len + 3 {
                    for selected in (0..len).map(Some).chain([None]) {
                        let area = Rect::new(0, 0, 8, height);
                        let mut state = ListState::default().with_offset(offset).with_selected(selected);
                        let items = (0..len).map(|i| ListItem::new(i.to_string()));
                        StatefulWidget::render(List::new(items), area, &mut Buffer::empty(area), &mut state);
                        let ours = first_row(offset, selected, height as usize, len);
                        assert_eq!(ours, state.offset(), "{len} {height} {offset} {selected:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_page_is_wanted_near_the_end_only() {
        assert!(!near_end(0, 0, 20, 100));
        assert!(near_end(84, 70, 15, 100));
        assert!(near_end(0, 65, 20, 100));
        assert!(near_end(0, 0, 20, 30));
    }

    #[test]
    fn layout_helpers_handle_wrapping_emoji_and_kinds() {
        assert_eq!(truncate_w("Gym Hardstyle 2026 💪 Top 100", 24).width() <= 24, true);
        let wrapped = wrap_w("Don't wanna see your face, you better disappear", 24);
        assert!(wrapped.len() >= 2);
        assert!(wrapped.iter().all(|l| l.width() <= 24));
        assert_eq!(wrap_w("   ", 24), vec![""]);
        let kind = |subtitle: &str, id: &str| {
            collection_kind(&Collection {
                browse_id: id.to_owned(),
                title: String::new(),
                subtitle: subtitle.to_owned(),
                thumb_url: None,
            })
        };
        assert_eq!(kind("Single • Onni", "MPREb_x"), "Single");
        assert_eq!(kind("EP • South Arcade", "MPREb_x"), "EP");
        assert_eq!(kind("Lucas • 22 tracks", "VLPLx"), "Playlist");
        assert_ne!(kind("2013", "MPREb_x"), "Playlist");
        assert_ne!(kind("72.1M monthly audience", "UCx"), "Playlist");
        for idx in 0..80 {
            let t = lyrics_target_secs(idx, 258, 80) as u64;
            assert_eq!(lyrics_est_line(t, 258, 80), Some(idx));
        }
        let synced = vec![
            (Some(10_000), "first".to_owned()),
            (Some(20_000), "second".to_owned()),
            (Some(25_000), "".to_owned()),
            (Some(30_000), "third".to_owned()),
        ];
        assert_eq!(lyrics_synced_line(&synced, 5_000), None);
        assert_eq!(lyrics_synced_line(&synced, 10_000), Some(0));
        assert_eq!(lyrics_synced_line(&synced, 19_800), Some(1));
        assert_eq!(lyrics_synced_line(&synced, 26_000), Some(1));
        assert_eq!(lyrics_synced_line(&synced, 35_000), Some(3));
    }

    #[test]
    fn merge_radio_tracks_dedups_and_keeps_seed_first() {
        let mk = |id: &str| Track {
            id: id.to_owned(),
            title: id.to_owned(),
            artist: "A".to_owned(),
            duration: "3:00".to_owned(),
            thumb_url: None,
            local_path: None,
        };
        let mut queue = vec![mk("seed")];
        let added = merge_radio_tracks(&mut queue, vec![mk("seed"), mk("next1"), mk("next1"), mk("next2")]);
        assert_eq!(added, 2);
        let ids: Vec<&str> = queue.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["seed", "next1", "next2"]);
    }

    #[test]
    fn shuffle_keeps_current_first_and_has_no_repeats() {
        let mk = |id: &str| Track {
            id: id.to_owned(),
            title: id.to_owned(),
            artist: "A".to_owned(),
            duration: "3:00".to_owned(),
            thumb_url: None,
            local_path: None,
        };
        let mut queue: Vec<Track> = (0..10).map(|i| mk(&format!("t{i}"))).collect();
        shuffle_queue_keeping_current_first(&mut queue, 4, 0xDEAD_BEEF_CAFE_BABEu64);
        assert_eq!(queue[0].id, "t4");
        let mut ids: Vec<&str> = queue.iter().map(|t| t.id.as_str()).collect();
        ids.sort_unstable();
        let mut expected: Vec<String> = (0..10).map(|i| format!("t{i}")).collect();
        expected.sort_unstable();
        let expected_ref: Vec<&str> = expected.iter().map(String::as_str).collect();
        assert_eq!(ids, expected_ref);
    }

    #[test]
    fn skip_after_failure_stops_at_three_and_respects_repeat_one() {
        assert_eq!(should_skip_after_failure(0, RepeatMode::Off, true), (1, true));
        assert_eq!(should_skip_after_failure(1, RepeatMode::Off, true), (2, true));
        assert_eq!(should_skip_after_failure(2, RepeatMode::Off, true), (3, false));
        assert_eq!(should_skip_after_failure(0, RepeatMode::One, true), (1, false));
        assert_eq!(should_skip_after_failure(0, RepeatMode::Off, false), (1, false));
    }

    #[test]
    fn remove_queue_track_updates_index_and_original_order() {
        let mk = |id: &str| Track {
            id: id.to_owned(),
            title: id.to_owned(),
            artist: "A".to_owned(),
            duration: "3:00".to_owned(),
            thumb_url: None,
            local_path: None,
        };
        let mut queue = vec![mk("a"), mk("b"), mk("c")];
        let mut orig = Some(vec![mk("c"), mk("b"), mk("a")]);
        let mut idx = Some(1);
        // Removing the currently playing track is a no-op.
        assert!(remove_queue_track(&mut queue, &mut orig, &mut idx, 1).is_none());
        // Removing a track before current shifts queue_idx down by 1.
        let gone = remove_queue_track(&mut queue, &mut orig, &mut idx, 0).expect("removed a");
        assert_eq!(gone.id, "a");
        assert_eq!(idx, Some(0));
        assert_eq!(queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["b", "c"]);
        assert_eq!(
            orig.as_ref().unwrap().iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["c", "b"]
        );
    }

    #[test]
    fn live_search_drops_stale_answers_and_appends_below_suggestions() {
        let mk_track = |id: &str| {
            ListRow::Track(Track {
                id: id.to_owned(),
                title: id.to_owned(),
                artist: "A".to_owned(),
                duration: "3:00".to_owned(),
                thumb_url: None,
                local_path: None,
            })
        };
        let mut rows = Vec::new();
        let mut suggested = 0;
        let mut complete = false;
        let mut reset_sel = false;
        let mut status = None;
        let mut clear_busy = false;

        // Suggestions for seq 2 arrive and populate rows.
        assert!(apply_search_found(
            &mut rows, 2, &mut suggested, &mut complete, false, false, 2, true,
            Ok(vec![mk_track("s1"), mk_track("s2")]), &mut reset_sel, &mut status, &mut clear_busy
        ));
        assert!(reset_sel);
        assert_eq!(suggested, 2);

        // Older suggestion seq 1 is ignored.
        assert!(!apply_search_found(
            &mut rows, 2, &mut suggested, &mut complete, false, false, 1, true,
            Ok(vec![mk_track("old")]), &mut reset_sel, &mut status, &mut clear_busy
        ));
        assert_eq!(rows.len(), 2);

        // Full search seq 2 appends new songs BELOW s1/s2 without moving existing rows.
        assert!(apply_search_found(
            &mut rows, 2, &mut suggested, &mut complete, false, false, 2, false,
            Ok(vec![mk_track("s2"), mk_track("f1")]), &mut reset_sel, &mut status, &mut clear_busy
        ));
        assert!(complete);
        assert!(!reset_sel);
        assert!(clear_busy);
        let ids: Vec<&str> = rows
            .iter()
            .filter_map(|r| match r {
                ListRow::Track(t) => Some(t.id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, vec!["s1", "s2", "f1"]);

        // Late suggestion arriving after complete results is ignored.
        assert!(!apply_search_found(
            &mut rows, 2, &mut suggested, &mut complete, false, false, 2, true,
            Ok(vec![mk_track("late")]), &mut reset_sel, &mut status, &mut clear_busy
        ));
        assert_eq!(rows.len(), 3);
    }
}

/// First row on screen: moves only as far as needed to show the selected one.
fn first_row(offset: usize, selected: Option<usize>, height: usize, len: usize) -> usize {
    let first = offset.min(len.saturating_sub(1));
    match selected.map(|s| s.min(len.saturating_sub(1))) {
        Some(s) if s < first => s,
        Some(s) if height > 0 && s >= first + height => s + 1 - height,
        _ => first,
    }
}

const PAGE_ROWS: usize = 1000;
/// How long a message replaces the count in the header.
const MESSAGE_TIME: Duration = Duration::from_secs(4);
const NEAR_END: usize = 15;
/// Pages queued when a song of a long list is played: about 2,000 songs.
const QUEUE_PAGES: usize = 20;

fn tracks_of(rows: &[ListRow]) -> Vec<Track> {
    rows.iter()
        .filter_map(|r| match r {
            ListRow::Track(t) => Some(t.clone()),
            ListRow::Collection(_) => None,
        })
        .collect()
}

/// Whether "Play all" and "Shuffle all" work here: an open collection, Fav or Downloads.
fn plays_whole_list(source: Source, in_sub_view: bool) -> bool {
    source != Source::Queue && (in_sub_view || matches!(source, Source::Fav | Source::Downloads))
}

fn random_index(seed: u64, len: usize) -> usize {
    // The low bits of a clock seed are not random enough, so take high ones of a product.
    (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize % len.max(1)
}

/// Recent searches take the place of the empty Search list while nothing is typed.
fn shows_recent(source: Source, in_sub_view: bool, query: &str, rows_empty: bool) -> bool {
    source == Source::Search && !in_sub_view && query.trim().is_empty() && rows_empty
}

fn matches_filter(row: &ListRow, filter: &str) -> bool {
    row.title().to_ascii_lowercase().contains(filter)
        || row.subtitle().to_ascii_lowercase().contains(filter)
}

fn near_end(selected: usize, offset: usize, height: usize, len: usize) -> bool {
    (selected + 1).max(offset + height) + NEAR_END >= len
}

fn next_page(
    agent: &crate::http::Client,
    token: &str,
    visitor_data: Option<&str>,
    cookie: Option<&str>,
    collections: bool,
) -> Listed {
    fetch_browse_page(agent, BrowsePage::Next(token), visitor_data, cookie, collections, PAGE_ROWS)
}

/// Adds a further page to the list that asked for it. `None` if that list is gone, `false` if
/// the page failed.
fn apply_more(
    lists: &mut [Rows; 8],
    paging: &mut [Paging; 8],
    sub_view: &mut Option<SubView>,
    id: u64,
    result: Listed,
) -> Option<bool> {
    let (rows, paging) = match sub_view {
        Some(sv) if sv.paging.id == id => (&mut sv.rows, &mut sv.paging),
        _ => lists.iter_mut().zip(paging).find(|(_, p)| p.id == id)?,
    };
    paging.loading = false;
    let Ok((page, next)) = result else {
        return Some(false);
    };
    let key = |r: &ListRow| match r {
        ListRow::Track(t) => t.id.clone(),
        ListRow::Collection(c) => c.browse_id.clone(),
    };
    let mut known: HashSet<String> = rows.iter().map(key).collect();
    let before = rows.len();
    Arc::make_mut(rows).extend(page.into_iter().filter(|r| known.insert(key(r))));
    // A page without anything new would otherwise be asked for again and again.
    paging.next = next.filter(|_| rows.len() > before);
    Some(true)
}

/// Songs on the pages from `token` on, or as many as could be loaded.
fn rest_tracks(token: String, filter: &str, mut fetch: impl FnMut(&str) -> Listed) -> Vec<Track> {
    let (mut tracks, mut next) = (Vec::new(), Some(token));
    for _ in 0..QUEUE_PAGES {
        let Some(token) = next.take() else { break };
        let Ok((rows, following)) = fetch(&token) else { break };
        if rows.is_empty() {
            break;
        }
        next = following;
        tracks.extend(rows.into_iter().filter(|r| matches_filter(r, filter)).filter_map(|r| {
            match r {
                ListRow::Track(t) => Some(t),
                ListRow::Collection(_) => None,
            }
        }));
    }
    tracks
}

/// Appends the rest of the playing list. With shuffle on, the new songs are mixed with the
/// ones still to come, and the unshuffled order gets them at its end.
fn extend_queue(
    queue: &mut Vec<Track>,
    queue_original: &mut Option<Vec<Track>>,
    queue_idx: Option<usize>,
    tracks: Vec<Track>,
    seed: u64,
) {
    if let Some(orig) = queue_original.as_mut() {
        merge_radio_tracks(orig, tracks.clone());
    }
    if merge_radio_tracks(queue, tracks) == 0 || queue_original.is_none() {
        return;
    }
    let mut ahead = queue.split_off(queue_idx.unwrap_or(0).min(queue.len()));
    shuffle_queue_keeping_current_first(&mut ahead, 0, seed);
    queue.append(&mut ahead);
}

/// Off, 15, 30, 45 and 60 minutes, end of the song, and off again.
fn next_sleep(current: Option<Sleep>, wall: SystemTime, mono: Instant) -> Option<Sleep> {
    let mins = match current {
        None => 15,
        Some(Sleep::In(mins, ..)) if mins < 60 => mins + 15,
        Some(Sleep::In(..)) => return Some(Sleep::EndOfSong),
        Some(Sleep::EndOfSong) => return None,
    };
    let span = Duration::from_secs(mins * 60);
    Some(Sleep::In(mins, wall + span, mono + span))
}

/// Time to the deadline; zero, which means due, as soon as either clock has reached it.
fn sleep_left(wall: SystemTime, mono: Instant, now_wall: SystemTime, now_mono: Instant) -> Duration {
    let by_wall = wall.duration_since(now_wall).unwrap_or_default();
    by_wall.min(mono.saturating_duration_since(now_mono))
}

fn minutes_left(left: Duration) -> u64 {
    left.as_millis().div_ceil(60_000) as u64
}

fn shuffle_seed() -> u64 {
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1)
        ^ CALLS.fetch_add(0x9E37_79B9_7F4A_7C15, std::sync::atomic::Ordering::Relaxed)
        | 1
}

const SUGGEST_DELAY: Duration = Duration::from_millis(120);
const SETTLE_DELAY: Duration = Duration::from_millis(700);

#[allow(clippy::too_many_arguments)]
fn apply_search_found(
    rows: &mut Vec<ListRow>,
    cur_seq: u64,
    suggested: &mut u64,
    complete: &mut bool,
    query_empty: bool,
    in_sub_view: bool,
    seq: u64,
    quick: bool,
    result: Result<Vec<ListRow>, String>,
    reset_sel: &mut bool,
    new_status: &mut Option<(String, bool)>,
    clear_busy: &mut bool,
) -> bool {
    *reset_sel = false;
    *new_status = None;
    *clear_busy = false;
    match result {
        // Suggestions for a slightly older query still beat an outdated list, but never go
        // backwards and never disturb complete results.
        Ok(next_rows) if quick => {
            if *complete || seq <= *suggested || next_rows.is_empty() || query_empty || in_sub_view {
                return false;
            }
            *suggested = seq;
            *rows = next_rows;
            *reset_sel = true;
            *clear_busy = true;
            *new_status = Some((String::new(), false));
            true
        }
        Ok(songs) if seq == cur_seq && !in_sub_view => {
            *complete = true;
            *clear_busy = true;
            // Add below the suggestions already shown, so nothing moves under the cursor.
            let keep = *suggested == seq;
            if !keep {
                rows.clear();
                *reset_sel = true;
            }
            for s in songs {
                let ListRow::Track(t) = &s else {
                    continue;
                };
                if !rows
                    .iter()
                    .any(|r| matches!(r, ListRow::Track(x) if x.id == t.id))
                {
                    rows.push(s);
                }
            }
            *new_status = Some((String::new(), false));
            true
        }
        Err(e) if seq == cur_seq && !quick && !in_sub_view && *suggested != seq => {
            rows.clear();
            *reset_sel = true;
            *clear_busy = true;
            *new_status = Some((truncate_w(&e, 40), true));
            true
        }
        _ => false,
    }
}

fn remove_queue_track(
    queue: &mut Vec<Track>,
    queue_original: &mut Option<Vec<Track>>,
    queue_idx: &mut Option<usize>,
    at: usize,
) -> Option<Track> {
    if at >= queue.len() || Some(at) == *queue_idx {
        return None;
    }
    let gone = queue.remove(at);
    if let Some(orig) = queue_original.as_mut() {
        if let Some(i) = orig.iter().position(|t| t.id == gone.id) {
            orig.remove(i);
        }
    }
    if let Some(idx) = queue_idx.as_mut() {
        if at < *idx {
            *idx -= 1;
        }
    }
    Some(gone)
}

const MAX_CONSECUTIVE_FAILURES: u32 = 3;

fn should_skip_after_failure(failures_so_far: u32, repeat: RepeatMode, has_next: bool) -> (u32, bool) {
    let next_count = failures_so_far.saturating_add(1);
    let do_skip = next_count < MAX_CONSECUTIVE_FAILURES && repeat != RepeatMode::One && has_next;
    (next_count, do_skip)
}

fn shuffle_queue_keeping_current_first(queue: &mut Vec<Track>, cur_idx: usize, mut seed: u64) {
    if queue.len() <= 1 || cur_idx >= queue.len() {
        return;
    }
    let current = queue.remove(cur_idx);
    if seed == 0 {
        seed = 1;
    }
    for i in (1..queue.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let j = (seed % (i as u64 + 1)) as usize;
        queue.swap(i, j);
    }
    queue.insert(0, current);
}

fn merge_radio_tracks(queue: &mut Vec<Track>, radio: Vec<Track>) -> usize {
    let mut added = 0;
    for t in radio {
        if !queue.iter().any(|existing| existing.id == t.id) {
            queue.push(t);
            added += 1;
        }
    }
    added
}
