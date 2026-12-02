#![allow(unsafe_op_in_unsafe_fn)]

use std::{
    ffi::c_void,
    mem::size_of,
    path::PathBuf,
    ptr, slice,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use chrono::Local;
use windows_sys::Win32::{
    Foundation::{
        BOOL, COLORREF, CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM,
        LRESULT, RECT, TRUE, WPARAM,
    },
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC,
            CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS,
            DT_CALCRECT, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
            DrawTextW, EndPaint, FF_DONTCARE, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, GdiFlush,
            GetMonitorInfoW, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
            MonitorFromWindow, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode,
            SetTextColor, TRANSPARENT,
        },
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{
            CreateMutexW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
    UI::{
        HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
            SetProcessDpiAwarenessContext,
        },
        WindowsAndMessaging::{
            CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW,
            DispatchMessageW, EnumWindows, GW_HWNDPREV, GWL_EXSTYLE, GWL_STYLE, GWLP_USERDATA,
            GetClientRect, GetForegroundWindow, GetMessageW, GetWindow, GetWindowLongPtrW,
            GetWindowRect, GetWindowThreadProcessId, HCURSOR, HTCAPTION, HWND_NOTOPMOST,
            HWND_TOPMOST, IDC_HAND, IsIconic, IsWindowVisible, IsZoomed, LoadCursorW,
            MA_NOACTIVATE, MSG, PostQuitMessage, RegisterClassW, SW_HIDE, SWP_NOACTIVATE,
            SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW, SetTimer,
            SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WM_DESTROY,
            WM_ERASEBKGND, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
            WM_NCCREATE, WM_NCLBUTTONDBLCLK, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
            WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
};

use crate::{
    locale::AppLocale,
    model::{AnalyticsSummary, UsageSnapshot, UsageStatus, format_compact_tokens},
};

const CLASS_NAME: &str = "ConfigCrate.CodexTitlebarMeter.Overlay";
const WINDOW_NAME: &str = "Codex Context Dashboard Meter";
const MUTEX_NAME: &str = "Local\\ConfigCrate.CodexTitlebarMeter.4BC6AD61";
const TRACK_TIMER: usize = 1;
const TRACK_INTERVAL_MS: u32 = 100;
const LOCALE_CHECK_INTERVAL: Duration = Duration::from_secs(2);
const STALE_AFTER_SECONDS: i64 = 120;

const BG_R: u8 = 24;
const BG_G: u8 = 24;
const BG_B: u8 = 24;

#[derive(Clone, Copy)]
struct Palette {
    accent: (u8, u8, u8),
}

impl Palette {
    const fn purple() -> Self {
        Self {
            accent: (167, 139, 250),
        }
    }

    const fn blue() -> Self {
        Self {
            accent: (96, 165, 250),
        }
    }

    const fn green() -> Self {
        Self {
            accent: (52, 211, 153),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct HitZones {
    quota_5h: Option<(i32, i32)>,
    quota_7d: Option<(i32, i32)>,
    context: Option<(i32, i32)>,
    speed: Option<(i32, i32)>,
    tokens: Option<(i32, i32)>,
    cli: Option<(i32, i32)>,
    menu: Option<(i32, i32)>,
}

fn hit_contains(zone: Option<(i32, i32)>, x: i32) -> Option<i32> {
    zone.and_then(|(l, r)| (x >= l && x <= r).then_some((l + r) / 2))
}

struct AppState {
    overlay: HWND,
    target: HWND,
    snapshot: UsageSnapshot,
    analytics: AnalyticsSummary,
    palette_index: usize,
    locale: AppLocale,
    next_locale_check: Instant,
    last_rect: Option<RECT>,
    is_visible: bool,
    is_topmost: bool,
    last_stale: bool,
    hit_zones: HitZones,
}

unsafe impl Send for AppState {}

static STATE: OnceLock<Mutex<AppState>> = OnceLock::new();
static PALETTES: [Palette; 3] = [Palette::purple(), Palette::blue(), Palette::green()];
static CODEX_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn run() -> Result<()> {
    let Some(_instance) = InstanceMutex::acquire()? else {
        return Ok(());
    };
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    if instance.is_null() {
        bail!(
            "GetModuleHandleW failed: {}",
            std::io::Error::last_os_error()
        );
    }

    let class_name = wide(CLASS_NAME);
    let cursor = unsafe { LoadCursorW(ptr::null_mut(), IDC_HAND) };
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: ptr::null_mut(),
        hCursor: cursor as HCURSOR,
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        bail!("RegisterClassW failed: {}", std::io::Error::last_os_error());
    }

    let window_name = wide(WINDOW_NAME);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            window_name.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        bail!(
            "CreateWindowExW failed: {}",
            std::io::Error::last_os_error()
        );
    }
    let saved_settings = crate::settings::Settings::load();

    STATE
        .set(Mutex::new(AppState {
            overlay: hwnd,
            target: ptr::null_mut(),
            snapshot: UsageSnapshot::default(),
            analytics: AnalyticsSummary::default(),
            palette_index: saved_settings.palette_index % PALETTES.len(),
            locale: AppLocale::detect(),
            next_locale_check: Instant::now() + LOCALE_CHECK_INTERVAL,
            last_rect: None,
            is_visible: false,
            is_topmost: false,
            last_stale: false,
            hit_zones: HitZones::default(),
        }))
        .map_err(|_| anyhow::anyhow!("application state was already initialized"))?;

    if unsafe { SetTimer(hwnd, TRACK_TIMER, TRACK_INTERVAL_MS, None) } == 0 {
        bail!("SetTimer failed: {}", std::io::Error::last_os_error());
    }
    track_codex_window();
    crate::hover_card::init();
    crate::dashboard::ensure_server_started();
    crate::analytics::start_worker();
    crate::codex::start_worker();

    let mut message: MSG = unsafe { std::mem::zeroed() };
    loop {
        let result = unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) };
        if result == -1 {
            return Err(std::io::Error::last_os_error()).context("GetMessageW failed");
        }
        if result == 0 {
            break;
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

struct InstanceMutex(HANDLE);

impl InstanceMutex {
    fn acquire() -> Result<Option<Self>> {
        let name = wide(MUTEX_NAME);
        let handle = unsafe { CreateMutexW(ptr::null(), 1, name.as_ptr()) };
        if handle.is_null() {
            bail!("CreateMutexW failed: {}", std::io::Error::last_os_error());
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            return Ok(None);
        }
        Ok(Some(Self(handle)))
    }
}

impl Drop for InstanceMutex {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCCREATE => {
            let create = lparam as *const CREATESTRUCTW;
            if !create.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*create).lpCreateParams as isize);
            }
            TRUE as LRESULT
        }
        WM_TIMER if wparam == TRACK_TIMER => {
            crate::dashboard::poll_panel_lifecycle(hwnd);
            crate::hover_card::poll_hover_lifecycle(hwnd);
            track_codex_window();
            0
        }
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            let x = (lparam as u16) as i16 as i32;
            let hit_zones = STATE
                .get()
                .and_then(|s| s.lock().ok())
                .map(|s| s.hit_zones)
                .unwrap_or_default();
            let zone_and_cx = if let Some(cx) = hit_contains(hit_zones.quota_5h, x) {
                Some((crate::hover_card::HoverZone::Quota5h, cx))
            } else if let Some(cx) = hit_contains(hit_zones.quota_7d, x) {
                Some((crate::hover_card::HoverZone::Quota7d, cx))
            } else if let Some(cx) = hit_contains(hit_zones.context, x) {
                Some((crate::hover_card::HoverZone::Context, cx))
            } else if let Some(cx) = hit_contains(hit_zones.speed, x) {
                Some((crate::hover_card::HoverZone::Speed, cx))
            } else if let Some(cx) = hit_contains(hit_zones.tokens, x) {
                Some((crate::hover_card::HoverZone::Tokens, cx))
            } else if let Some(cx) = hit_contains(hit_zones.cli, x) {
                Some((crate::hover_card::HoverZone::Cli, cx))
            } else if let Some(cx) = hit_contains(hit_zones.menu, x) {
                Some((crate::hover_card::HoverZone::Menu, cx))
            } else {
                None
            };
            if let Some((zone, local_cx)) = zone_and_cx {
                let mut overlay_rect = empty_rect();
                GetWindowRect(hwnd, &mut overlay_rect);
                let dpi = GetDpiForWindow(hwnd).max(96);
                let scale = dpi as f32 / 96.0_f32;
                crate::hover_card::show_or_update(
                    zone,
                    overlay_rect.left + local_cx,
                    overlay_rect.bottom,
                    scale,
                );
            }
            0
        }
        WM_LBUTTONDOWN => {
            crate::hover_card::hide();
            let x = (lparam as u16) as i16 as i32;
            let (needs_auth, hit_zones, active_cwd) = STATE
                .get()
                .and_then(|s| s.lock().ok())
                .map(|s| {
                    (
                        s.snapshot.status == Some(UsageStatus::AuthenticationRequired),
                        s.hit_zones,
                        s.analytics.active_cwd.clone(),
                    )
                })
                .unwrap_or((false, HitZones::default(), None));

            if hit_contains(hit_zones.menu, x).is_some() {
                cycle_palette(hwnd);
                return 0;
            }
            if hit_contains(hit_zones.cli, x).is_some() {
                crate::dashboard::launch_codex_cli(active_cwd);
                return 0;
            }
            if needs_auth {
                crate::codex::request_login();
                return 0;
            }

            let (section, local_center_x) = if let Some(cx) = hit_contains(hit_zones.quota_5h, x)
                .or_else(|| hit_contains(hit_zones.quota_7d, x))
            {
                (crate::dashboard::PanelSection::Quota, cx)
            } else if let Some(cx) = hit_contains(hit_zones.context, x) {
                (crate::dashboard::PanelSection::Sessions, cx)
            } else if let Some(cx) = hit_contains(hit_zones.speed, x) {
                (crate::dashboard::PanelSection::Models, cx)
            } else if let Some(cx) = hit_contains(hit_zones.tokens, x) {
                (crate::dashboard::PanelSection::Overview, cx)
            } else {
                (crate::dashboard::PanelSection::Overview, x)
            };

            let mut overlay_rect = empty_rect();
            GetWindowRect(hwnd, &mut overlay_rect);
            let dpi = GetDpiForWindow(hwnd).max(96);
            let scale = dpi as f32 / 96.0_f32;
            let anchor_x = overlay_rect.left + local_center_x;
            let anchor_y = overlay_rect.bottom;
            crate::dashboard::toggle_or_switch_panel(section, anchor_x, anchor_y, scale);
            0
        }
        WM_LBUTTONDBLCLK => {
            if let Some(state) = STATE.get().and_then(|state| state.lock().ok())
                && !state.target.is_null()
            {
                SendMessageW(state.target, WM_NCLBUTTONDBLCLK, HTCAPTION as usize, 0);
            }
            0
        }
        WM_RBUTTONUP => {
            cycle_palette(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

fn hide_overlay(state: &mut AppState) {
    crate::hover_card::hide();
    if state.is_visible || state.is_topmost {
        unsafe {
            if state.is_topmost {
                SetWindowPos(
                    state.overlay,
                    HWND_NOTOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
            ShowWindow(state.overlay, SW_HIDE);
        }
        state.is_visible = false;
        state.is_topmost = false;
        state.last_rect = None;
    }
}

fn rects_equal(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

fn visible_target_bounds(target: HWND) -> Option<(RECT, bool)> {
    let mut bounds = empty_rect();
    let got_dwm = unsafe {
        DwmGetWindowAttribute(
            target,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut bounds as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        ) == 0
    } && bounds.right > bounds.left
        && bounds.bottom > bounds.top;
    if !got_dwm && unsafe { GetWindowRect(target, &mut bounds) } == 0 {
        return None;
    }

    let zoomed = unsafe { IsZoomed(target) } != 0;
    if zoomed {
        let monitor = unsafe { MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST) };
        if !monitor.is_null() {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                rcMonitor: empty_rect(),
                rcWork: empty_rect(),
                dwFlags: 0,
            };
            if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
                let work = info.rcWork;
                bounds.left = bounds.left.max(work.left);
                bounds.top = bounds.top.max(work.top);
                bounds.right = bounds.right.min(work.right);
                bounds.bottom = bounds.bottom.min(work.bottom);
            }
        }
    }

    (bounds.right > bounds.left && bounds.bottom > bounds.top).then_some((bounds, zoomed))
}

fn track_codex_window() {
    let Some(state_lock) = STATE.get() else {
        return;
    };
    let mut state = match state_lock.lock() {
        Ok(state) => state,
        Err(_) => return,
    };
    let now = Instant::now();
    let mut needs_repaint = false;
    if now >= state.next_locale_check {
        let locale = AppLocale::detect();
        if locale != state.locale {
            state.locale = locale;
            needs_repaint = true;
        }
        let stale = snapshot_is_stale(&state.snapshot, Local::now().timestamp());
        if stale != state.last_stale {
            state.last_stale = stale;
            needs_repaint = true;
        }
        state.next_locale_check = now + LOCALE_CHECK_INTERVAL;
    }

    let target = find_codex_window();
    if target.is_null() || unsafe { IsIconic(target) } != 0 {
        CODEX_ACTIVE.store(false, Ordering::Relaxed);
        state.target = target;
        hide_overlay(&mut state);
        return;
    }

    let Some((bounds, zoomed)) = visible_target_bounds(target) else {
        CODEX_ACTIVE.store(false, Ordering::Relaxed);
        hide_overlay(&mut state);
        return;
    };

    let dpi = unsafe { GetDpiForWindow(target) }.max(96);
    let scale: f32 = dpi as f32 / 96.0_f32;
    let total_width = bounds.right - bounds.left;
    let top_margin = if zoomed {
        (1.0_f32 * scale).round() as i32
    } else {
        (2.0_f32 * scale).round() as i32
    };
    let height = (34.0_f32 * scale).round() as i32;
    let desired_logical = preferred_bar_width(&state.snapshot, &state.analytics);
    let Some((relative_left, width)) = overlay_layout_width(total_width, scale, desired_logical)
    else {
        CODEX_ACTIVE.store(true, Ordering::Relaxed);
        hide_overlay(&mut state);
        return;
    };
    let left = bounds.left + relative_left;
    let top = bounds.top + top_margin;
    let desired_rect = RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    };

    let target_changed = state.target != target;
    let rect_changed = !state
        .last_rect
        .is_some_and(|prev| rects_equal(prev, desired_rect));
    state.target = target;
    CODEX_ACTIVE.store(true, Ordering::Relaxed);

    let fg = unsafe { GetForegroundWindow() };
    let target_is_foreground = fg == target || fg == state.overlay;

    unsafe {
        if target_is_foreground {
            if !state.is_visible || !state.is_topmost || rect_changed || target_changed {
                SetWindowPos(
                    state.overlay,
                    HWND_TOPMOST,
                    left,
                    top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                state.is_visible = true;
                state.is_topmost = true;
                state.last_rect = Some(desired_rect);
            }
        } else {
            let prev = GetWindow(target, GW_HWNDPREV);
            let already_above_target = prev == state.overlay;
            if state.is_topmost {
                SetWindowPos(
                    state.overlay,
                    HWND_NOTOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
                state.is_topmost = false;
            }
            if !already_above_target {
                let insert_after = if prev.is_null() {
                    HWND_NOTOPMOST
                } else {
                    prev
                };
                SetWindowPos(
                    state.overlay,
                    insert_after,
                    left,
                    top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                state.is_visible = true;
                state.last_rect = Some(desired_rect);
            } else if !state.is_visible || rect_changed || target_changed {
                SetWindowPos(
                    state.overlay,
                    ptr::null_mut(),
                    left,
                    top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                );
                state.is_visible = true;
                state.last_rect = Some(desired_rect);
            }
        }

        if needs_repaint {
            InvalidateRect(state.overlay, ptr::null(), 0);
        }
    }
}

fn preferred_bar_width(snapshot: &UsageSnapshot, analytics: &AnalyticsSummary) -> f32 {
    let has_primary = snapshot.primary.is_some();
    let has_weekly = snapshot.weekly.is_some();
    let has_ctx = analytics.active_context_percent.is_some();
    let has_speed = analytics.recent_tokens_per_sec.is_some();
    let has_tokens = analytics.total.total_tokens > 0;
    if !has_primary && !has_weekly && !has_tokens {
        return 270.0;
    }
    let mut w: f32 = 16.0; // padding
    if has_primary {
        w += 84.0;
    }
    if has_weekly {
        w += 84.0;
    }
    if has_ctx {
        w += 72.0;
    }
    if has_speed {
        w += 102.0;
    }
    if has_tokens {
        w += 96.0;
    }
    w += 66.0; // >_ CLI
    w += 26.0; // vertical dots
    w.clamp(280.0, 590.0)
}

fn overlay_layout_width(total_width: i32, scale: f32, preferred_logical: f32) -> Option<(i32, i32)> {
    let left_reserve = (220.0_f32 * scale).round() as i32;
    let right_reserve = (158.0_f32 * scale).round() as i32;
    let preferred_width = (preferred_logical * scale).round() as i32;
    let available_width = total_width - left_reserve - right_reserve;
    let minimum_width = (170.0_f32 * scale).round() as i32;
    if available_width < minimum_width {
        return None;
    }
    let width = preferred_width.min(available_width);
    let left = total_width - right_reserve - width;
    Some((left, width))
}

#[cfg(test)]
fn overlay_layout(total_width: i32, scale: f32, dual_window: bool) -> Option<(i32, i32)> {
    overlay_layout_width(total_width, scale, if dual_window { 460.0 } else { 220.0 })
}

struct WindowSearch {
    foreground: HWND,
    best_hwnd: HWND,
    best_area: i64,
    best_is_foreground: bool,
}

fn find_codex_window() -> HWND {
    let mut search = WindowSearch {
        foreground: unsafe { GetForegroundWindow() },
        best_hwnd: ptr::null_mut(),
        best_area: 0,
        best_is_foreground: false,
    };
    unsafe {
        EnumWindows(
            Some(enum_windows_callback),
            (&mut search as *mut WindowSearch) as LPARAM,
        );
    }
    search.best_hwnd
}

unsafe extern "system" fn enum_windows_callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return TRUE;
    }
    let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
    let extended_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    let zoomed = IsZoomed(hwnd) != 0;
    if !is_main_window_candidate(style, extended_style)
        && !(zoomed && extended_style & WS_EX_TOOLWINDOW == 0)
    {
        return TRUE;
    }
    let mut cloaked: u32 = 0;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED as u32,
        (&mut cloaked as *mut u32).cast(),
        size_of::<u32>() as u32,
    ) == 0
        && cloaked != 0
    {
        return TRUE;
    }

    let Some(path) = process_path_for_window(hwnd) else {
        return TRUE;
    };
    let normalized = path.to_string_lossy().to_ascii_lowercase();
    if normalized.contains("\\openai.codex_") && normalized.ends_with("\\app\\chatgpt.exe") {
        let mut rect = empty_rect();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return TRUE;
        }
        let w = (rect.right - rect.left) as i64;
        let h = (rect.bottom - rect.top) as i64;
        if w < 300 || h < 200 {
            return TRUE;
        }
        let area = w * h;
        let search = &mut *(lparam as *mut WindowSearch);
        let is_fg = hwnd == search.foreground;
        if (is_fg && !search.best_is_foreground)
            || (is_fg == search.best_is_foreground && area > search.best_area)
        {
            search.best_hwnd = hwnd;
            search.best_area = area;
            search.best_is_foreground = is_fg;
        }
    }
    TRUE
}

fn is_main_window_candidate(style: u32, extended_style: u32) -> bool {
    style & WS_CAPTION != 0 && extended_style & WS_EX_TOOLWINDOW == 0
}

// =========================================================================
// Anti-aliased 32-bit BGRA DIB Drawing Helpers (SVG-grade crispness!)
// =========================================================================

fn blend_pixel(pixels: &mut [u8], w: i32, h: i32, x: i32, y: i32, c: (u8, u8, u8), alpha: f32) {
    if x < 0 || y < 0 || x >= w || y >= h || alpha <= 0.0 {
        return;
    }
    let a = alpha.clamp(0.0, 1.0);
    let idx = ((y * w + x) * 4) as usize;
    if idx + 3 >= pixels.len() {
        return;
    }
    let inv = 1.0 - a;
    pixels[idx] = (pixels[idx] as f32 * inv + c.2 as f32 * a).round() as u8; // B
    pixels[idx + 1] = (pixels[idx + 1] as f32 * inv + c.1 as f32 * a).round() as u8; // G
    pixels[idx + 2] = (pixels[idx + 2] as f32 * inv + c.0 as f32 * a).round() as u8; // R
    pixels[idx + 3] = 255;
}

fn draw_ring_aa(
    pixels: &mut [u8],
    w: i32,
    h: i32,
    cx: f32,
    cy: f32,
    outer_r: f32,
    thickness: f32,
    percent: u8,
    fg: (u8, u8, u8),
    track: (u8, u8, u8),
) {
    let inner_r = (outer_r - thickness).max(0.5);
    let x0 = (cx - outer_r - 1.0).floor() as i32;
    let x1 = (cx + outer_r + 1.0).ceil() as i32;
    let y0 = (cy - outer_r - 1.0).floor() as i32;
    let y1 = (cy + outer_r + 1.0).ceil() as i32;
    let frac = (percent.min(100) as f32) / 100.0;
    let tau = std::f32::consts::TAU;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let mut fg_hits = 0.0_f32;
            let mut track_hits = 0.0_f32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let dx = (px as f32 + (sx as f32 + 0.5) * 0.25) - cx;
                    let dy = (py as f32 + (sy as f32 + 0.5) * 0.25) - cy;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d >= inner_r && d <= outer_r {
                        // Clockwise angle starting from 12 o'clock
                        let mut ang = dx.atan2(-dy);
                        if ang < 0.0 {
                            ang += tau;
                        }
                        if ang / tau <= frac {
                            fg_hits += 1.0;
                        } else {
                            track_hits += 1.0;
                        }
                    }
                }
            }
            if track_hits > 0.0 {
                blend_pixel(pixels, w, h, px, py, track, track_hits / 16.0);
            }
            if fg_hits > 0.0 {
                blend_pixel(pixels, w, h, px, py, fg, fg_hits / 16.0);
            }
        }
    }
}

