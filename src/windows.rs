use std::collections::HashSet;
use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    COLORREF, CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM,
    LRESULT, POINT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_EXTENDED_FRAME_BOUNDS,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DwmGetWindowAttribute,
    DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreatePen, CreateSolidBrush, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject,
    DrawTextW, Ellipse, EndPaint, FillRect, GetMonitorInfoW, GetStockObject, HBRUSH,
    InvalidateRect, LineTo, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, MoveToEx,
    PAINTSTRUCT, PS_SOLID, Rectangle, RoundRect, SelectObject, SetBkColor, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, DrawIconEx,
    EnumWindows, GW_HWNDPREV, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetCursorPos, GetMessageW,
    GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, HICON, IMAGE_ICON, IsDialogMessageW, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, KillTimer, LR_LOADFROMFILE, LoadCursorW, LoadImageW, MB_ICONERROR,
    MB_ICONINFORMATION, MB_OK, MSG, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SMTO_ABORTIFHUNG, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_SETFONT, WM_SETICON, WM_TIMER, WNDCLASSEXW,
    WS_BORDER, WS_CAPTION, WS_CHILD, WS_DLGFRAME, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_TABSTOP,
    WS_THICKFRAME, WS_VISIBLE,
};

#[repr(C)]
struct Margins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmExtendFrameIntoClientArea(hwnd: HWND, pmarinset: *const Margins) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(
        lpmutexattributes: *const c_void,
        binitialowner: i32,
        lpname: *const u16,
    ) -> HANDLE;
    fn SetDefaultDllDirectories(directoryflags: u32) -> i32;
    fn SetDllDirectoryW(lppathname: *const u16) -> i32;
    fn GlobalLock(hmem: HANDLE) -> *mut c_void;
    fn GlobalUnlock(hmem: HANDLE) -> i32;
    fn GlobalSize(hmem: HANDLE) -> usize;
}

#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(hwndnewowner: HWND) -> i32;
    fn CloseClipboard() -> i32;
    fn GetClipboardData(uformat: u32) -> HANDLE;
    fn EmptyClipboard() -> i32;
    fn GetClipboardSequenceNumber() -> u32;
}

const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
const MAX_WINDOW_TITLE_LEN: usize = 1024;
const MAX_DISPLAY_TITLE_CHARS: usize = 200;
const MAX_ICON_FILE_BYTES: u64 = 2 * 1024 * 1024;
const SEND_MSG_TIMEOUT_MS: u32 = 500;

const PROFILE_NAME: &str = "MinTube Music";
const LEGACY_PROFILE_NAME: &str = "YouTube Music";
const WT_WINDOW_NAME: &str = "mintube-music";
const WT_CLASS_NAME: &str = "CASCADIA_HOSTING_WINDOW_CLASS";
const BAR_CLASS_NAME: &str = "MinTubeMusicGrabberBar";
const AUTH_DLG_CLASS_NAME: &str = "MinTubeMusicAuthDialog";
const MUTEX_NAME: &str = "Local\\MinTubeMusicRunner";
const TIMER_SYNC_ID: usize = 1;
const TIMER_CLIP_ID: usize = 2;
const CF_UNICODETEXT: u32 = 13;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_CTLCOLOREDIT: u32 = 0x0133;
const WM_CTLCOLORSTATIC: u32 = 0x0138;
const WM_DRAWITEM: u32 = 0x002B;
const WM_NCLBUTTONDOWN: u32 = 0x00A1;
const HTCAPTION: usize = 2;
const EM_LIMITTEXT: u32 = 0x00C5;
const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_PASSWORD: u32 = 0x0020;
const BS_OWNERDRAW: u32 = 0x000B;
const EN_SETFOCUS: usize = 0x0100;
const EN_KILLFOCUS: usize = 0x0200;
const ODS_SELECTED: u32 = 0x0001;
const ODS_DISABLED: u32 = 0x0004;
const ODS_FOCUS: u32 = 0x0010;
const DWMWCP_ROUND: i32 = 2;
const ID_AUTH_SAVE: usize = 1; // IDOK (Enter)
const ID_AUTH_CANCEL: usize = 2; // IDCANCEL (Esc)
const ID_AUTH_EDIT: usize = 101;
const ID_AUTH_SIGNOUT: usize = 103;
const ID_AUTH_BROWSER: usize = 104;
const IDC_ARROW_ID: usize = 32512;
const DWMWCP_DONOTROUND: i32 = 1;
const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
const DWMWA_VISIBLE_FRAME_BORDER_THICKNESS: u32 = 37;
const ICON_SMALL: usize = 0;
const ICON_BIG: usize = 1;
const DI_NORMAL: u32 = 0x0003;
const HOLLOW_BRUSH: i32 = 5;
const SW_HIDE: i32 = 0;

// Colors in Win32 COLORREF (0x00BBGGRR)
const COL_BAR_BG: COLORREF = 0x0015_1214; // #141215
const COL_INPUT_BG: COLORREF = 0x0012_1011; // #111012
const COL_TERM_BG: COLORREF = 0x001B_181A; // #1A181B
const COL_BTN_BG: COLORREF = 0x0026_2124; // #242126
const COL_BTN_BORDER: COLORREF = 0x0038_3135; // #353138
const COL_HOVER_BG: COLORREF = 0x002D_262A; // #2A262D
const COL_CLOSE_HOVER: COLORREF = 0x0026_26DC; // #DC2626
const COL_HAIRLINE: COLORREF = 0x0028_2326; // #262328
const COL_FG: COLORREF = 0x00B0_A6AC; // #ACA6B0
const COL_FG_DIM: COLORREF = 0x006E_666B; // #6B666E
const COL_FG_BRIGHT: COLORREF = 0x00F7_F3F5; // #F5F3F7
const COL_ACCENT: COLORREF = 0x00BF_D42D; // #2DD4BF
const COL_ACCENT_DARK: COLORREF = 0x00A6_BA22; // #22BAA6
const COL_ACCENT_TEXT: COLORREF = 0x0012_1011; // #111012
const COL_ERROR: COLORREF = 0x006E_6EFF; // #FF6E6E

#[repr(C)]
struct DrawItemStruct {
    ctl_type: u32,
    ctl_id: u32,
    item_id: u32,
    item_action: u32,
    item_state: u32,
    hwnd_item: HWND,
    hdc: *mut c_void,
    rc_item: RECT,
    item_data: usize,
}

static WT_HWND: AtomicIsize = AtomicIsize::new(0);
static BAR_HWND: AtomicIsize = AtomicIsize::new(0);
static WT_PID: AtomicU32 = AtomicU32::new(0);
static BAR_ICON: AtomicIsize = AtomicIsize::new(0);
static WT_BIG_ICON: AtomicIsize = AtomicIsize::new(0);
static WT_SMALL_ICON: AtomicIsize = AtomicIsize::new(0);
static SIGNED_IN: AtomicBool = AtomicBool::new(false);
static AUTH_DLG_HWND: AtomicIsize = AtomicIsize::new(0);
static AUTH_EDIT_HWND: AtomicIsize = AtomicIsize::new(0);
static AUTH_SAVE_HWND: AtomicIsize = AtomicIsize::new(0);
static AUTH_BROWSER_HWND: AtomicIsize = AtomicIsize::new(0);
static AUTH_SIGNOUT_HWND: AtomicIsize = AtomicIsize::new(0);
static AUTH_CANCEL_HWND: AtomicIsize = AtomicIsize::new(0);
static AUTH_FONT: AtomicIsize = AtomicIsize::new(0);
static AUTH_FONT_BOLD: AtomicIsize = AtomicIsize::new(0);
static AUTH_FONT_SMALL: AtomicIsize = AtomicIsize::new(0);
static AUTH_EDIT_BRUSH: AtomicIsize = AtomicIsize::new(0);
static AUTH_EDIT_FOCUSED: AtomicBool = AtomicBool::new(false);
static AUTH_CLOSE_HOVER: AtomicBool = AtomicBool::new(false);
static AUTH_TRACKING_MOUSE: AtomicBool = AtomicBool::new(false);
static AUTH_MANUAL_OPEN: AtomicBool = AtomicBool::new(false);
static AUTH_WATCHING_CLIP: AtomicBool = AtomicBool::new(false);
static AUTH_LAST_CLIP_SEQ: AtomicU32 = AtomicU32::new(0);
static AUTH_NEEDS_RESTART: AtomicBool = AtomicBool::new(false);
static PENDING_RELAUNCH: AtomicBool = AtomicBool::new(false);
static AUTH_DPI: AtomicU32 = AtomicU32::new(96);
static AUTH_STATUS_STATE: AtomicI32 = AtomicI32::new(0); // 0 muted, 1 ok, 2 error
static AUTH_STATUS_TEXT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static AUTH_STANDALONE: AtomicBool = AtomicBool::new(false);
static AUTH_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
static LAST_MINIMIZED: AtomicBool = AtomicBool::new(false);
static LAST_MAXIMIZED: AtomicBool = AtomicBool::new(false);
static CHROME_REAPPLIED: AtomicBool = AtomicBool::new(false);
static DRAGGING: AtomicBool = AtomicBool::new(false);
static TRACKING_MOUSE: AtomicBool = AtomicBool::new(false);
static HOVER_BTN: AtomicI32 = AtomicI32::new(-1); // -1 none, 0 auth, 1 min, 2 max, 3 close
static DRAG_START_X: AtomicI32 = AtomicI32::new(0);
static DRAG_START_Y: AtomicI32 = AtomicI32::new(0);
static DRAG_WT_LEFT: AtomicI32 = AtomicI32::new(0);
static DRAG_WT_TOP: AtomicI32 = AtomicI32::new(0);
static LAST_TITLE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static LAST_WT_RECT: std::sync::Mutex<[i32; 4]> = std::sync::Mutex::new([0; 4]);

#[inline]
fn to_hwnd(v: isize) -> HWND {
    v as *mut c_void
}

#[inline]
fn to_hicon(v: isize) -> HICON {
    v as *mut c_void
}

fn to_wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Requires a local drive-letter path (e.g. `C:\...`), rejecting UNC/SMB shares
/// (`\\server\share\...`), device paths (`\\.\...`), relative paths, and verbatim UNC paths
/// to prevent NTLMv2 credential leaks and remote binary execution.
fn is_local_drive_path(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    matches!(
        path.components().next(),
        Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    )
}

