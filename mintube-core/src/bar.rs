#[cfg(not(windows))]
pub struct BarHandle;
#[cfg(not(windows))]
impl BarHandle {
    pub fn spawn() -> Self {
        let h = Self;
        h.set_title("MinTube Music");
        h
    }
    pub fn set_title(&self, title: &str) {
        use std::io::Write;
        let clean: String = title
            .chars()
            .filter(|c| !c.is_control())
            .take(110)
            .collect();
        let label = if clean.is_empty() || clean == "MinTube Music" {
            "MinTube Music".to_owned()
        } else if clean.contains("MinTube Music") {
            clean
        } else {
            format!("{clean} · MinTube Music")
        };
        let mut out = std::io::stdout();
        let _ = write!(out, "\x1b]2;{label}\x07");
        let _ = out.flush();
    }
    #[allow(dead_code)]
    pub fn hwnd(&self) -> Option<*mut std::ffi::c_void> {
        None
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
    use std::sync::Mutex;
    use std::thread::{self, JoinHandle};

    use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
        DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
        FillRect, InvalidateRect, LineTo, MoveToEx, RoundRect, SelectObject, SetBkMode,
        SetTextColor, CLEARTYPE_QUALITY, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
        DT_VCENTER, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{
        GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, EnumWindows,
        GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindow,
        GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindow,
        IsWindowVisible, IsZoomed, KillTimer, LoadCursorW, LoadImageW, PostMessageW,
        PostQuitMessage, RegisterClassExW, SendMessageTimeoutW, SetTimer, SetWindowLongPtrW,
        SetWindowPos, ShowWindow, TranslateMessage, GWL_EXSTYLE, GWL_STYLE, GW_HWNDPREV, HICON,
        IMAGE_ICON, LR_LOADFROMFILE, MSG, SMTO_ABORTIFHUNG, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
        SW_SHOWNOACTIVATE, WM_CLOSE, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MOUSEMOVE, WM_PAINT, WM_SETICON, WM_TIMER, WNDCLASSEXW, WS_BORDER, WS_CAPTION,
        WS_DLGFRAME, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX,
        WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
    };

    const ICON_BYTES: &[u8] = include_bytes!("../assets/mintube.ico");
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;

    const CLASS_NAME: &str = "MinTubeCoreGrabberBar";
    const WT_CLASS: &str = "CASCADIA_HOSTING_WINDOW_CLASS";
    const TIMER_SYNC: usize = 1;
    const WM_MOUSELEAVE: u32 = 0x02A3;
    const WM_APP_QUIT: u32 = 0x8001;
    const DWMWCP_DONOTROUND: i32 = 1;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
    const DWMWA_VISIBLE_FRAME_BORDER_THICKNESS: u32 = 37;
    const IDC_ARROW_ID: usize = 32512;

    // COLORREF = 0x00BBGGRR
    const COL_BG: COLORREF = 0x0015_1113; // #131115 (blends seamlessly with TUI)
    const COL_LOGO_BG: COLORREF = 0x001A_1718; // #18171A
    const COL_MINT_1: COLORREF = 0x00A6_B814; // #14B8A6
    const COL_MINT_2: COLORREF = 0x00BF_D42D; // #2DD4BF
    const COL_MINT_3: COLORREF = 0x00B7_E76E; // #6EE7B7
    const COL_HAIRLINE: COLORREF = 0x0030_2529; // #292530
    const COL_FG: COLORREF = 0x00AD_9DA4; // #A49DAD
    const COL_FG_BRIGHT: COLORREF = 0x00F5_F0F2; // #F2F0F5
    const COL_HOVER: COLORREF = 0x002B_2225; // #25222B
    const COL_CLOSE_HOVER: COLORREF = 0x0026_26DC; // #DC2626

    static WT_HWND: AtomicIsize = AtomicIsize::new(0);
    static BAR_HWND: AtomicIsize = AtomicIsize::new(0);
    static WT_BIG_ICON: AtomicIsize = AtomicIsize::new(0);
    static WT_SMALL_ICON: AtomicIsize = AtomicIsize::new(0);
    static ORIG_STYLE: AtomicIsize = AtomicIsize::new(0);
    static STOP_FLAG: AtomicBool = AtomicBool::new(false);
    static DRAGGING: AtomicBool = AtomicBool::new(false);
    static TRACKING: AtomicBool = AtomicBool::new(false);
    static HOVER_BTN: AtomicI32 = AtomicI32::new(-1); // 0 min, 1 max, 2 close
    static DRAG_SX: AtomicI32 = AtomicI32::new(0);
    static DRAG_SY: AtomicI32 = AtomicI32::new(0);
    static DRAG_WL: AtomicI32 = AtomicI32::new(0);
    static DRAG_WT: AtomicI32 = AtomicI32::new(0);
    static LAST_MAX: AtomicBool = AtomicBool::new(false);
    static LAST_RECT: Mutex<[i32; 4]> = Mutex::new([0; 4]);
    static TITLE: Mutex<String> = Mutex::new(String::new());

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmExtendFrameIntoClientArea(hwnd: HWND, pmarinset: *const Margins) -> i32;
    }