fn draw_filled_rect_aa(
    pixels: &mut [u8],
    w: i32,
    h: i32,
    x: f32,
    y: f32,
    rw: f32,
    rh: f32,
    c: (u8, u8, u8),
    alpha: f32,
) {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = (x + rw).ceil() as i32;
    let y1 = (y + rh).ceil() as i32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let ox = ((px + 1) as f32).min(x + rw) - (px as f32).max(x);
            let oy = ((py + 1) as f32).min(y + rh) - (py as f32).max(y);
            if ox > 0.0 && oy > 0.0 {
                blend_pixel(pixels, w, h, px, py, c, ox * oy * alpha);
            }
        }
    }
}

fn draw_bars_icon(pixels: &mut [u8], w: i32, h: i32, x: f32, cy: f32, scale: f32, accent: (u8, u8, u8)) {
    let bw = (2.6 * scale).max(2.0);
    let gap = (2.2 * scale).max(1.8);
    let bottom = cy + 7.0 * scale;
    let h1 = 6.5 * scale;
    let h2 = 14.0 * scale;
    let h3 = 9.5 * scale;
    draw_filled_rect_aa(pixels, w, h, x, bottom - h1, bw, h1, accent, 0.78);
    draw_filled_rect_aa(pixels, w, h, x + bw + gap, bottom - h2, bw, h2, accent, 1.0);
    draw_filled_rect_aa(pixels, w, h, x + (bw + gap) * 2.0, bottom - h3, bw, h3, accent, 0.9);
}