fn strip_verbatim_disk_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let rest_path = Path::new(rest);
        if is_local_drive_path(rest_path) {
            return rest_path.to_path_buf();
        }
    }
    path.to_path_buf()
}

fn is_safe_exe_path_str(path: &str) -> bool {
    if path.is_empty() || path.starts_with('-') || path.starts_with(r"\\") {
        return false;
    }
    // Reject control characters, quotes, and Windows Terminal's `;` subcommand delimiter.
    if path
        .chars()
        .any(|c| c == '\0' || c == '\r' || c == '\n' || c == '"' || c == ';' || c.is_control())
    {
        return false;
    }
    is_local_drive_path(Path::new(path))
}

fn is_regular_non_symlink_file(path: &Path) -> bool {
    if !is_local_drive_path(path) {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    !meta.file_type().is_symlink() && meta.is_file()
}

fn is_valid_pe_file(path: &Path) -> bool {
    if !is_regular_non_symlink_file(path) {
        return false;
    }
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic).is_ok() && magic == *b"MZ"
}

fn is_valid_ico_file(path: &Path) -> bool {
    if !is_regular_non_symlink_file(path) {
        return false;
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.len() < 6 || meta.len() > MAX_ICON_FILE_BYTES {
        return false;
    }
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; 4];
    // Standard ICO header: reserved=0x0000, type=0x0001 (little-endian).
    f.read_exact(&mut header).is_ok() && header == [0x00, 0x00, 0x01, 0x00]
}

fn find_in_absolute_path(filename: &str, allow_reparse_alias: bool) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let dir = strip_verbatim_disk_prefix(&dir);
        if !is_local_drive_path(&dir) {
            continue;
        }
        let candidate = dir.join(filename);
        let ok = if allow_reparse_alias {
            std::fs::symlink_metadata(&candidate)
                .map(|m| !m.is_dir())
                .unwrap_or(false)
        } else {
            is_valid_pe_file(&candidate)
        };
        if ok {
            return Some(candidate);
        }
    }
    None
}

fn find_wt_exe() -> Option<PathBuf> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local_path = strip_verbatim_disk_prefix(&PathBuf::from(local));
        if is_local_drive_path(&local_path) {
            let alias = local_path
                .join("Microsoft")
                .join("WindowsApps")
                .join("wt.exe");
            // App Execution Aliases are reparse points where symlink_metadata succeeds.
            if std::fs::symlink_metadata(&alias)
                .map(|m| !m.is_dir())
                .unwrap_or(false)
                && is_safe_exe_path_str(&alias.to_string_lossy())
            {
                return Some(alias);
            }
        }
    }
    find_in_absolute_path("wt.exe", true)
        .filter(|p| is_safe_exe_path_str(&p.to_string_lossy()))
}

fn find_asset(filename: &str) -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        let exe = strip_verbatim_disk_prefix(&exe);
        if let Some(dir) = exe.parent() {
            if is_local_drive_path(dir) {
                let candidate = dir.join(filename);
                if is_regular_non_symlink_file(&candidate) {
                    return Some(candidate);
                }
                let asset_candidate = dir.join("assets").join(filename);
                if is_regular_non_symlink_file(&asset_candidate) {
                    return Some(asset_candidate);
                }
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local_path = strip_verbatim_disk_prefix(&PathBuf::from(local));
        if is_local_drive_path(&local_path) {
            let candidate = local_path.join("mintube-music").join(filename);
            if is_regular_non_symlink_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn find_ytm_tui() -> (Option<PathBuf>, bool) {
    if let Some(p) = find_asset("mintube-core.exe") {
        if is_safe_exe_path_str(&p.to_string_lossy()) && is_valid_pe_file(&p) {
            return (Some(p), true);
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let profile_path = strip_verbatim_disk_prefix(&PathBuf::from(profile));
        if is_local_drive_path(&profile_path) {
            let candidate = profile_path
                .join(".local")
                .join("bin")
                .join("mintube-core.exe");
            if is_safe_exe_path_str(&candidate.to_string_lossy()) && is_valid_pe_file(&candidate) {
                return (Some(candidate), true);
            }
        }
    }
    (
        find_in_absolute_path("mintube-core.exe", false)
            .filter(|p| is_safe_exe_path_str(&p.to_string_lossy())),
        true,
    )
}

fn load_icon_at(path: &Path, size: i32) -> HICON {
    if !is_valid_ico_file(path) {
        return null_mut();
    }
    let w = to_wide(&path.to_string_lossy());
    unsafe { LoadImageW(null_mut(), w.as_ptr(), IMAGE_ICON, size, size, LR_LOADFROMFILE) }
}

fn bar_height_for(hwnd: HWND) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let dpi = if dpi == 0 { 96 } else { dpi };
    ((20.0 * dpi as f64 / 96.0).round() as i32).max(18)
}

fn button_width_for(bar_h: i32) -> i32 {
    ((bar_h as f64 * 1.35).round() as i32).max(26)
}

fn hit_button(bar_w: i32, bar_h: i32, x: i32) -> i32 {
    let bw = button_width_for(bar_h);
    if x >= bar_w - bw {
        3 // close
    } else if x >= bar_w - bw * 2 {
        2 // max/restore
    } else if x >= bar_w - bw * 3 {
        1 // minimize
    } else if x >= bar_w - bw * 4 {
        0 // sign in / account
    } else {
        -1
    }
}

fn get_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn get_window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let cap = (len as usize).min(MAX_WINDOW_TITLE_LEN);
    let mut buf = vec![0u16; cap + 1];
    let read = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if read <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..(read as usize).min(cap)])
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid
}

fn is_windows_terminal_image_path(image_path: &str) -> bool {
    let p = strip_verbatim_disk_prefix(Path::new(image_path));
    if !is_local_drive_path(&p) {
        return false;
    }
    p.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case("WindowsTerminal.exe"))
        .unwrap_or(false)
}

/// Verifies the owning process is genuinely `WindowsTerminal.exe` on a local drive
/// (at accessible integrity level), preventing fake `CASCADIA_HOSTING_WINDOW_CLASS` spoofing.
fn is_real_windows_terminal_pid(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 || len == 0 {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        is_windows_terminal_image_path(&path)
    }
}

fn is_wt_window(hwnd: HWND) -> bool {
    get_class_name(hwnd) == WT_CLASS_NAME && is_real_windows_terminal_pid(window_pid(hwnd))
}

fn is_verified_wt_window(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    let expected_pid = WT_PID.load(Ordering::Relaxed);
    if expected_pid == 0 {
        return false;
    }
    unsafe {
        IsWindow(hwnd) != 0
            && window_pid(hwnd) == expected_pid
            && get_class_name(hwnd) == WT_CLASS_NAME
    }
}

fn is_mintube_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower.contains("mintube music")
        || lower.contains("youtube music")
        || lower.contains("ytm-tui")
}

struct EnumState {
    set: HashSet<isize>,
    found: HWND,
    mode_snapshot: bool,
    before: Option<HashSet<isize>>,
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
    if lparam == 0 {
        return 0;
    }
    let state = &mut *(lparam as *mut EnumState);
    if !is_wt_window(hwnd) {
        return 1;
    }
    if state.mode_snapshot {
        state.set.insert(hwnd as isize);
        return 1;
    }
    if let Some(ref before) = state.before {
        if !before.contains(&(hwnd as isize)) && IsWindowVisible(hwnd) != 0 {
            let title = get_window_title(hwnd);
            if is_mintube_title(&title) {
                state.found = hwnd;
                return 0;
            }
        }
        return 1;
    }
    let title = get_window_title(hwnd);
    if is_mintube_title(&title) {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        if (style & WS_CAPTION as isize) == 0 {
            state.found = hwnd;
            return 0;
        }
    }
    1
}

fn snapshot_wt_windows() -> HashSet<isize> {
    let mut state = EnumState {
        set: HashSet::new(),
        found: null_mut(),
        mode_snapshot: true,
        before: None,
    };
    unsafe { EnumWindows(Some(enum_windows_proc), &mut state as *mut _ as LPARAM) };
    state.set
}

fn find_existing_ytm_window() -> HWND {
    let mut state = EnumState {
        set: HashSet::new(),
        found: null_mut(),
        mode_snapshot: false,
        before: None,
    };
    unsafe { EnumWindows(Some(enum_windows_proc), &mut state as *mut _ as LPARAM) };
    state.found
}

fn wait_for_new_wt_window(before: HashSet<isize>, timeout: Duration) -> HWND {
    let start = Instant::now();
    let mut state = EnumState {
        set: HashSet::new(),
        found: null_mut(),
        mode_snapshot: false,
        before: Some(before),
    };
    while start.elapsed() < timeout {
        state.found = null_mut();
        unsafe { EnumWindows(Some(enum_windows_proc), &mut state as *mut _ as LPARAM) };
        if !state.found.is_null() {
            thread::sleep(Duration::from_millis(180));
            return state.found;
        }
        thread::sleep(Duration::from_millis(40));
    }
    null_mut()
}

fn launch_wt() -> bool {
    let Some(wt_path) = find_wt_exe() else {
        return false;
    };
    let (Some(ytm_path), is_core) = find_ytm_tui() else {
        return false;
    };
    let ytm_str = ytm_path.to_string_lossy();
    if !is_safe_exe_path_str(&ytm_str) {
        return false;
    }
    let mut cmd = Command::new(&wt_path);
    cmd.args([
        "-w",
        WT_WINDOW_NAME,
        "--focus",
        "new-tab",
        "-p",
        PROFILE_NAME,
        "--title",
        PROFILE_NAME,
        "--suppressApplicationTitle",
        ytm_str.as_ref(),
    ]);
    if is_core {
        cmd.arg("--no-bar");
    }
    cmd.spawn().is_ok()
}