    #[repr(C)]
    struct Margins {
        left: i32,
        right: i32,
        top: i32,
        bottom: i32,
    }

    fn ensure_icon_file() -> Option<std::path::PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join("mintube-core");
        if std::fs::symlink_metadata(&dir)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            return None;
        }
        let path = dir.join("mintube.ico");
        if std::fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            return None;
        }
        let ok = std::fs::metadata(&path)
            .map(|m| m.is_file() && m.len() == ICON_BYTES.len() as u64)
            .unwrap_or(false);
        if !ok {
            let _ = std::fs::create_dir_all(&dir);
            std::fs::write(&path, ICON_BYTES).ok()?;
        }
        Some(path)
    }

    unsafe fn apply_taskbar_icon(wt: HWND) {
        let Some(path) = ensure_icon_file() else {
            return;
        };
        let wide = to_wide(&path.to_string_lossy());
        for (slot, which, sz) in [
            (&WT_BIG_ICON, ICON_BIG, 32i32),
            (&WT_SMALL_ICON, ICON_SMALL, 16i32),
        ] {
            let icon = LoadImageW(null_mut(), wide.as_ptr(), IMAGE_ICON, sz, sz, LR_LOADFROMFILE) as HICON;
            if icon.is_null() {
                continue;
            }
            let mut res = 0usize;
            if SendMessageTimeoutW(wt, WM_SETICON, which, icon as isize, SMTO_ABORTIFHUNG, 400, &mut res) != 0 {
                let prev = slot.swap(icon as isize, Ordering::Relaxed);
                if prev != 0 {
                    DestroyIcon(prev as HICON);
                }
            } else {
                DestroyIcon(icon);
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe fn get_class(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    unsafe fn get_title(hwnd: HWND) -> String {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    unsafe fn find_host_wt() -> HWND {
        let fg = GetForegroundWindow();
        if !fg.is_null() && get_class(fg) == WT_CLASS {
            let t = get_title(fg).to_ascii_lowercase();
            if t.contains("mintube") {
                return fg;
            }
        }
        let mut found: HWND = null_mut();
        unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> i32 {
            if IsWindowVisible(h) == 0 || get_class(h) != WT_CLASS {
                return 1;
            }
            if get_title(h).to_ascii_lowercase().contains("mintube") {
                *(lp as *mut HWND) = h;
                return 0;
            }
            1
        }
        EnumWindows(Some(cb), &mut found as *mut _ as LPARAM);
        found
    }

    unsafe fn bar_height(wt: HWND) -> i32 {
        let dpi = GetDpiForWindow(wt);
        let dpi = if dpi == 0 { 96 } else { dpi };
        ((26.0 * dpi as f64 / 96.0).round() as i32).max(22)
    }

    unsafe fn btn_width(h: i32) -> i32 {
        (h as f64 * 1.45).round() as i32
    }

    unsafe fn visible_top_border(hwnd: HWND) -> i32 {
        let mut t: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_VISIBLE_FRAME_BORDER_THICKNESS,
            &mut t as *mut _ as *mut c_void,
            size_of::<u32>() as u32,
        ) == 0
        {
            i32::try_from(t).unwrap_or(0).max(0)
        } else {
            0
        }
    }

    unsafe fn sync_pos(bar: HWND, wt: HWND, force: bool) {
        if IsWindow(wt) == 0 {
            return;
        }
        if IsIconic(wt) != 0 {
            ShowWindow(bar, SW_HIDE);
            return;
        }
        ShowWindow(bar, SW_SHOWNOACTIVATE);
        let mut r: RECT = zeroed();
        GetWindowRect(wt, &mut r);
        let mut ext: RECT = zeroed();
        let (pad_l, pad_r, pad_t) = if DwmGetWindowAttribute(
            wt,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut ext as *mut _ as *mut c_void,
            size_of::<RECT>() as u32,
        ) == 0
        {
            ((ext.left - r.left).max(0), (r.right - ext.right).max(0), (ext.top - r.top).max(0))
        } else {
            (0, 0, 0)
        };
        let max = IsZoomed(wt) != 0;
        let bh = bar_height(wt);
        let top_border = visible_top_border(wt);
        let tx = r.left + pad_l;
        let tw = (r.right - r.left - pad_l - pad_r).max(120);
        // Shift non-maximized bar down over the invisible 1px DWM border so it sits flush on the TUI.
        let ty = if max { r.top + pad_t } else { r.top + pad_t + top_border - bh };
        let cur = [r.left, r.top, r.right, r.bottom];
        let mut last = LAST_RECT.lock().unwrap_or_else(|e| e.into_inner());
        if force || cur != *last || max != LAST_MAX.load(Ordering::Relaxed) {
            *last = cur;
            LAST_MAX.store(max, Ordering::Relaxed);
            SetWindowPos(bar, null_mut(), tx, ty, tw, bh, SWP_NOZORDER | SWP_NOACTIVATE);
            InvalidateRect(bar, null(), 0);
        }
    }

    unsafe fn keep_above(bar: HWND, wt: HWND) {
        if IsWindow(wt) == 0 || IsIconic(wt) != 0 || IsWindowVisible(bar) == 0 {
            return;
        }
        let above = GetWindow(wt, GW_HWNDPREV);
        if above == bar {
            return;
        }
        let insert_after = if above.is_null() {
            null_mut()
        } else if (GetWindowLongPtrW(above, GWL_EXSTYLE) & WS_EX_TOPMOST as isize) != 0 {
            (-2isize) as HWND
        } else {
            above
        };
        SetWindowPos(bar, insert_after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }

    unsafe fn paint(hwnd: HWND) {
        let mut ps: PAINTSTRUCT = zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }
        let mut rc: RECT = zeroed();
        GetWindowRect(hwnd, &mut rc);
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        let bw = btn_width(h);

        let bg = CreateSolidBrush(COL_BG);
        let full = RECT { left: 0, top: 0, right: w, bottom: h };
        FillRect(hdc, &full, bg);
        DeleteObject(bg as _);

        // Minimal bottom hairline to separate bar from TUI subtly.
        let line_pen = CreatePen(PS_SOLID, 1, COL_HAIRLINE);
        let old_p = SelectObject(hdc, line_pen as _);
        MoveToEx(hdc, 0, h - 1, null_mut());
        LineTo(hdc, w, h - 1);
        SelectObject(hdc, old_p);
        DeleteObject(line_pen as _);

        // Exact rounded-squircle MinTube logo with 3 pill bars.
        let lsz = ((h as f64 * 0.62).round() as i32).max(14);
        let lx = 10;
        let ly = (h - lsz) / 2;
        let lbg = CreateSolidBrush(COL_LOGO_BG);
        let lpen = CreatePen(PS_SOLID, 1, COL_MINT_2);
        let obr = SelectObject(hdc, lbg as _);
        let op = SelectObject(hdc, lpen as _);
        let cr = (lsz as f64 * 0.42).round() as i32;
        RoundRect(hdc, lx, ly, lx + lsz, ly + lsz, cr, cr);
        SelectObject(hdc, obr);
        SelectObject(hdc, op);
        DeleteObject(lbg as _);
        DeleteObject(lpen as _);

        let pad = (lsz as f64 * 0.22).round() as i32;
        let inner_w = lsz - pad * 2;
        let bar_w = (inner_w / 4).max(2);
        let gap = ((inner_w - bar_w * 3) / 2).max(1);
        let base_x = lx + pad + (inner_w - (bar_w * 3 + gap * 2)) / 2;
        let specs = [
            (0.42f64, 0.29f64, COL_MINT_1),
            (0.72f64, 0.14f64, COL_MINT_2),
            (0.56f64, 0.22f64, COL_MINT_3),
        ];
        for (i, (hf, yf, col)) in specs.into_iter().enumerate() {
            let bx = base_x + i as i32 * (bar_w + gap);
            let by = ly + (lsz as f64 * yf).round() as i32;
            let bh_pill = (lsz as f64 * hf).round().max(3.0) as i32;
            let b = CreateSolidBrush(col);
            let p = CreatePen(PS_SOLID, 1, col);
            let ob = SelectObject(hdc, b as _);
            let opp = SelectObject(hdc, p as _);
            RoundRect(hdc, bx, by, bx + bar_w, by + bh_pill, bar_w, bar_w);
            SelectObject(hdc, ob);
            SelectObject(hdc, opp);
            DeleteObject(b as _);
            DeleteObject(p as _);
        }

        // Quiet title text.
        let fh = -((h as f64 * 0.46).round() as i32).max(10);
        let face = to_wide("Segoe UI");
        let font = CreateFontW(fh, 0, 0, 0, 500, 0, 0, 0, 1, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
        let old_f = SelectObject(hdc, font as _);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, COL_FG);
        let txt = {
            let g = TITLE.lock().unwrap_or_else(|e| e.into_inner());
            if g.is_empty() { "MinTube Music".to_owned() } else { g.clone() }
        };
        let tw = to_wide(&txt);
        let mut trc = RECT {
            left: lx + lsz + 8,
            top: 0,
            right: (w - bw * 3 - 8).max(lx + lsz + 8),
            bottom: h - 1,
        };
        DrawTextW(hdc, tw.as_ptr(), (tw.len().saturating_sub(1)) as i32, &mut trc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        SelectObject(hdc, old_f);
        DeleteObject(font as _);

        // Minimal hover window controls: minimize, maximize/restore, close.
        let hover = HOVER_BTN.load(Ordering::Relaxed);
        let wt = WT_HWND.load(Ordering::Relaxed) as HWND;
        let is_max = !wt.is_null() && IsZoomed(wt) != 0;
        for i in 0..3 {
            let bx = w - bw * (3 - i);
            if hover == i {
                let brc = RECT { left: bx, top: 0, right: bx + bw, bottom: h - 1 };
                let hb = CreateSolidBrush(if i == 2 { COL_CLOSE_HOVER } else { COL_HOVER });
                FillRect(hdc, &brc, hb);
                DeleteObject(hb as _);
            }
            let pcol = if hover == i { COL_FG_BRIGHT } else { COL_FG };
            let pen = CreatePen(PS_SOLID, 1, pcol);
            let op = SelectObject(hdc, pen as _);
            let cx = bx + bw / 2;
            let cy = (h - 1) / 2;
            let s = 4;
            match i {
                0 => {
                    MoveToEx(hdc, cx - s, cy + 1, null_mut());
                    LineTo(hdc, cx + s + 1, cy + 1);
                }
                1 => {
                    let off = if is_max { 1 } else { 0 };
                    MoveToEx(hdc, cx - s + off, cy - s + off, null_mut());
                    LineTo(hdc, cx + s + off, cy - s + off);
                    LineTo(hdc, cx + s + off, cy + s + off);
                    LineTo(hdc, cx - s + off, cy + s + off);
                    LineTo(hdc, cx - s + off, cy - s + off);
                }
                _ => {
                    MoveToEx(hdc, cx - s, cy - s, null_mut());
                    LineTo(hdc, cx + s + 1, cy + s + 1);
                    MoveToEx(hdc, cx + s, cy - s, null_mut());
                    LineTo(hdc, cx - s - 1, cy + s + 1);
                }
            }
            SelectObject(hdc, op);
            DeleteObject(pen as _);
        }
        EndPaint(hwnd, &ps);
    }

    unsafe fn hit_btn(hwnd: HWND, x: i32) -> i32 {
        let mut r: RECT = zeroed();
        GetWindowRect(hwnd, &mut r);
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        let bw = btn_width(h);
        if x >= w - bw {
            2
        } else if x >= w - bw * 2 {
            1
        } else if x >= w - bw * 3 {
            0
        } else {
            -1
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let wt = WT_HWND.load(Ordering::Relaxed) as HWND;
        match msg {
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_TIMER if wparam == TIMER_SYNC => {
                if STOP_FLAG.load(Ordering::Relaxed) || wt.is_null() || IsWindow(wt) == 0 {
                    DestroyWindow(hwnd);
                    return 0;
                }
                sync_pos(hwnd, wt, false);
                keep_above(hwnd, wt);
                0
            }
            WM_MOUSEMOVE => {
                if !TRACKING.swap(true, Ordering::Relaxed) {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut tme);
                }
                if DRAGGING.load(Ordering::Relaxed) && !wt.is_null() {
                    let mut pt: POINT = zeroed();
                    GetCursorPos(&mut pt);
                    let nx = DRAG_WL.load(Ordering::Relaxed) + (pt.x - DRAG_SX.load(Ordering::Relaxed));
                    let ny = DRAG_WT.load(Ordering::Relaxed) + (pt.y - DRAG_SY.load(Ordering::Relaxed));
                    SetWindowPos(wt, null_mut(), nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                    sync_pos(hwnd, wt, true);
                    return 0;
                }
                let x = (lparam & 0xFFFF) as i16 as i32;
                let hb = hit_btn(hwnd, x);
                if hb != HOVER_BTN.swap(hb, Ordering::Relaxed) {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_MOUSELEAVE => {
                TRACKING.store(false, Ordering::Relaxed);
                if HOVER_BTN.swap(-1, Ordering::Relaxed) != -1 {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONDOWN => {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let btn = hit_btn(hwnd, x);
                if btn >= 0 && !wt.is_null() {
                    match btn {
                        0 => { ShowWindow(wt, SW_MINIMIZE); }
                        1 => { ShowWindow(wt, if IsZoomed(wt) != 0 { SW_RESTORE } else { SW_MAXIMIZE }); }
                        _ => { PostMessageW(wt, WM_CLOSE, 0, 0); }
                    }
                    return 0;
                }
                if !wt.is_null() && IsZoomed(wt) == 0 {
                    let mut pt: POINT = zeroed();
                    GetCursorPos(&mut pt);
                    let mut r: RECT = zeroed();
                    GetWindowRect(wt, &mut r);
                    DRAG_SX.store(pt.x, Ordering::Relaxed);
                    DRAG_SY.store(pt.y, Ordering::Relaxed);
                    DRAG_WL.store(r.left, Ordering::Relaxed);
                    DRAG_WT.store(r.top, Ordering::Relaxed);
                    DRAGGING.store(true, Ordering::Relaxed);
                    SetTimer(hwnd, TIMER_SYNC, 16, None);
                    SetCapture(hwnd);
                }
                0
            }
            WM_LBUTTONUP => {
                if DRAGGING.swap(false, Ordering::Relaxed) {
                    SetTimer(hwnd, TIMER_SYNC, 100, None);
                    ReleaseCapture();
                }
                0
            }
            WM_LBUTTONDBLCLK => {
                if !wt.is_null() && hit_btn(hwnd, (lparam & 0xFFFF) as i16 as i32) < 0 {
                    ShowWindow(wt, if IsZoomed(wt) != 0 { SW_RESTORE } else { SW_MAXIMIZE });
                }
                0
            }
            WM_APP_QUIT => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                KillTimer(hwnd, TIMER_SYNC);
                BAR_HWND.store(0, Ordering::Relaxed);
                let orig = ORIG_STYLE.swap(0, Ordering::Relaxed);
                if orig != 0 && !wt.is_null() && IsWindow(wt) != 0 {
                    SetWindowLongPtrW(wt, GWL_STYLE, orig);
                    SetWindowPos(wt, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
                }
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub struct BarHandle {
        thread: Option<JoinHandle<()>>,
    }

    impl BarHandle {
        pub fn spawn() -> Self {
            let no_bar = std::env::args().any(|a| a == "--no-bar");
            STOP_FLAG.store(false, Ordering::Relaxed);
            let thread = thread::spawn(move || unsafe {
                let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                // Retry briefly: Windows Terminal may still be initializing its window title on launch.
                let mut wt: HWND = null_mut();
                for _ in 0..50 {
                    if STOP_FLAG.load(Ordering::Relaxed) {
                        return;
                    }
                    wt = find_host_wt();
                    if !wt.is_null() {
                        break;
                    }
                    thread::sleep(std::time::Duration::from_millis(100));
                }
                if wt.is_null() {
                    return;
                }
                WT_HWND.store(wt as isize, Ordering::Relaxed);
                if no_bar {
                    return;
                }
                let style = GetWindowLongPtrW(wt, GWL_STYLE);
                ORIG_STYLE.store(style, Ordering::Relaxed);
                let strip = (WS_CAPTION | WS_BORDER | WS_DLGFRAME) as isize;
                let keep = (WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU) as isize;
                SetWindowLongPtrW(wt, GWL_STYLE, (style & !strip) | keep);
                let dark: i32 = 1;
                DwmSetWindowAttribute(wt, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &dark as *const _ as *const c_void, size_of::<i32>() as u32);
                let corners: i32 = DWMWCP_DONOTROUND;
                DwmSetWindowAttribute(wt, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &corners as *const _ as *const c_void, size_of::<i32>() as u32);
                let bnone: u32 = DWMWA_COLOR_NONE;
                DwmSetWindowAttribute(wt, DWMWA_BORDER_COLOR as u32, &bnone as *const _ as *const c_void, size_of::<u32>() as u32);
                let cap: COLORREF = COL_BG;
                DwmSetWindowAttribute(wt, DWMWA_CAPTION_COLOR as u32, &cap as *const _ as *const c_void, size_of::<COLORREF>() as u32);
                let margins = Margins { left: 0, right: 0, top: 0, bottom: 0 };
                DwmExtendFrameIntoClientArea(wt, &margins);
                apply_taskbar_icon(wt);
                SetWindowPos(wt, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);

                let hinst: HINSTANCE = GetModuleHandleW(null());
                let cls = to_wide(CLASS_NAME);
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: 0x0008, // CS_DBLCLKS
                    lpfnWndProc: Some(wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinst,
                    hIcon: null_mut(),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW_ID as *const u16),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: cls.as_ptr(),
                    hIconSm: null_mut(),
                };
                RegisterClassExW(&wc);
                let bar = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    cls.as_ptr(),
                    to_wide("MinTube Music").as_ptr(),
                    WS_POPUP | WS_VISIBLE,
                    0,
                    0,
                    400,
                    24,
                    null_mut(),
                    null_mut(),
                    hinst,
                    null(),
                );
                if bar.is_null() {
                    return;
                }
                BAR_HWND.store(bar as isize, Ordering::Relaxed);
                DwmSetWindowAttribute(bar, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &dark as *const _ as *const c_void, size_of::<i32>() as u32);
                DwmSetWindowAttribute(bar, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &corners as *const _ as *const c_void, size_of::<i32>() as u32);
                DwmSetWindowAttribute(bar, DWMWA_BORDER_COLOR as u32, &bnone as *const _ as *const c_void, size_of::<u32>() as u32);

                sync_pos(bar, wt, true);
                keep_above(bar, wt);
                SetTimer(bar, TIMER_SYNC, 100, None);

                let mut msg: MSG = zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });
            Self { thread: Some(thread) }
        }

        pub fn set_title(&self, title: &str) {
            *TITLE.lock().unwrap_or_else(|e| e.into_inner()) = title.to_owned();
            let bar = BAR_HWND.load(Ordering::Relaxed) as HWND;
            if !bar.is_null() {
                unsafe { InvalidateRect(bar, null(), 0); }
            }
        }

        pub fn hwnd(&self) -> Option<*mut c_void> {
            let bar = BAR_HWND.load(Ordering::Relaxed) as HWND;
            if !bar.is_null() {
                return Some(bar as *mut c_void);
            }
            let wt = WT_HWND.load(Ordering::Relaxed) as HWND;
            (!wt.is_null()).then_some(wt as *mut c_void)
        }
    }

    impl Drop for BarHandle {
        fn drop(&mut self) {
            STOP_FLAG.store(true, Ordering::Relaxed);
            let bar = BAR_HWND.load(Ordering::Relaxed) as HWND;
            if !bar.is_null() {
                unsafe { PostMessageW(bar, WM_APP_QUIT, 0, 0); }
            }
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

#[cfg(windows)]
pub use win::BarHandle;