fn point_in_poly(px: f32, py: f32, poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let intersect = ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn draw_lightning_aa(pixels: &mut [u8], w: i32, h: i32, x: f32, cy: f32, scale: f32) {
    let s = 15.0 * scale;
    let top = cy - s * 0.5;
    let pts: [(f32, f32); 6] = [
        (x + 0.56 * s, top + 0.04 * s),
        (x + 0.14 * s, top + 0.56 * s),
        (x + 0.46 * s, top + 0.56 * s),
        (x + 0.36 * s, top + 0.96 * s),
        (x + 0.84 * s, top + 0.42 * s),
        (x + 0.52 * s, top + 0.42 * s),
    ];
    let x0 = x.floor() as i32;
    let x1 = (x + s).ceil() as i32;
    let y0 = top.floor() as i32;
    let y1 = (top + s).ceil() as i32;
    for py in y0..=y1 {
        let t = ((py as f32 - top) / s).clamp(0.0, 1.0);
        // Warm amber -> orange-coral gradient like Antigravity's lightning bolt
        let color = (
            (251.0 * (1.0 - t) + 239.0 * t) as u8,
            (191.0 * (1.0 - t) + 92.0 * t) as u8,
            (36.0 * (1.0 - t) + 68.0 * t) as u8,
        );
        for px in x0..=x1 {
            let mut hits = 0.0_f32;
            for sy in 0..4 {
                for sx in 0..4 {
                    if point_in_poly(
                        px as f32 + (sx as f32 + 0.5) * 0.25,
                        py as f32 + (sy as f32 + 0.5) * 0.25,
                        &pts,
                    ) {
                        hits += 1.0;
                    }
                }
            }
            if hits > 0.0 {
                blend_pixel(pixels, w, h, px, py, color, hits / 16.0);
            }
        }
    }
}

fn draw_vertical_dots_aa(pixels: &mut [u8], w: i32, h: i32, cx: f32, cy: f32, scale: f32, c: (u8, u8, u8)) {
    let r = (1.6 * scale).max(1.2);
    let step = 5.0 * scale;
    for offset in [-step, 0.0, step] {
        let dy_c = cy + offset;
        let x0 = (cx - r - 1.0).floor() as i32;
        let x1 = (cx + r + 1.0).ceil() as i32;
        let y0 = (dy_c - r - 1.0).floor() as i32;
        let y1 = (dy_c + r + 1.0).ceil() as i32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let mut hits = 0.0_f32;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let dx = (px as f32 + (sx as f32 + 0.5) * 0.25) - cx;
                        let dy = (py as f32 + (sy as f32 + 0.5) * 0.25) - dy_c;
                        if dx * dx + dy * dy <= r * r {
                            hits += 1.0;
                        }
                    }
                }
                if hits > 0.0 {
                    blend_pixel(pixels, w, h, px, py, c, hits / 16.0);
                }
            }
        }
    }
}