fn apply_borderless_dark_chrome(hwnd: HWND, icon_path: Option<&Path>) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let already_borderless = (style & WS_CAPTION as isize) == 0;
        let wt_title = to_wide(PROFILE_NAME);
        SetWindowTextW(hwnd, wt_title.as_ptr());
        let strip = (WS_CAPTION | WS_BORDER | WS_DLGFRAME) as isize;
        let keep = (WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU) as isize;
        SetWindowLongPtrW(hwnd, GWL_STYLE, (style & !strip) | keep);

        let dark: i32 = 1;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const _ as *const c_void,
            size_of::<i32>() as u32,
        );
        let corners: i32 = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corners as *const _ as *const c_void,
            size_of::<i32>() as u32,
        );
        let border_none: u32 = DWMWA_COLOR_NONE;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border_none as *const _ as *const c_void,
            size_of::<u32>() as u32,
        );
        let bg_ref: COLORREF = COL_TERM_BG;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR as u32,
            &bg_ref as *const _ as *const c_void,
            size_of::<COLORREF>() as u32,
        );

        let margins = Margins {
            left: 0,
            right: 0,
            top: 0,
            bottom: 0,
        };
        DwmExtendFrameIntoClientArea(hwnd, &margins);

        if let Some(p) = icon_path {
            let big = load_icon_at(p, 32);
            let small = load_icon_at(p, 16);
            if !big.is_null() {
                let mut res: usize = 0;
                let sent = SendMessageTimeoutW(
                    hwnd,
                    WM_SETICON,
                    ICON_BIG,
                    big as isize,
                    SMTO_ABORTIFHUNG,
                    SEND_MSG_TIMEOUT_MS,
                    &mut res,
                );
                if sent != 0 {
                    let prev = WT_BIG_ICON.swap(big as isize, Ordering::Relaxed);
                    if prev != 0 {
                        DestroyIcon(to_hicon(prev));
                    }
                } else {
                    DestroyIcon(big);
                }
            }
            if !small.is_null() {
                let mut res: usize = 0;
                let sent = SendMessageTimeoutW(
                    hwnd,
                    WM_SETICON,
                    ICON_SMALL,
                    small as isize,
                    SMTO_ABORTIFHUNG,
                    SEND_MSG_TIMEOUT_MS,
                    &mut res,
                );
                if sent != 0 {
                    let prev = WT_SMALL_ICON.swap(small as isize, Ordering::Relaxed);
                    if prev != 0 {
                        DestroyIcon(to_hicon(prev));
                    }
                } else {
                    DestroyIcon(small);
                }
            }
        }

        if !already_borderless {
            let dpi = GetDpiForWindow(hwnd);
            let dpi = if dpi == 0 { 96 } else { dpi };
            let target_w = (960.0 * dpi as f64 / 96.0).round() as i32;
            let target_h = (560.0 * dpi as f64 / 96.0).round() as i32;
            let bar_h = bar_height_for(hwnd);

            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(mon, &mut mi) != 0 {
                let wa = mi.rcWork;
                let x = wa.left + ((wa.right - wa.left - target_w).max(0) / 2);
                let y = wa.top + ((wa.bottom - wa.top - target_h).max(bar_h * 2) / 2);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    x,
                    y,
                    target_w,
                    target_h,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                return;
            }
        }

        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

fn frame_offsets(hwnd: HWND) -> (RECT, i32, i32, i32) {
    unsafe {
        let mut r: RECT = zeroed();
        GetWindowRect(hwnd, &mut r);
        let mut ext: RECT = zeroed();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut ext as *mut _ as *mut c_void,
            size_of::<RECT>() as u32,
        ) == 0
        {
            let pad_l = (ext.left - r.left).max(0);
            let pad_r = (r.right - ext.right).max(0);
            let pad_t = (ext.top - r.top).max(0);
            (r, pad_l, pad_r, pad_t)
        } else {
            (r, 0, 0, 0)
        }
    }
}