unsafe fn make_font(height: i32, weight: i32, face_name: &str) -> *mut c_void {
    let face = wide(face_name);
    CreateFontW(
        height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET.into(),
        OUT_DEFAULT_PRECIS.into(),
        0,
        0,
        (DEFAULT_PITCH | FF_DONTCARE).into(),
        face.as_ptr(),
    )
}

unsafe fn measure_text_width(dc: *mut c_void, text: &str) -> i32 {
    let wtext = wide(text);
    let mut r = empty_rect();
    DrawTextW(dc, wtext.as_ptr(), -1, &mut r, DT_CALCRECT | DT_SINGLELINE);
    (r.right - r.left).max(1)
}

unsafe fn draw_text_left(dc: *mut c_void, text: &str, x: i32, y: i32, w: i32, h: i32, color: COLORREF) {
    let wtext = wide(text);
    let mut r = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    SetTextColor(dc, color);
    DrawTextW(dc, wtext.as_ptr(), -1, &mut r, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let screen_dc = BeginPaint(hwnd, &mut ps);
    if screen_dc.is_null() {
        return;
    }
    let mut client = empty_rect();
    GetClientRect(hwnd, &mut client);
    let width = (client.right - client.left).max(1);
    let height = (client.bottom - client.top).max(1);
    let dpi = GetDpiForWindow(hwnd).max(96);
    let scale: f32 = dpi as f32 / 96.0_f32;

    let (snapshot, analytics, accent, locale) = STATE
        .get()
        .and_then(|state| state.lock().ok())
        .map(|state| {
            (
                state.snapshot.clone(),
                state.analytics.clone(),
                PALETTES[state.palette_index].accent,
                state.locale,
            )
        })
        .unwrap_or((
            UsageSnapshot::default(),
            AnalyticsSummary::default(),
            PALETTES[0].accent,
            AppLocale::TraditionalChinese,
        ));

    let mem_dc = CreateCompatibleDC(screen_dc);
    if mem_dc.is_null() {
        EndPaint(hwnd, &mut ps);
        return;
    }

    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = width;
    bmi.bmiHeader.biHeight = -height; // top-down DIB
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits_ptr: *mut c_void = ptr::null_mut();
    let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, ptr::null_mut(), 0);
    if dib.is_null() || bits_ptr.is_null() {
        DeleteDC(mem_dc);
        EndPaint(hwnd, &mut ps);
        return;
    }
    let old_bmp = SelectObject(mem_dc, dib as HGDIOBJ);
    let pixel_len = (width * height * 4) as usize;
    let pixels = slice::from_raw_parts_mut(bits_ptr as *mut u8, pixel_len);

    // Fill background with Codex dark titlebar #181818
    for px in pixels.chunks_exact_mut(4) {
        px[0] = BG_B;
        px[1] = BG_G;
        px[2] = BG_R;
        px[3] = 255;
    }

    let cy = height as f32 * 0.5;
    let ring_r = 8.2 * scale;
    let ring_thick = (2.4 * scale).max(1.8);
    let track_rgb = (64, 68, 78);

    let mut hit_zones = HitZones::default();
    let menu_w = (24.0 * scale).round() as i32;
    let menu_left = width - menu_w;
    hit_zones.menu = Some((menu_left, width));

    // Draw right-edge vertical 3-dots menu icon
    draw_vertical_dots_aa(
        pixels,
        width,
        height,
        menu_left as f32 + menu_w as f32 * 0.5,
        cy,
        scale,
        (160, 165, 178),
    );

    let font_face = match locale {
        AppLocale::TraditionalChinese => "Microsoft JhengHei UI",
        AppLocale::Chinese => "Microsoft YaHei UI",
        AppLocale::English => "Segoe UI",
    };
    let main_font = make_font(-((15.5 * scale).round() as i32), FW_SEMIBOLD as i32, "Segoe UI");
    let sub_font = make_font(-((11.5 * scale).round() as i32), FW_MEDIUM as i32, "Segoe UI");
    let label_font = make_font(-((15.0 * scale).round() as i32), FW_NORMAL as i32, font_face);
    let prev_font = SelectObject(mem_dc, main_font as HGDIOBJ);
    SetBkMode(mem_dc, TRANSPARENT as i32);

    let is_auth_block = matches!(
        snapshot.status,
        Some(UsageStatus::AuthenticationRequired | UsageStatus::Authenticating)
    );
    let has_any_metric =
        snapshot.primary.is_some() || snapshot.weekly.is_some() || analytics.total.total_tokens > 0;

    if is_auth_block || (!has_any_metric && snapshot.status.is_some()) {
        SelectObject(mem_dc, label_font as HGDIOBJ);
        let st = snapshot.status.unwrap_or(UsageStatus::Connecting);
        let msg = wide(locale.status_text(st));
        let mut r = RECT {
            left: (6.0 * scale) as i32,
            top: 0,
            right: menu_left,
            bottom: height,
        };
        SetTextColor(mem_dc, rgb(196, 181, 253));
        DrawTextW(mem_dc, msg.as_ptr(), -1, &mut r, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
    } else {
        // Right-to-left packing of crisp chips using exact GDI text widths (never clipped!)
        let mut right_cursor = menu_left - (4.0 * scale).round() as i32;
        let gap = (12.0 * scale).round() as i32;
        let pad_x = (3.0 * scale).round() as i32;

        // 1. >_ CLI button (if room)
        SelectObject(mem_dc, main_font as HGDIOBJ);
        let prompt_w = measure_text_width(mem_dc, ">_") + (4.0 * scale).round() as i32;
        SelectObject(mem_dc, label_font as HGDIOBJ);
        let cli_lbl_w = measure_text_width(mem_dc, "CLI") + pad_x;
        let cli_w = prompt_w + cli_lbl_w + (2.0 * scale).round() as i32;
        if right_cursor - cli_w > (165.0 * scale).round() as i32 {
            let cli_l = right_cursor - cli_w;
            hit_zones.cli = Some((cli_l, right_cursor));
            GdiFlush();
            SelectObject(mem_dc, main_font as HGDIOBJ);
            draw_text_left(mem_dc, ">_", cli_l + (2.0 * scale) as i32, 0, prompt_w, height, rgb(accent.0, accent.1, accent.2));
            SelectObject(mem_dc, label_font as HGDIOBJ);
            draw_text_left(mem_dc, "CLI", cli_l + (2.0 * scale) as i32 + prompt_w, 0, cli_lbl_w, height, rgb(175, 180, 192));
            right_cursor = cli_l - gap;
        }

        // 2. Total Token pill (📊 601.5M)
        if analytics.total.total_tokens > 0 {
            let tok_str = format_compact_tokens(analytics.total.total_tokens);
            let icon_w = (18.0 * scale).round() as i32;
            SelectObject(mem_dc, main_font as HGDIOBJ);
            let text_w = measure_text_width(mem_dc, &tok_str) + pad_x;
            let chip_w = icon_w + text_w;
            if right_cursor - chip_w >= (4.0 * scale) as i32 {
                let chip_l = right_cursor - chip_w;
                hit_zones.tokens = Some((chip_l, right_cursor));
                draw_bars_icon(pixels, width, height, chip_l as f32 + 2.0 * scale, cy, scale, accent);
                GdiFlush();
                SelectObject(mem_dc, main_font as HGDIOBJ);
                draw_text_left(mem_dc, &tok_str, chip_l + icon_w, 0, text_w, height, rgb(232, 234, 240));
                right_cursor = chip_l - gap;
            }
        }

        // 3. Speed (⚡ 136 tok/s)
        if let Some(tps) = analytics.recent_tokens_per_sec {
            let spd_str = format!("{} tok/s", tps.round() as u32);
            let icon_w = (18.0 * scale).round() as i32;
            SelectObject(mem_dc, label_font as HGDIOBJ);
            let text_w = measure_text_width(mem_dc, &spd_str) + pad_x;
            let chip_w = icon_w + text_w;
            if right_cursor - chip_w >= (140.0 * scale) as i32 {
                let chip_l = right_cursor - chip_w;
                hit_zones.speed = Some((chip_l, right_cursor));
                draw_lightning_aa(pixels, width, height, chip_l as f32, cy, scale);
                GdiFlush();
                SelectObject(mem_dc, label_font as HGDIOBJ);
                draw_text_left(mem_dc, &spd_str, chip_l + icon_w, 0, text_w, height, rgb(186, 190, 200));
                right_cursor = chip_l - gap;
            }
        }

        // 4. Active Context Window Ring (◐ 33%)
        if let Some(ctx_pct) = analytics.active_context_percent {
            let pct_str = format!("{ctx_pct}%");
            let ring_box = (22.0 * scale).round() as i32;
            SelectObject(mem_dc, main_font as HGDIOBJ);
            let text_w = measure_text_width(mem_dc, &pct_str) + pad_x;
            let chip_w = ring_box + text_w;
            if right_cursor - chip_w >= (72.0 * scale) as i32 {
                let chip_l = right_cursor - chip_w;
                hit_zones.context = Some((chip_l, right_cursor));
                let ring_color = if ctx_pct >= 90 {
                    (248, 113, 113)
                } else if ctx_pct >= 75 {
                    (251, 191, 36)
                } else {
                    (229, 231, 235)
                };
                draw_ring_aa(
                    pixels,
                    width,
                    height,
                    chip_l as f32 + ring_r + 1.0,
                    cy,
                    ring_r,
                    ring_thick,
                    ctx_pct,
                    ring_color,
                    track_rgb,
                );
                GdiFlush();
                SelectObject(mem_dc, main_font as HGDIOBJ);
                draw_text_left(mem_dc, &pct_str, chip_l + ring_box, 0, text_w, height, rgb(235, 237, 242));
                right_cursor = chip_l - gap;
            }
        }

        // 5. Weekly Quota Ring (🟢 69% 7d)
        let is_stale = snapshot_is_stale(&snapshot, Local::now().timestamp());
        let sup_gap = (2.0 * scale).round() as i32;
        if let Some(weekly) = snapshot.weekly.as_ref() {
            let pct_str = format!("{}%", weekly.remaining_percent);
            let sup_str = "7d";
            let ring_box = (22.0 * scale).round() as i32;
            SelectObject(mem_dc, main_font as HGDIOBJ);
            let pct_w = measure_text_width(mem_dc, &pct_str) + pad_x;
            SelectObject(mem_dc, sub_font as HGDIOBJ);
            let sup_w = measure_text_width(mem_dc, sup_str) + pad_x;
            let chip_w = ring_box + pct_w + sup_gap + sup_w;
            if right_cursor - chip_w >= (2.0 * scale) as i32 {
                let chip_l = right_cursor - chip_w;
                hit_zones.quota_7d = Some((chip_l, right_cursor));
                let ring_c = if is_stale {
                    (130, 134, 144)
                } else {
                    quota_ring_rgb(weekly.remaining_percent)
                };
                draw_ring_aa(
                    pixels,
                    width,
                    height,
                    chip_l as f32 + ring_r + 1.0,
                    cy,
                    ring_r,
                    ring_thick,
                    weekly.remaining_percent,
                    ring_c,
                    track_rgb,
                );
                GdiFlush();
                SelectObject(mem_dc, main_font as HGDIOBJ);
                draw_text_left(mem_dc, &pct_str, chip_l + ring_box, 0, pct_w, height, rgb(236, 238, 244));
                SelectObject(mem_dc, sub_font as HGDIOBJ);
                draw_text_left(
                    mem_dc,
                    sup_str,
                    chip_l + ring_box + pct_w + sup_gap,
                    -((5.0 * scale).round() as i32),
                    sup_w,
                    height,
                    rgb(142, 148, 162),
                );
                right_cursor = chip_l - gap;
            }
        }

        // 6. Primary (5h) Quota Ring (🟢 0% 5h)
        if let Some(primary) = snapshot.primary.as_ref() {
            let pct_str = format!("{}%", primary.remaining_percent);
            let hrs = (primary.duration_minutes / 60).max(1);
            let sup_str = format!("{hrs}h");
            let ring_box = (22.0 * scale).round() as i32;
            SelectObject(mem_dc, main_font as HGDIOBJ);
            let pct_w = measure_text_width(mem_dc, &pct_str) + pad_x;
            SelectObject(mem_dc, sub_font as HGDIOBJ);
            let sup_w = measure_text_width(mem_dc, &sup_str) + pad_x;
            let chip_w = ring_box + pct_w + sup_gap + sup_w;
            if right_cursor - chip_w >= 0 {
                let chip_l = right_cursor - chip_w;
                hit_zones.quota_5h = Some((chip_l, right_cursor));
                let ring_c = if is_stale {
                    (130, 134, 144)
                } else {
                    quota_ring_rgb(primary.remaining_percent)
                };
                draw_ring_aa(
                    pixels,
                    width,
                    height,
                    chip_l as f32 + ring_r + 1.0,
                    cy,
                    ring_r,
                    ring_thick,
                    primary.remaining_percent,
                    ring_c,
                    track_rgb,
                );
                GdiFlush();
                SelectObject(mem_dc, main_font as HGDIOBJ);
                draw_text_left(mem_dc, &pct_str, chip_l + ring_box, 0, pct_w, height, rgb(236, 238, 244));
                SelectObject(mem_dc, sub_font as HGDIOBJ);
                draw_text_left(
                    mem_dc,
                    &sup_str,
                    chip_l + ring_box + pct_w + sup_gap,
                    -((5.0 * scale).round() as i32),
                    sup_w,
                    height,
                    rgb(142, 148, 162),
                );
            }
        }
    }

    if let Some(state_lock) = STATE.get()
        && let Ok(mut st) = state_lock.lock()
    {
        st.hit_zones = hit_zones;
    }

    SelectObject(mem_dc, prev_font);
    DeleteObject(main_font as HGDIOBJ);
    DeleteObject(sub_font as HGDIOBJ);
    DeleteObject(label_font as HGDIOBJ);

    GdiFlush();
    BitBlt(screen_dc, 0, 0, width, height, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(dib as HGDIOBJ);
    DeleteDC(mem_dc);
    EndPaint(hwnd, &ps);
}

fn quota_ring_rgb(remaining_percent: u8) -> (u8, u8, u8) {
    match remaining_percent {
        0..=10 => (248, 113, 113), // red
        11..=20 => (251, 191, 36), // amber
        _ => (52, 211, 153),       // emerald green (like Antigravity!)
    }
}

#[cfg(test)]
fn quota_color(remaining_percent: u8, accent: COLORREF) -> COLORREF {
    match remaining_percent {
        0..=10 => rgb(239, 83, 94),
        11..=20 => rgb(235, 178, 54),
        _ => accent,
    }
}

fn snapshot_is_stale(snapshot: &UsageSnapshot, now_timestamp: i64) -> bool {
    snapshot
        .sampled_at
        .as_ref()
        .is_some_and(|sampled_at| now_timestamp - sampled_at.timestamp() >= STALE_AFTER_SECONDS)
}

const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    red as u32 | ((green as u32) << 8) | ((blue as u32) << 16)
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

const fn empty_rect() -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    }
}

pub(crate) fn codex_is_active() -> bool {
    CODEX_ACTIVE.load(Ordering::Relaxed)
}

pub(crate) fn current_snapshot() -> UsageSnapshot {
    STATE
        .get()
        .and_then(|s| s.lock().ok())
        .map(|s| s.snapshot.clone())
        .unwrap_or_default()
}

pub(crate) fn update_analytics(summary: AnalyticsSummary) {
    let Some(state) = STATE.get() else { return };
    let hwnd = match state.lock() {
        Ok(mut state) => {
            state.analytics = summary;
            state.overlay
        }
        Err(_) => return,
    };
    unsafe {
        InvalidateRect(hwnd, ptr::null(), 0);
    }
}

pub(crate) fn update_snapshot(snapshot: UsageSnapshot) {
    let Some(state) = STATE.get() else { return };
    let hwnd = match state.lock() {
        Ok(mut state) => {
            state.snapshot = snapshot;
            state.overlay
        }
        Err(_) => return,
    };
    unsafe {
        InvalidateRect(hwnd, ptr::null(), 0);
    }
}

pub(crate) fn mark_usage_connecting() {
    mark_usage_status(UsageStatus::Connecting);
}

pub(crate) fn mark_usage_retrying() {
    mark_usage_status(UsageStatus::Retrying);
}