fn keep_above_target(bar_hwnd: HWND, wt_hwnd: HWND) {
    unsafe {
        if !is_verified_wt_window(wt_hwnd)
            || IsWindowVisible(bar_hwnd) == 0
            || IsIconic(wt_hwnd) != 0
        {
            return;
        }
        let above_wt = GetWindow(wt_hwnd, GW_HWNDPREV);
        if above_wt == bar_hwnd {
            return;
        }
        let insert_after: HWND = if above_wt.is_null() {
            null_mut() // HWND_TOP
        } else if (GetWindowLongPtrW(above_wt, GWL_EXSTYLE) & WS_EX_TOPMOST as isize) != 0 {
            (-2isize) as HWND // HWND_NOTOPMOST
        } else {
            above_wt
        };
        SetWindowPos(
            bar_hwnd,
            insert_after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        if GetWindow(wt_hwnd, GW_HWNDPREV) != bar_hwnd {
            SetWindowPos(
                wt_hwnd,
                bar_hwnd,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

fn visible_top_border(hwnd: HWND) -> i32 {
    unsafe {
        let mut thickness: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_VISIBLE_FRAME_BORDER_THICKNESS,
            &mut thickness as *mut _ as *mut c_void,
            size_of::<u32>() as u32,
        ) == 0
        {
            i32::try_from(thickness).unwrap_or(0).max(0)
        } else {
            0
        }
    }
}

fn position_from_target(bar_hwnd: HWND, wt_hwnd: HWND, force: bool) {
    unsafe {
        if !is_verified_wt_window(wt_hwnd) {
            return;
        }
        let max = IsZoomed(wt_hwnd) != 0;
        let (r, pad_l, pad_r, pad_t) = frame_offsets(wt_hwnd);
        let top_border = visible_top_border(wt_hwnd);
        let bar_h = bar_height_for(wt_hwnd);
        let target_x = r.left + pad_l;
        let target_w = (r.right - r.left - pad_l - pad_r).max(100);
        // DWMWA_COLOR_NONE hides drawing of the 1px DWM frame border without removing it,
        // so shift the non-maximized bar down to cover that transparent row flush to the TUI.
        let target_y = if max {
            r.top + pad_t
        } else {
            r.top + pad_t + top_border - bar_h
        };

        let cur = [r.left, r.top, r.right, r.bottom];
        let mut last = LAST_WT_RECT.lock().unwrap_or_else(|e| e.into_inner());
        let last_max = LAST_MAXIMIZED.load(Ordering::Relaxed);
        if force || cur != *last || max != last_max {
            *last = cur;
            LAST_MAXIMIZED.store(max, Ordering::Relaxed);
            SetWindowPos(
                bar_hwnd,
                null_mut(),
                target_x,
                target_y,
                target_w,
                bar_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            InvalidateRect(bar_hwnd, null(), 0);
        }
    }
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn clean_title(raw: &str) -> String {
    let sanitized: String = raw
        .chars()
        .filter(|&c| !c.is_control() && !is_bidi_control(c))
        .take(MAX_DISPLAY_TITLE_CHARS)
        .collect();
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        return PROFILE_NAME.to_owned();
    }
    if let Some(prefix) = trimmed.strip_suffix("· ytm-tui") {
        let prefix = prefix.trim();
        return if prefix.is_empty() {
            PROFILE_NAME.to_owned()
        } else {
            prefix.to_owned()
        };
    }
    if trimmed.eq_ignore_ascii_case(LEGACY_PROFILE_NAME)
        || trimmed.eq_ignore_ascii_case("ytm-tui")
    {
        return PROFILE_NAME.to_owned();
    }
    trimmed.to_owned()
}

fn paint_bar(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }
        let mut rc: RECT = zeroed();
        GetWindowRect(hwnd, &mut rc);
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        if w <= 0 || h <= 0 {
            EndPaint(hwnd, &ps);
            return;
        }
        let bw = button_width_for(h);

        let full = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        let bg_brush = CreateSolidBrush(COL_BAR_BG);
        if !bg_brush.is_null() {
            FillRect(hdc, &full, bg_brush);
            DeleteObject(bg_brush as _);
        }

        // Crisp mini icon loaded from mintube.ico
        let icon_sz = ((h as f64 * 0.60).round() as i32).max(12);
        let icon_x = (h - icon_sz) / 2 + 4;
        let icon_y = (h - icon_sz) / 2;
        let icon = BAR_ICON.load(Ordering::Relaxed);
        if icon != 0 {
            DrawIconEx(
                hdc,
                icon_x,
                icon_y,
                to_hicon(icon),
                icon_sz,
                icon_sz,
                0,
                null_mut(),
                DI_NORMAL,
            );
        }

        // Subtle live title
        let font_h = -((h as f64 * 0.56).round() as i32).max(10);
        let face = to_wide("Segoe UI");
        let font = CreateFontW(
            font_h,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            face.as_ptr(),
        );
        let old_font = if !font.is_null() {
            SelectObject(hdc, font as _)
        } else {
            null_mut()
        };
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, COL_FG);

        let title = LAST_TITLE.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let title_w = to_wide(&title);
        let mut text_rc = RECT {
            left: icon_x + icon_sz + 6,
            top: 0,
            right: (w - bw * 4 - 6).max(icon_x + icon_sz + 6),
            bottom: h,
        };
        DrawTextW(
            hdc,
            title_w.as_ptr(),
            (title_w.len().saturating_sub(1)) as i32,
            &mut text_rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        if !font.is_null() {
            SelectObject(hdc, old_font);
            DeleteObject(font as _);
        }

        // Right-side hover buttons: Sign In/Account, Minimize, Maximize/Restore, Close
        let hover = HOVER_BTN.load(Ordering::Relaxed);
        let signed_in = SIGNED_IN.load(Ordering::Relaxed);
        let wt_hwnd = to_hwnd(WT_HWND.load(Ordering::Relaxed));
        let is_max = IsZoomed(wt_hwnd) != 0;
        for i in 0..4 {
            let bx = w - bw * (4 - i);
            let btn_rc = RECT {
                left: bx,
                top: 0,
                right: bx + bw,
                bottom: h,
            };
            if hover == i {
                let col = if i == 3 {
                    COL_CLOSE_HOVER
                } else {
                    COL_HOVER_BG
                };
                let hb = CreateSolidBrush(col);
                if !hb.is_null() {
                    FillRect(hdc, &btn_rc, hb);
                    DeleteObject(hb as _);
                }
            }
            let pen_col = if i == 0 && signed_in {
                COL_ACCENT
            } else if hover == i {
                COL_FG_BRIGHT
            } else {
                COL_FG
            };
            let pen = CreatePen(PS_SOLID, 1, pen_col);
            if !pen.is_null() {
                let old_pen = SelectObject(hdc, pen as _);
                let cx = bx + bw / 2;
                let cy = h / 2;
                if i == 0 {
                    // Minimal key glyph (mint when signed in, muted when guest)
                    let null_brush = GetStockObject(HOLLOW_BRUSH);
                    let old_br = SelectObject(hdc, null_brush);
                    Ellipse(hdc, cx - 5, cy - 3, cx, cy + 2);
                    SelectObject(hdc, old_br);
                    MoveToEx(hdc, cx, cy, null_mut());
                    LineTo(hdc, cx + 6, cy);
                    MoveToEx(hdc, cx + 3, cy, null_mut());
                    LineTo(hdc, cx + 3, cy + 3);
                    MoveToEx(hdc, cx + 5, cy, null_mut());
                    LineTo(hdc, cx + 5, cy + 2);
                } else if i == 1 {
                    MoveToEx(hdc, cx - 4, cy + 1, null_mut());
                    LineTo(hdc, cx + 5, cy + 1);
                } else if i == 2 {
                    let null_brush = GetStockObject(HOLLOW_BRUSH);
                    let old_br = SelectObject(hdc, null_brush);
                    if is_max {
                        Rectangle(hdc, cx - 3, cy - 4, cx + 4, cy + 3);
                        Rectangle(hdc, cx - 5, cy - 2, cx + 2, cy + 5);
                    } else {
                        Rectangle(hdc, cx - 4, cy - 3, cx + 4, cy + 4);
                    }
                    SelectObject(hdc, old_br);
                } else {
                    MoveToEx(hdc, cx - 4, cy - 4, null_mut());
                    LineTo(hdc, cx + 5, cy + 5);
                    MoveToEx(hdc, cx + 4, cy - 4, null_mut());
                    LineTo(hdc, cx - 5, cy + 5);
                }
                SelectObject(hdc, old_pen);
                DeleteObject(pen as _);
            }
        }

        // 1px hairline separating bar from terminal
        let hpen = CreatePen(PS_SOLID, 1, COL_HAIRLINE);
        if !hpen.is_null() {
            let old_hpen = SelectObject(hdc, hpen as _);
            MoveToEx(hdc, 0, h - 1, null_mut());
            LineTo(hdc, w, h - 1);
            SelectObject(hdc, old_hpen);
            DeleteObject(hpen as _);
        }

        EndPaint(hwnd, &ps);
    }
}

fn auth_prompt_marker_path() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let p = strip_verbatim_disk_prefix(&PathBuf::from(local)).join("mintube-music");
    is_local_drive_path(&p).then(|| p.join(".auth-prompted"))
}

fn mark_auth_prompted() {
    let Some(marker) = auth_prompt_marker_path() else {
        return;
    };
    if let Some(parent) = marker.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::symlink_metadata(&marker).is_err() {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker);
    }
}

fn auth_scale(v: i32) -> i32 {
    let dpi = AUTH_DPI.load(Ordering::Relaxed);
    let dpi = if dpi == 0 { 96 } else { dpi };
    ((v as f64 * dpi as f64 / 96.0).round() as i32).max(1)
}

fn set_auth_status(text: &str, state: i32) {
    AUTH_STATUS_STATE.store(state, Ordering::Relaxed);
    *AUTH_STATUS_TEXT.lock().unwrap_or_else(|e| e.into_inner()) = text.to_owned();
    let dlg = to_hwnd(AUTH_DLG_HWND.load(Ordering::Relaxed));
    if !dlg.is_null() {
        unsafe {
            InvalidateRect(dlg, null(), 0);
        }
    }
}

unsafe fn paint_auth_dialog(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    if hdc.is_null() {
        return;
    }
    let mut rc: RECT = zeroed();
    GetWindowRect(hwnd, &mut rc);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let header_h = auth_scale(36);
    let pad = auth_scale(22);

    // Card background
    let body_rc = RECT {
        left: 0,
        top: header_h,
        right: w,
        bottom: h,
    };
    let bg_br = CreateSolidBrush(COL_TERM_BG);
    if !bg_br.is_null() {
        FillRect(hdc, &body_rc, bg_br);
        DeleteObject(bg_br as _);
    }

    // Header strip
    let hdr_rc = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: header_h,
    };
    let hdr_br = CreateSolidBrush(COL_BAR_BG);
    if !hdr_br.is_null() {
        FillRect(hdc, &hdr_rc, hdr_br);
        DeleteObject(hdr_br as _);
    }

    // Header icon
    let icon_sz = auth_scale(16);
    let icon_x = pad;
    let icon_y = (header_h - icon_sz) / 2;
    let icon = BAR_ICON.load(Ordering::Relaxed);
    if icon != 0 {
        DrawIconEx(
            hdc,
            icon_x,
            icon_y,
            to_hicon(icon),
            icon_sz,
            icon_sz,
            0,
            null_mut(),
            DI_NORMAL,
        );
    }

    // Header close button
    let close_w = auth_scale(40);
    let close_rc = RECT {
        left: w - close_w,
        top: 0,
        right: w,
        bottom: header_h,
    };
    let close_hover = AUTH_CLOSE_HOVER.load(Ordering::Relaxed);
    if close_hover {
        let ch = CreateSolidBrush(COL_CLOSE_HOVER);
        if !ch.is_null() {
            FillRect(hdc, &close_rc, ch);
            DeleteObject(ch as _);
        }
    }
    let xpen = CreatePen(
        PS_SOLID,
        1,
        if close_hover { COL_FG_BRIGHT } else { COL_FG },
    );
    if !xpen.is_null() {
        let old = SelectObject(hdc, xpen as _);
        let cx = w - close_w / 2;
        let cy = header_h / 2;
        let d = auth_scale(4);
        MoveToEx(hdc, cx - d, cy - d, null_mut());
        LineTo(hdc, cx + d + 1, cy + d + 1);
        MoveToEx(hdc, cx + d, cy - d, null_mut());
        LineTo(hdc, cx - d - 1, cy + d + 1);
        SelectObject(hdc, old);
        DeleteObject(xpen as _);
    }

    // Header divider
    let hpen = CreatePen(PS_SOLID, 1, COL_HAIRLINE);
    if !hpen.is_null() {
        let old = SelectObject(hdc, hpen as _);
        MoveToEx(hdc, 0, header_h - 1, null_mut());
        LineTo(hdc, w, header_h - 1);
        SelectObject(hdc, old);
        DeleteObject(hpen as _);
    }

    SetBkMode(hdc, TRANSPARENT as i32);

    // Header title
    let font_bold = AUTH_FONT_BOLD.load(Ordering::Relaxed);
    let old_font = if font_bold != 0 {
        SelectObject(hdc, font_bold as _)
    } else {
        null_mut()
    };
    SetTextColor(hdc, COL_FG_BRIGHT);
    let hdr_title = to_wide("MinTube Music");
    let mut hdr_text_rc = RECT {
        left: icon_x + icon_sz + auth_scale(8),
        top: 0,
        right: w - close_w - auth_scale(8),
        bottom: header_h,
    };
    DrawTextW(
        hdc,
        hdr_title.as_ptr(),
        (hdr_title.len().saturating_sub(1)) as i32,
        &mut hdr_text_rc,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    // Heading
    let heading = to_wide("Sign in to YouTube Music");
    let mut head_rc = RECT {
        left: pad,
        top: header_h + auth_scale(16),
        right: w - pad,
        bottom: header_h + auth_scale(38),
    };
    DrawTextW(
        hdc,
        heading.as_ptr(),
        (heading.len().saturating_sub(1)) as i32,
        &mut head_rc,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    // Compact 3-step visual guide with mint step badges
    let font_small = AUTH_FONT_SMALL.load(Ordering::Relaxed);
    let badge_d = auth_scale(16);
    let steps = [
        ("1", "Click Open Incognito and sign in to your account."),
        ("2", "Press F12 → Network → reload → copy Cookie: value."),
        ("3", "Close that window without signing out."),
    ];
    for (idx, (num, text)) in steps.iter().enumerate() {
        let sy = header_h + auth_scale(45 + idx as i32 * 22);
        let br = CreateSolidBrush(COL_BTN_BG);
        let pen = CreatePen(PS_SOLID, 1, COL_BTN_BORDER);
        if !br.is_null() && !pen.is_null() {
            let old_br = SelectObject(hdc, br as _);
            let old_pen = SelectObject(hdc, pen as _);
            Ellipse(hdc, pad, sy + auth_scale(2), pad + badge_d, sy + auth_scale(2) + badge_d);
            SelectObject(hdc, old_br);
            SelectObject(hdc, old_pen);
        }
        if !br.is_null() {
            DeleteObject(br as _);
        }
        if !pen.is_null() {
            DeleteObject(pen as _);
        }
        if font_small != 0 {
            SelectObject(hdc, font_small as _);
        }
        SetTextColor(hdc, COL_ACCENT);
        let num_w = to_wide(num);
        let mut nrc = RECT {
            left: pad,
            top: sy + auth_scale(2),
            right: pad + badge_d,
            bottom: sy + auth_scale(2) + badge_d,
        };
        DrawTextW(
            hdc,
            num_w.as_ptr(),
            (num_w.len().saturating_sub(1)) as i32,
            &mut nrc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SetTextColor(hdc, COL_FG);
        let txt_w = to_wide(text);
        let mut trc = RECT {
            left: pad + badge_d + auth_scale(8),
            top: sy,
            right: w - pad,
            bottom: sy + auth_scale(20),
        };
        DrawTextW(
            hdc,
            txt_w.as_ptr(),
            (txt_w.len().saturating_sub(1)) as i32,
            &mut trc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
    }

    // Status text
    let status_y = header_h + auth_scale(116);
    let status_col = match AUTH_STATUS_STATE.load(Ordering::Relaxed) {
        1 => COL_ACCENT,
        2 => COL_ERROR,
        _ => COL_FG_DIM,
    };
    SetTextColor(hdc, status_col);
    let status_str = AUTH_STATUS_TEXT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let status_w = to_wide(&status_str);
    let mut status_rc = RECT {
        left: pad,
        top: status_y,
        right: w - pad,
        bottom: status_y + auth_scale(22),
    };
    DrawTextW(
        hdc,
        status_w.as_ptr(),
        (status_w.len().saturating_sub(1)) as i32,
        &mut status_rc,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );

    // Manual paste toggle footer
    let manual_open = AUTH_MANUAL_OPEN.load(Ordering::Relaxed);
    let toggle_y = header_h + auth_scale(186);
    SetTextColor(hdc, COL_FG_DIM);
    let toggle_txt = to_wide(if manual_open {
        "Hide manual cookie paste"
    } else {
        "Paste cookie header manually"
    });
    let mut toggle_rc = RECT {
        left: pad,
        top: toggle_y,
        right: w - pad,
        bottom: toggle_y + auth_scale(22),
    };
    DrawTextW(
        hdc,
        toggle_txt.as_ptr(),
        (toggle_txt.len().saturating_sub(1)) as i32,
        &mut toggle_rc,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    // Optional manual input container
    if manual_open {
        let input_y = header_h + auth_scale(216);
        let input_h = auth_scale(34);
        let save_w = auth_scale(74);
        let input_r = w - pad - save_w - auth_scale(8);
        let focused = AUTH_EDIT_FOCUSED.load(Ordering::Relaxed);
        let input_br = CreateSolidBrush(COL_INPUT_BG);
        let border_col = if focused { COL_ACCENT } else { COL_BTN_BORDER };
        let input_pen = CreatePen(PS_SOLID, 1, border_col);
        if !input_br.is_null() && !input_pen.is_null() {
            let old_br = SelectObject(hdc, input_br as _);
            let old_pen = SelectObject(hdc, input_pen as _);
            let r = auth_scale(6);
            RoundRect(hdc, pad, input_y, input_r, input_y + input_h, r, r);
            SelectObject(hdc, old_br);
            SelectObject(hdc, old_pen);
        }
        if !input_br.is_null() {
            DeleteObject(input_br as _);
        }
        if !input_pen.is_null() {
            DeleteObject(input_pen as _);
        }

        let hint = to_wide("Clipboard auto-detect runs while this dialog is open.");
        let mut hint_rc = RECT {
            left: pad,
            top: input_y + input_h + auth_scale(6),
            right: w - pad,
            bottom: input_y + input_h + auth_scale(24),
        };
        SetTextColor(hdc, COL_FG_DIM);
        DrawTextW(
            hdc,
            hint.as_ptr(),
            (hint.len().saturating_sub(1)) as i32,
            &mut hint_rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
    }

    if font_bold != 0 {
        SelectObject(hdc, old_font);
    }
    EndPaint(hwnd, &ps);
}

unsafe fn draw_auth_button(dis: &DrawItemStruct) {
    let hdc = dis.hdc;
    let rc = dis.rc_item;
    let id = dis.ctl_id as usize;
    let pressed = (dis.item_state & ODS_SELECTED) != 0;
    let disabled = (dis.item_state & ODS_DISABLED) != 0;
    let focused = (dis.item_state & ODS_FOCUS) != 0;
    let needs_restart = AUTH_NEEDS_RESTART.load(Ordering::Relaxed);

    // Clear corners with card background
    let clear_br = CreateSolidBrush(COL_TERM_BG);
    if !clear_br.is_null() {
        FillRect(hdc, &rc, clear_br);
        DeleteObject(clear_br as _);
    }

    let (fill, border, text_col, label, bold) = match id {
        ID_AUTH_BROWSER => {
            if needs_restart {
                let f = if pressed { COL_ACCENT_DARK } else { COL_ACCENT };
                (f, f, COL_ACCENT_TEXT, "Restart to Apply", true)
            } else {
                let f = if pressed { COL_ACCENT_DARK } else { COL_ACCENT };
                (f, f, COL_ACCENT_TEXT, "Open Incognito", true)
            }
        }
        ID_AUTH_SAVE => {
            let f = if pressed { COL_ACCENT_DARK } else { COL_ACCENT };
            (f, f, COL_ACCENT_TEXT, "Save", true)
        }
        ID_AUTH_SIGNOUT => {
            if disabled {
                (COL_TERM_BG, COL_HAIRLINE, COL_FG_DIM, "Sign Out", false)
            } else {
                let f = if pressed { COL_HOVER_BG } else { COL_BTN_BG };
                (f, COL_BTN_BORDER, COL_FG, "Sign Out", false)
            }
        }
        _ => {
            let f = if pressed { COL_HOVER_BG } else { COL_BTN_BG };
            let b = if focused { COL_ACCENT } else { COL_BTN_BORDER };
            (f, b, COL_FG_BRIGHT, "Close", false)
        }
    };

    let br = CreateSolidBrush(fill);
    let pen = CreatePen(PS_SOLID, 1, border);
    if !br.is_null() && !pen.is_null() {
        let old_br = SelectObject(hdc, br as _);
        let old_pen = SelectObject(hdc, pen as _);
        let r = auth_scale(6);
        RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, r, r);
        SelectObject(hdc, old_br);
        SelectObject(hdc, old_pen);
    }
    if !br.is_null() {
        DeleteObject(br as _);
    }
    if !pen.is_null() {
        DeleteObject(pen as _);
    }

    let font = if bold {
        AUTH_FONT_BOLD.load(Ordering::Relaxed)
    } else {
        AUTH_FONT.load(Ordering::Relaxed)
    };
    let old_font = if font != 0 {
        SelectObject(hdc, font as _)
    } else {
        null_mut()
    };
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, text_col);
    let lbl = to_wide(label);
    let mut txt_rc = rc;
    DrawTextW(
        hdc,
        lbl.as_ptr(),
        (lbl.len().saturating_sub(1)) as i32,
        &mut txt_rc,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
    if font != 0 {
        SelectObject(hdc, old_font);
    }
}

unsafe fn layout_auth_dialog(hwnd: HWND) {
    let manual = AUTH_MANUAL_OPEN.load(Ordering::Relaxed);
    let dlg_w = auth_scale(468);
    let dlg_h = auth_scale(if manual { 326 } else { 252 });
    SetWindowPos(
        hwnd,
        null_mut(),
        0,
        0,
        dlg_w,
        dlg_h,
        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let header_h = auth_scale(36);
    let pad = auth_scale(22);
    let input_y = header_h + auth_scale(216);
    let input_h = auth_scale(34);
    let save_w = auth_scale(74);
    let input_r = dlg_w - pad - save_w - auth_scale(8);
    let edit_pad_x = auth_scale(10);
    let edit_h = auth_scale(18);
    let edit_y = input_y + (input_h - edit_h) / 2;

    let edit = to_hwnd(AUTH_EDIT_HWND.load(Ordering::Relaxed));
    let save = to_hwnd(AUTH_SAVE_HWND.load(Ordering::Relaxed));
    if !edit.is_null() {
        SetWindowPos(
            edit,
            null_mut(),
            pad + edit_pad_x,
            edit_y,
            (input_r - pad - edit_pad_x * 2).max(60),
            edit_h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        ShowWindow(edit, if manual { SW_SHOWNOACTIVATE } else { SW_HIDE });
        if manual {
            SetFocus(edit);
        }
    }
    if !save.is_null() {
        SetWindowPos(
            save,
            null_mut(),
            dlg_w - pad - save_w,
            input_y,
            save_w,
            input_h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        ShowWindow(save, if manual { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn try_capture_clipboard_cookie(dlg: HWND) {
    if !AUTH_WATCHING_CLIP.load(Ordering::Relaxed) {
        return;
    }
    let seq = GetClipboardSequenceNumber();
    if seq == AUTH_LAST_CLIP_SEQ.swap(seq, Ordering::Relaxed) {
        return;
    }
    if OpenClipboard(dlg) == 0 {
        return;
    }
    let handle = GetClipboardData(CF_UNICODETEXT);
    let mut candidate: Option<String> = None;
    if !handle.is_null() {
        let max_bytes = (crate::auth::MAX_COOKIE_BYTES + 1024) * 2;
        let bytes = GlobalSize(handle);
        if bytes >= 2 && bytes <= max_bytes {
            let ptr = GlobalLock(handle) as *const u16;
            if !ptr.is_null() {
                let max_units = bytes / 2;
                let slice = std::slice::from_raw_parts(ptr, max_units);
                let len = slice.iter().position(|&c| c == 0).unwrap_or(max_units);
                candidate = Some(String::from_utf16_lossy(&slice[..len]));
                GlobalUnlock(handle);
            }
        }
    }
    let Some(raw) = candidate else {
        CloseClipboard();
        return;
    };
    if crate::auth::normalize_and_validate_cookie(&raw).is_ok() {
        let res = crate::auth::save_cookie(&raw);
        let mut raw_bytes = raw.into_bytes();
        raw_bytes.fill(0);
        if let Ok(path) = res {
            // Clear the live session cookie from the clipboard after capturing it.
            let _ = EmptyClipboard();
            CloseClipboard();
            AUTH_LAST_CLIP_SEQ.store(GetClipboardSequenceNumber(), Ordering::Relaxed);
            AUTH_WATCHING_CLIP.store(false, Ordering::Relaxed);
            KillTimer(dlg, TIMER_CLIP_ID);
            on_auth_saved(dlg, &path, true);
            return;
        }
    } else {
        let mut raw_bytes = raw.into_bytes();
        raw_bytes.fill(0);
    }
    CloseClipboard();
}

fn on_auth_saved(hwnd: HWND, path: &str, from_clipboard: bool) {
    unsafe {
        SIGNED_IN.store(true, Ordering::Relaxed);
        AUTH_WATCHING_CLIP.store(false, Ordering::Relaxed);
        KillTimer(hwnd, TIMER_CLIP_ID);
        AUTH_NEEDS_RESTART.store(!AUTH_STANDALONE.load(Ordering::Relaxed), Ordering::Relaxed);
        let bar = to_hwnd(BAR_HWND.load(Ordering::Relaxed));
        if !bar.is_null() {
            InvalidateRect(bar, null(), 0);
        }
        let signout = to_hwnd(AUTH_SIGNOUT_HWND.load(Ordering::Relaxed));
        if !signout.is_null() {
            EnableWindow(signout, 1);
            InvalidateRect(signout, null(), 0);
        }
        let bbtn = to_hwnd(AUTH_BROWSER_HWND.load(Ordering::Relaxed));
        if !bbtn.is_null() {
            InvalidateRect(bbtn, null(), 0);
        }
        if AUTH_STANDALONE.load(Ordering::Relaxed) {
            let title = to_wide("MinTube Music");
            let note = if from_clipboard {
                format!("Cookie detected, saved, and cleared from clipboard:\n{path}")
            } else {
                format!("Signed in! Session saved to:\n{path}")
            };
            let body = to_wide(&note);
            MessageBoxW(hwnd, body.as_ptr(), title.as_ptr(), MB_OK | MB_ICONINFORMATION);
            DestroyWindow(hwnd);
        } else {
            let msg = if from_clipboard {
                "Captured & clipboard cleared! Click Restart to Apply."
            } else {
                "Signed in! Click Restart to Apply to load your library."
            };
            set_auth_status(msg, 1);
        }
    }
}

unsafe extern "system" fn auth_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER if wparam == TIMER_CLIP_ID => {
            try_capture_clipboard_cookie(hwnd);
            0
        }
        WM_PAINT => {
            paint_auth_dialog(hwnd);
            0
        }
        WM_DRAWITEM => {
            if lparam != 0 {
                let dis = &*(lparam as *const DrawItemStruct);
                draw_auth_button(dis);
            }
            1
        }
        WM_MOUSEMOVE => {
            if !AUTH_TRACKING_MOUSE.swap(true, Ordering::Relaxed) {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
            }
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut rc: RECT = zeroed();
            GetWindowRect(hwnd, &mut rc);
            let w = rc.right - rc.left;
            let on_close = y < auth_scale(36) && x >= w - auth_scale(40);
            if on_close != AUTH_CLOSE_HOVER.swap(on_close, Ordering::Relaxed) {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            AUTH_TRACKING_MOUSE.store(false, Ordering::Relaxed);
            if AUTH_CLOSE_HOVER.swap(false, Ordering::Relaxed) {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut rc: RECT = zeroed();
            GetWindowRect(hwnd, &mut rc);
            let w = rc.right - rc.left;
            let header_h = auth_scale(36);
            if y < header_h {
                if x >= w - auth_scale(40) {
                    DestroyWindow(hwnd);
                } else {
                    ReleaseCapture();
                    SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION, 0);
                }
                return 0;
            }
            let toggle_y = header_h + auth_scale(186);
            if y >= toggle_y && y <= toggle_y + auth_scale(22) {
                let next = !AUTH_MANUAL_OPEN.load(Ordering::Relaxed);
                AUTH_MANUAL_OPEN.store(next, Ordering::Relaxed);
                layout_auth_dialog(hwnd);
            }
            0
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as *mut c_void;
            SetTextColor(hdc, COL_FG_BRIGHT);
            SetBkColor(hdc, COL_INPUT_BG);
            let br = AUTH_EDIT_BRUSH.load(Ordering::Relaxed);
            if br != 0 {
                br as LRESULT
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_CTLCOLORSTATIC => {
            let hdc = wparam as *mut c_void;
            SetTextColor(hdc, COL_FG);
            SetBkColor(hdc, COL_TERM_BG);
            GetStockObject(HOLLOW_BRUSH) as LRESULT
        }
        WM_COMMAND => {
            let id = wparam & 0xFFFF;
            let code = (wparam >> 16) & 0xFFFF;
            if id == ID_AUTH_EDIT && (code == EN_SETFOCUS || code == EN_KILLFOCUS) {
                AUTH_EDIT_FOCUSED.store(code == EN_SETFOCUS, Ordering::Relaxed);
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            match id {
                ID_AUTH_BROWSER => {
                    if AUTH_NEEDS_RESTART.load(Ordering::Relaxed) {
                        PENDING_RELAUNCH.store(true, Ordering::Relaxed);
                        let wt = to_hwnd(WT_HWND.load(Ordering::Relaxed));
                        if !wt.is_null() && IsWindow(wt) != 0 {
                            PostMessageW(wt, WM_CLOSE, 0, 0);
                        }
                        DestroyWindow(hwnd);
                    } else {
                        match crate::browser_login::open_incognito_music() {
                            Ok(label) => {
                                AUTH_LAST_CLIP_SEQ.store(GetClipboardSequenceNumber(), Ordering::Relaxed);
                                AUTH_WATCHING_CLIP.store(true, Ordering::Relaxed);
                                SetTimer(hwnd, TIMER_CLIP_ID, 500, None);
                                set_auth_status(
                                    &format!("Opened {label} — watching clipboard for Cookie: header…"),
                                    0,
                                );
                            }
                            Err(err) => set_auth_status(&err, 2),
                        }
                    }
                    0
                }
                ID_AUTH_SAVE => {
                    let edit = to_hwnd(AUTH_EDIT_HWND.load(Ordering::Relaxed));
                    let len = GetWindowTextLengthW(edit);
                    if len <= 0 {
                        set_auth_status("Paste a Cookie header containing SAPISID=.", 2);
                        return 0;
                    }
                    let cap = (len as usize).min(crate::auth::MAX_COOKIE_BYTES + 1024);
                    let mut buf = vec![0u16; cap + 1];
                    let read = GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32);
                    let raw = if read > 0 {
                        String::from_utf16_lossy(&buf[..(read as usize).min(cap)])
                    } else {
                        String::new()
                    };
                    buf.fill(0);

                    let res = crate::auth::save_cookie(&raw);
                    let mut raw_bytes = raw.into_bytes();
                    raw_bytes.fill(0);

                    match res {
                        Ok(path) => {
                            let empty = to_wide("");
                            SetWindowTextW(edit, empty.as_ptr());
                            on_auth_saved(hwnd, &path, false);
                        }
                        Err(err) => {
                            set_auth_status(&err, 2);
                        }
                    }
                    0
                }
                ID_AUTH_SIGNOUT => {
                    match crate::auth::delete_cookie() {
                        Ok(_) => {
                            SIGNED_IN.store(false, Ordering::Relaxed);
                            AUTH_NEEDS_RESTART.store(false, Ordering::Relaxed);
                            let bar = to_hwnd(BAR_HWND.load(Ordering::Relaxed));
                            if !bar.is_null() {
                                InvalidateRect(bar, null(), 0);
                            }
                            let signout = to_hwnd(AUTH_SIGNOUT_HWND.load(Ordering::Relaxed));
                            if !signout.is_null() {
                                EnableWindow(signout, 0);
                                InvalidateRect(signout, null(), 0);
                            }
                            let bbtn = to_hwnd(AUTH_BROWSER_HWND.load(Ordering::Relaxed));
                            if !bbtn.is_null() {
                                InvalidateRect(bbtn, null(), 0);
                            }
                            set_auth_status("Signed out. Guest search mode restored.", 0);
                        }
                        Err(err) => set_auth_status(&err, 2),
                    }
                    0
                }
                ID_AUTH_CANCEL => {
                    DestroyWindow(hwnd);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            AUTH_WATCHING_CLIP.store(false, Ordering::Relaxed);
            KillTimer(hwnd, TIMER_CLIP_ID);
            AUTH_DLG_HWND.store(0, Ordering::Relaxed);
            AUTH_EDIT_HWND.store(0, Ordering::Relaxed);
            AUTH_SAVE_HWND.store(0, Ordering::Relaxed);
            AUTH_BROWSER_HWND.store(0, Ordering::Relaxed);
            AUTH_SIGNOUT_HWND.store(0, Ordering::Relaxed);
            AUTH_CANCEL_HWND.store(0, Ordering::Relaxed);
            AUTH_EDIT_FOCUSED.store(false, Ordering::Relaxed);
            AUTH_CLOSE_HOVER.store(false, Ordering::Relaxed);
            AUTH_TRACKING_MOUSE.store(false, Ordering::Relaxed);
            AUTH_MANUAL_OPEN.store(false, Ordering::Relaxed);
            AUTH_NEEDS_RESTART.store(false, Ordering::Relaxed);
            for slot in [&AUTH_FONT, &AUTH_FONT_BOLD, &AUTH_FONT_SMALL, &AUTH_EDIT_BRUSH] {
                let obj = slot.swap(0, Ordering::Relaxed);
                if obj != 0 {
                    DeleteObject(obj as _);
                }
            }
            if AUTH_STANDALONE.load(Ordering::Relaxed) {
                PostQuitMessage(0);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn open_auth_dialog(owner: HWND, standalone: bool) {
    unsafe {
        let existing = to_hwnd(AUTH_DLG_HWND.load(Ordering::Relaxed));
        if !existing.is_null() && IsWindow(existing) != 0 {
            SetForegroundWindow(existing);
            return;
        }
        AUTH_STANDALONE.store(standalone, Ordering::Relaxed);
        AUTH_MANUAL_OPEN.store(false, Ordering::Relaxed);
        AUTH_NEEDS_RESTART.store(false, Ordering::Relaxed);

        let hinstance: HINSTANCE = GetModuleHandleW(null());
        let cls = to_wide(AUTH_DLG_CLASS_NAME);
        if !AUTH_CLASS_REGISTERED.swap(true, Ordering::Relaxed) {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(auth_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW_ID as *const u16),
                hbrBackground: CreateSolidBrush(COL_TERM_BG) as HBRUSH,
                lpszMenuName: null(),
                lpszClassName: cls.as_ptr(),
                hIconSm: null_mut(),
            };
            if RegisterClassExW(&wc) == 0 {
                AUTH_CLASS_REGISTERED.store(false, Ordering::Relaxed);
                return;
            }
        }

        let dpi_src = if !owner.is_null() { owner } else { null_mut() };
        let dpi = if !dpi_src.is_null() { GetDpiForWindow(dpi_src) } else { 96 };
        let dpi = if dpi == 0 { 96 } else { dpi };
        AUTH_DPI.store(dpi, Ordering::Relaxed);

        let dlg_w = auth_scale(468);
        let dlg_h = auth_scale(252);
        let mut x = 200;
        let mut y = 200;
        let mon_hwnd = if !owner.is_null() { owner } else { to_hwnd(WT_HWND.load(Ordering::Relaxed)) };
        if !mon_hwnd.is_null() {
            let mut wr: RECT = zeroed();
            if GetWindowRect(mon_hwnd, &mut wr) != 0 {
                x = wr.left + ((wr.right - wr.left - dlg_w) / 2);
                y = wr.top + auth_scale(56);
            }
        }

        let title = to_wide("MinTube Music — Sign In");
        let dlg = CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            dlg_w,
            dlg_h,
            owner,
            null_mut(),
            hinstance,
            null(),
        );
        if dlg.is_null() {
            return;
        }
        AUTH_DLG_HWND.store(dlg as isize, Ordering::Relaxed);

        let dark: i32 = 1;
        DwmSetWindowAttribute(
            dlg,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const _ as *const c_void,
            size_of::<i32>() as u32,
        );
        let corners: i32 = DWMWCP_ROUND;
        DwmSetWindowAttribute(
            dlg,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corners as *const _ as *const c_void,
            size_of::<i32>() as u32,
        );
        let border_col: COLORREF = COL_BTN_BORDER;
        DwmSetWindowAttribute(
            dlg,
            DWMWA_BORDER_COLOR as u32,
            &border_col as *const _ as *const c_void,
            size_of::<COLORREF>() as u32,
        );

        let edit_br = CreateSolidBrush(COL_INPUT_BG);
        AUTH_EDIT_BRUSH.store(edit_br as isize, Ordering::Relaxed);

        let face = to_wide("Segoe UI");
        let font = CreateFontW(-auth_scale(13), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
        let font_bold = CreateFontW(-auth_scale(13), 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
        let font_small = CreateFontW(-auth_scale(12), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
        AUTH_FONT.store(font as isize, Ordering::Relaxed);
        AUTH_FONT_BOLD.store(font_bold as isize, Ordering::Relaxed);
        AUTH_FONT_SMALL.store(font_small as isize, Ordering::Relaxed);

        let header_h = auth_scale(36);
        let pad = auth_scale(22);
        let btn_y = header_h + auth_scale(144);
        let btn_h = auth_scale(34);
        let browser_w = auth_scale(156);
        let signout_w = auth_scale(86);
        let close_w = auth_scale(74);

        let edit_cls = to_wide("EDIT");
        let btn_cls = to_wide("BUTTON");
        let empty = to_wide("");

        let signed_in = crate::auth::is_signed_in();
        SIGNED_IN.store(signed_in, Ordering::Relaxed);
        AUTH_LAST_CLIP_SEQ.store(GetClipboardSequenceNumber(), Ordering::Relaxed);
        AUTH_WATCHING_CLIP.store(true, Ordering::Relaxed);
        SetTimer(dlg, TIMER_CLIP_ID, 500, None);
        if signed_in {
            set_auth_status("Signed in. Copy a new Cookie: header anytime to refresh.", 1);
        } else {
            set_auth_status("Watching clipboard for Cookie: header while open…", 0);
        }

        let browser_btn = CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            empty.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW,
            pad,
            btn_y,
            browser_w,
            btn_h,
            dlg,
            ID_AUTH_BROWSER as *mut c_void,
            hinstance,
            null(),
        );
        AUTH_BROWSER_HWND.store(browser_btn as isize, Ordering::Relaxed);

        let signout_btn = CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            empty.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW,
            pad + browser_w + auth_scale(8),
            btn_y,
            signout_w,
            btn_h,
            dlg,
            ID_AUTH_SIGNOUT as *mut c_void,
            hinstance,
            null(),
        );
        EnableWindow(signout_btn, if signed_in { 1 } else { 0 });
        AUTH_SIGNOUT_HWND.store(signout_btn as isize, Ordering::Relaxed);

        let cancel_btn = CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            empty.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW,
            dlg_w - pad - close_w,
            btn_y,
            close_w,
            btn_h,
            dlg,
            ID_AUTH_CANCEL as *mut c_void,
            hinstance,
            null(),
        );
        AUTH_CANCEL_HWND.store(cancel_btn as isize, Ordering::Relaxed);

        // Hidden manual fallback controls (shown when user clicks "Paste cookie header manually")
        let edit = CreateWindowExW(
            0,
            edit_cls.as_ptr(),
            empty.as_ptr(),
            WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL | ES_PASSWORD,
            0,
            0,
            10,
            10,
            dlg,
            ID_AUTH_EDIT as *mut c_void,
            hinstance,
            null(),
        );
        SendMessageW(edit, EM_LIMITTEXT, crate::auth::MAX_COOKIE_BYTES, 0);
        if !edit.is_null() && !font.is_null() {
            SendMessageW(edit, WM_SETFONT, font as WPARAM, 1);
        }
        AUTH_EDIT_HWND.store(edit as isize, Ordering::Relaxed);

        let save_btn = CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            empty.as_ptr(),
            WS_CHILD | WS_TABSTOP | BS_OWNERDRAW,
            0,
            0,
            10,
            10,
            dlg,
            ID_AUTH_SAVE as *mut c_void,
            hinstance,
            null(),
        );
        AUTH_SAVE_HWND.store(save_btn as isize, Ordering::Relaxed);

        layout_auth_dialog(dlg);
        SetFocus(browser_btn);
        SetForegroundWindow(dlg);
    }
}

unsafe extern "system" fn bar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let wt_hwnd = to_hwnd(WT_HWND.load(Ordering::Relaxed));
    match msg {
        WM_TIMER if wparam == TIMER_SYNC_ID => {
            if !is_verified_wt_window(wt_hwnd) {
                KillTimer(hwnd, TIMER_SYNC_ID);
                DestroyWindow(hwnd);
                return 0;
            }
            if !CHROME_REAPPLIED.load(Ordering::Relaxed) {
                let st = GetWindowLongPtrW(wt_hwnd, GWL_STYLE);
                if (st & WS_CAPTION as isize) != 0 {
                    let ico = find_asset("mintube.ico");
                    apply_borderless_dark_chrome(wt_hwnd, ico.as_deref());
                    CHROME_REAPPLIED.store(true, Ordering::Relaxed);
                }
            }
            if IsIconic(wt_hwnd) != 0 {
                if IsWindowVisible(hwnd) != 0 {
                    ShowWindow(hwnd, SW_HIDE);
                }
                LAST_MINIMIZED.store(true, Ordering::Relaxed);
                return 0;
            }
            if LAST_MINIMIZED.swap(false, Ordering::Relaxed) {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let title = clean_title(&get_window_title(wt_hwnd));
            {
                let mut cur = LAST_TITLE.lock().unwrap_or_else(|e| e.into_inner());
                if *cur != title {
                    *cur = title;
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            keep_above_target(hwnd, wt_hwnd);
            if !DRAGGING.load(Ordering::Relaxed) {
                position_from_target(hwnd, wt_hwnd, false);
            }
            0
        }
        WM_LBUTTONDBLCLK => {
            if !is_verified_wt_window(wt_hwnd) {
                return 0;
            }
            let x = (lparam & 0xFFFF) as i16 as i32;
            let mut rc: RECT = zeroed();
            GetWindowRect(hwnd, &mut rc);
            if hit_button(rc.right - rc.left, rc.bottom - rc.top, x) < 0 {
                let cmd = if IsZoomed(wt_hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                };
                ShowWindow(wt_hwnd, cmd);
                SetForegroundWindow(wt_hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            if !is_verified_wt_window(wt_hwnd) {
                return 0;
            }
            let x = (lparam & 0xFFFF) as i16 as i32;
            let mut rc: RECT = zeroed();
            GetWindowRect(hwnd, &mut rc);
            if hit_button(rc.right - rc.left, rc.bottom - rc.top, x) >= 0 {
                return 0;
            }
            if IsZoomed(wt_hwnd) == 0 {
                let mut pt: POINT = zeroed();
                let mut wt_rc: RECT = zeroed();
                GetCursorPos(&mut pt);
                GetWindowRect(wt_hwnd, &mut wt_rc);
                DRAG_START_X.store(pt.x, Ordering::Relaxed);
                DRAG_START_Y.store(pt.y, Ordering::Relaxed);
                DRAG_WT_LEFT.store(wt_rc.left, Ordering::Relaxed);
                DRAG_WT_TOP.store(wt_rc.top, Ordering::Relaxed);
                DRAGGING.store(true, Ordering::Relaxed);
                SetCapture(hwnd);
            }
            0
        }
        WM_MOUSEMOVE => {
            if DRAGGING.load(Ordering::Relaxed) {
                if !is_verified_wt_window(wt_hwnd) {
                    DRAGGING.store(false, Ordering::Relaxed);
                    ReleaseCapture();
                    return 0;
                }
                let mut pt: POINT = zeroed();
                GetCursorPos(&mut pt);
                let new_x = DRAG_WT_LEFT
                    .load(Ordering::Relaxed)
                    .saturating_add(pt.x.saturating_sub(DRAG_START_X.load(Ordering::Relaxed)));
                let new_y = DRAG_WT_TOP
                    .load(Ordering::Relaxed)
                    .saturating_add(pt.y.saturating_sub(DRAG_START_Y.load(Ordering::Relaxed)));
                SetWindowPos(
                    wt_hwnd,
                    null_mut(),
                    new_x,
                    new_y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                let (_, pad_l, _, pad_t) = frame_offsets(wt_hwnd);
                let top_border = visible_top_border(wt_hwnd);
                let bar_h = bar_height_for(wt_hwnd);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    new_x.saturating_add(pad_l),
                    new_y
                        .saturating_add(pad_t)
                        .saturating_add(top_border)
                        .saturating_sub(bar_h),
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return 0;
            }
            if !TRACKING_MOUSE.swap(true, Ordering::Relaxed) {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
            }
            let x = (lparam & 0xFFFF) as i16 as i32;
            let mut rc: RECT = zeroed();
            GetWindowRect(hwnd, &mut rc);
            let btn = hit_button(rc.right - rc.left, rc.bottom - rc.top, x);
            if btn != HOVER_BTN.swap(btn, Ordering::Relaxed) {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            TRACKING_MOUSE.store(false, Ordering::Relaxed);
            if HOVER_BTN.swap(-1, Ordering::Relaxed) != -1 {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONUP => {
            if DRAGGING.swap(false, Ordering::Relaxed) {
                ReleaseCapture();
                if is_verified_wt_window(wt_hwnd) {
                    SetForegroundWindow(wt_hwnd);
                }
                return 0;
            }
            if !is_verified_wt_window(wt_hwnd) {
                return 0;
            }
            let x = (lparam & 0xFFFF) as i16 as i32;
            let mut rc: RECT = zeroed();
            GetWindowRect(hwnd, &mut rc);
            match hit_button(rc.right - rc.left, rc.bottom - rc.top, x) {
                0 => {
                    open_auth_dialog(hwnd, false);
                }
                1 => {
                    ShowWindow(wt_hwnd, SW_MINIMIZE);
                }
                2 => {
                    let cmd = if IsZoomed(wt_hwnd) != 0 {
                        SW_RESTORE
                    } else {
                        SW_MAXIMIZE
                    };
                    ShowWindow(wt_hwnd, cmd);
                    SetForegroundWindow(wt_hwnd);
                }
                3 => {
                    PostMessageW(wt_hwnd, WM_CLOSE, 0, 0);
                }
                _ => {}
            }
            0
        }
        WM_PAINT => {
            paint_bar(hwnd);
            0
        }
        WM_DESTROY => {
            let dlg = AUTH_DLG_HWND.swap(0, Ordering::Relaxed);
            if dlg != 0 && IsWindow(to_hwnd(dlg)) != 0 {
                DestroyWindow(to_hwnd(dlg));
            }
            BAR_HWND.store(0, Ordering::Relaxed);
            for slot in [&BAR_ICON, &WT_BIG_ICON, &WT_SMALL_ICON] {
                let icon = slot.swap(0, Ordering::Relaxed);
                if icon != 0 {
                    DestroyIcon(to_hicon(icon));
                }
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn close_mutex(mutex: HANDLE) {
    if !mutex.is_null() {
        unsafe {
            CloseHandle(mutex);
        }
    }
}

fn run_app() {
    unsafe {
        // Harden DLL search order against CWD / planting attacks before loading any UI resources.
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        let empty = to_wide("");
        let _ = SetDllDirectoryW(empty.as_ptr());

        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        if std::env::args().any(|a| a == "--logout") {
            let title = to_wide("MinTube Music — Sign Out");
            match crate::auth::delete_cookie() {
                Ok((true, path)) => {
                    let msg = to_wide(&format!("Signed out.\nRemoved:\n{path}"));
                    MessageBoxW(null_mut(), msg.as_ptr(), title.as_ptr(), MB_OK | MB_ICONINFORMATION);
                }
                Ok((false, _)) => {
                    let msg = to_wide("Already signed out.");
                    MessageBoxW(null_mut(), msg.as_ptr(), title.as_ptr(), MB_OK | MB_ICONINFORMATION);
                }
                Err(err) => {
                    let msg = to_wide(&err);
                    MessageBoxW(null_mut(), msg.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
                }
            }
            return;
        }
        if std::env::args().any(|a| a == "--login") {
            open_auth_dialog(null_mut(), true);
            let mut msg: MSG = zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                let dlg = to_hwnd(AUTH_DLG_HWND.load(Ordering::Relaxed));
                if !dlg.is_null() && IsDialogMessageW(dlg, &msg) != 0 {
                    continue;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            return;
        }

        SIGNED_IN.store(crate::auth::is_signed_in(), Ordering::Relaxed);

        let mutex_name = to_wide(MUTEX_NAME);
        let mutex = CreateMutexW(null(), 1, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let existing = find_existing_ytm_window();
            if !existing.is_null() {
                if IsIconic(existing) != 0 {
                    ShowWindow(existing, SW_RESTORE);
                }
                SetForegroundWindow(existing);
            }
            close_mutex(mutex);
            return;
        }

        let mut wt_hwnd = find_existing_ytm_window();
        if wt_hwnd.is_null() {
            let before = snapshot_wt_windows();
            if !launch_wt() {
                close_mutex(mutex);
                return;
            }
            wt_hwnd = wait_for_new_wt_window(before, Duration::from_secs(10));
        }
        if wt_hwnd.is_null() {
            close_mutex(mutex);
            return;
        }

        let pid = window_pid(wt_hwnd);
        if pid == 0 {
            close_mutex(mutex);
            return;
        }
        WT_PID.store(pid, Ordering::Relaxed);
        WT_HWND.store(wt_hwnd as isize, Ordering::Relaxed);

        let icon_path = find_asset("mintube.ico");
        apply_borderless_dark_chrome(wt_hwnd, icon_path.as_deref());
        *LAST_TITLE.lock().unwrap_or_else(|e| e.into_inner()) =
            clean_title(&get_window_title(wt_hwnd));

        if let Some(ref p) = icon_path {
            BAR_ICON.store(load_icon_at(p, 16) as isize, Ordering::Relaxed);
        }

        let hinstance: HINSTANCE = GetModuleHandleW(null());
        let class_name = to_wide(BAR_CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0x0008, // CS_DBLCLKS
            lpfnWndProc: Some(bar_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW_ID as *const u16),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        if RegisterClassExW(&wc) == 0 {
            close_mutex(mutex);
            return;
        }

        let bar_title = to_wide(PROFILE_NAME);
        let bar_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            bar_title.as_ptr(),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            400,
            20,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        if bar_hwnd.is_null() {
            close_mutex(mutex);
            return;
        }
        BAR_HWND.store(bar_hwnd as isize, Ordering::Relaxed);

        let dark: i32 = 1;
        DwmSetWindowAttribute(
            bar_hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const _ as *const c_void,
            size_of::<i32>() as u32,
        );
        let corners: i32 = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(
            bar_hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corners as *const _ as *const c_void,
            size_of::<i32>() as u32,
        );
        let border_none: u32 = DWMWA_COLOR_NONE;
        DwmSetWindowAttribute(
            bar_hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border_none as *const _ as *const c_void,
            size_of::<u32>() as u32,
        );

        position_from_target(bar_hwnd, wt_hwnd, true);
        keep_above_target(bar_hwnd, wt_hwnd);
        SetForegroundWindow(wt_hwnd);
        SetTimer(bar_hwnd, TIMER_SYNC_ID, 16, None);

        // One-time prompt on first launch if no valid cookies.txt exists yet.
        if !SIGNED_IN.load(Ordering::Relaxed)
            && auth_prompt_marker_path().map(|p| !p.exists()).unwrap_or(false)
        {
            mark_auth_prompted();
            open_auth_dialog(bar_hwnd, false);
        }

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            let dlg = to_hwnd(AUTH_DLG_HWND.load(Ordering::Relaxed));
            if !dlg.is_null() && IsDialogMessageW(dlg, &msg) != 0 {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        close_mutex(mutex);
        if PENDING_RELAUNCH.swap(false, Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(300));
            if let Ok(exe) = std::env::current_exe() {
                let _ = Command::new(exe).spawn();
            }
        }
    }
}

pub fn run() {
    run_app();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_title_strips_control_and_bidi_chars_and_bounds_length() {
        let malicious = "Song\u{202E}evil\x00\n\rName · ytm-tui";
        assert_eq!(clean_title(malicious), "SongevilName");

        let long = "a".repeat(500);
        assert_eq!(clean_title(&long).len(), MAX_DISPLAY_TITLE_CHARS);

        assert_eq!(clean_title("   "), PROFILE_NAME);
        assert_eq!(clean_title("YouTube Music"), PROFILE_NAME);
        assert_eq!(clean_title("ytm-tui"), PROFILE_NAME);
        assert_eq!(clean_title(" · ytm-tui"), PROFILE_NAME);
    }

    #[test]
    fn exe_path_validator_blocks_injection_unc_and_relative_paths() {
        assert!(is_safe_exe_path_str(r"C:\Users\alice\AppData\Local\mintube-music\ytm-tui.exe"));
        assert!(is_safe_exe_path_str(r"D:\Portable Apps\MinTube Music\ytm-tui.exe"));
        assert!(!is_safe_exe_path_str("ytm-tui.exe"));
        assert!(!is_safe_exe_path_str("-p"));
        assert!(!is_safe_exe_path_str(r"\\attacker.example\share\ytm-tui.exe"));
        assert!(!is_safe_exe_path_str(r"\\?\UNC\attacker.example\share\ytm-tui.exe"));
        assert!(!is_safe_exe_path_str(r"\\.\pipe\evil"));
        assert!(!is_safe_exe_path_str(r"\Windows\System32\ytm-tui.exe"));
        assert!(!is_safe_exe_path_str(r"C:\foo;new-tab cmd.exe\ytm-tui.exe"));
        assert!(!is_safe_exe_path_str(r#"C:\foo"bar\ytm-tui.exe"#));
        assert!(!is_safe_exe_path_str("C:\\foo\nbar\\ytm-tui.exe"));
        assert!(!is_safe_exe_path_str("C:\\foo\0bar\\ytm-tui.exe"));
    }

    #[test]
    fn windows_terminal_image_validator_rejects_spoofed_and_unc_processes() {
        assert!(is_windows_terminal_image_path(
            r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.25.3551.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe"
        ));
        assert!(is_windows_terminal_image_path(
            r"C:\Users\alice\scoop\apps\windows-terminal\current\WindowsTerminal.exe"
        ));
        assert!(!is_windows_terminal_image_path(r"C:\Users\alice\Downloads\fake.exe"));
        assert!(!is_windows_terminal_image_path(
            r"\\attacker.example\share\WindowsTerminal.exe"
        ));
    }

    #[test]
    fn icon_and_pe_magic_validators_verify_real_assets() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(is_valid_ico_file(&manifest_dir.join("assets").join("mintube.ico")));
        assert!(!is_valid_ico_file(&manifest_dir.join("Cargo.toml")));
        assert!(!is_valid_pe_file(&manifest_dir.join("Cargo.toml")));
        if let Ok(exe) = std::env::current_exe() {
            assert!(is_valid_pe_file(&strip_verbatim_disk_prefix(&exe)));
        }
    }

    #[test]
    fn mintube_title_matcher_avoids_unrelated_terminals() {
        assert!(is_mintube_title("MinTube Music"));
        assert!(is_mintube_title("Track Name · ytm-tui"));
        assert!(!is_mintube_title("Windows PowerShell"));
        assert!(!is_mintube_title("Ubuntu - bash"));
    }
}