pub(crate) fn mark_usage_authentication_required() {
    mark_usage_status(UsageStatus::AuthenticationRequired);
}

pub(crate) fn mark_usage_authorizing() {
    mark_usage_status(UsageStatus::Authenticating);
}

fn mark_usage_status(status: UsageStatus) {
    let Some(state) = STATE.get() else { return };
    let hwnd = match state.lock() {
        Ok(mut state) => {
            if matches!(
                status,
                UsageStatus::AuthenticationRequired | UsageStatus::Authenticating
            ) {
                state.snapshot = UsageSnapshot {
                    primary: None,
                    weekly: None,
                    status: Some(status),
                    sampled_at: None,
                };
            } else if state.snapshot.primary.is_none() && state.snapshot.weekly.is_none() {
                state.snapshot = match status {
                    UsageStatus::Connecting => UsageSnapshot::connecting(),
                    UsageStatus::Retrying | UsageStatus::Stale => UsageSnapshot::retrying(),
                    UsageStatus::AuthenticationRequired | UsageStatus::Authenticating => {
                        unreachable!()
                    }
                };
            } else {
                state.snapshot.status = Some(status);
            }
            state.overlay
        }
        Err(_) => return,
    };
    unsafe {
        InvalidateRect(hwnd, ptr::null(), 0);
    }
}

pub(crate) fn current_accent_rgb() -> (u8, u8, u8) {
    STATE
        .get()
        .and_then(|s| s.lock().ok())
        .map(|s| PALETTES[s.palette_index].accent)
        .unwrap_or(PALETTES[0].accent)
}

pub(crate) fn current_palette_name() -> &'static str {
    let idx = STATE
        .get()
        .and_then(|s| s.lock().ok())
        .map(|s| s.palette_index)
        .unwrap_or(0);
    match idx {
        0 => "紫",
        1 => "藍",
        _ => "綠",
    }
}

pub(crate) fn cycle_palette_from_external() {
    let hwnd = STATE
        .get()
        .and_then(|s| s.lock().ok())
        .map(|s| s.overlay);
    if let Some(h) = hwnd {
        cycle_palette(h);
    }
}

fn cycle_palette(hwnd: HWND) {
    let Some(state) = STATE.get() else { return };
    let palette_index = match state.lock() {
        Ok(mut state) => {
            state.palette_index = (state.palette_index + 1) % PALETTES.len();
            state.palette_index
        }
        Err(_) => return,
    };
    crate::settings::Settings { palette_index }.save();
    unsafe {
        InvalidateRect(hwnd, ptr::null(), 0);
    }
}

pub(crate) fn codex_desktop_cli_source() -> Option<PathBuf> {
    let target = STATE.get()?.lock().ok()?.target;
    if target.is_null() {
        return None;
    }
    let app_executable = unsafe { process_path_for_window(target) }?;
    let app_directory = app_executable.parent()?;
    let source = app_directory.join("resources").join("codex.exe");
    source.is_file().then_some(source)
}

unsafe fn process_path_for_window(hwnd: HWND) -> Option<PathBuf> {
    let mut process_id = 0;
    GetWindowThreadProcessId(hwnd, &mut process_id);
    if process_id == 0 {
        return None;
    }
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id);
    if process.is_null() {
        return None;
    }
    let mut buffer = [0_u16; 1024];
    let mut length = buffer.len() as u32;
    let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length);
    CloseHandle(process);
    (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_layout_is_right_aligned_and_preserves_menu_space() {
        let (left, width) = overlay_layout(1_200, 1.0, false).expect("layout");
        assert_eq!(width, 220);
        assert_eq!(left, 822);
        assert_eq!(1_200 - left - width, 158);
        assert!(left >= 220);
    }

    #[test]
    fn compact_layout_scales_with_dpi() {
        let (left, width) = overlay_layout(1_800, 1.5, false).expect("layout");
        assert_eq!(width, 330);
        assert_eq!(1_800 - left - width, 237);
    }

    #[test]
    fn dual_window_layout_has_room_for_both_reset_labels() {
        let (left, width) = overlay_layout(1_200, 1.0, true).expect("layout");
        assert_eq!(width, 460);
        assert_eq!(1_200 - left - width, 158);
        assert!(left >= 220);
    }

    #[test]
    fn compact_layout_hides_instead_of_covering_menus() {
        assert_eq!(overlay_layout(500, 1.0, false), None);
    }

    #[test]
    fn codex_main_window_is_an_attachment_candidate() {
        assert!(is_main_window_candidate(WS_CAPTION, 0));
    }

    #[test]
    fn codex_pet_tool_window_is_not_an_attachment_candidate() {
        assert!(!is_main_window_candidate(WS_CAPTION, WS_EX_TOOLWINDOW));
        assert!(!is_main_window_candidate(WS_POPUP, WS_EX_TOOLWINDOW));
    }

    #[test]
    fn quota_color_warns_only_when_remaining_is_low() {
        let accent = rgb(95, 145, 255);
        assert_eq!(quota_color(21, accent), accent);
        assert_eq!(quota_color(20, accent), rgb(235, 178, 54));
        assert_eq!(quota_color(10, accent), rgb(239, 83, 94));
    }

    #[test]
    fn quota_becomes_stale_after_two_minutes() {
        let mut snapshot = UsageSnapshot::connecting();
        snapshot.sampled_at = Some(Local::now());
        let sampled_at = snapshot.sampled_at.as_ref().unwrap().timestamp();
        assert!(!snapshot_is_stale(&snapshot, sampled_at + 119));
        assert!(snapshot_is_stale(&snapshot, sampled_at + 120));
    }
}
