#![allow(unsafe_op_in_unsafe_fn)]

use std::{
    env,
    io::{Read, Write},
    mem::size_of,
    net::{TcpListener, TcpStream},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use windows_sys::Win32::{
    Foundation::{BOOL, HWND, LPARAM, POINT, RECT, TRUE},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowTextW, HWND_TOPMOST, IsWindow, IsWindowVisible,
        PostMessageW, SW_HIDE, SWP_HIDEWINDOW, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
        ShowWindow, WM_CLOSE,
    },
};

use crate::model::{AnalyticsSummary, UsageSnapshot};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DASHBOARD_HTML: &str = include_str!("dashboard.html");
const DASHBOARD_TITLE_PREFIX: &str = "Codex 本機已記錄用量";

static SERVER_PORT: OnceLock<u16> = OnceLock::new();
static PANEL_CTRL: OnceLock<Mutex<PanelController>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelSection {
    Quota,
    Sessions,
    Models,
    Overview,
}

impl PanelSection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Quota => "quota",
            Self::Sessions => "sessions",
            Self::Models => "models",
            Self::Overview => "overview",
        }
    }

    fn preferred_size(self) -> (i32, i32) {
        match self {
            Self::Quota => (680, 520),
            Self::Models => (900, 640),
            Self::Sessions => (940, 720),
            Self::Overview => (980, 860),
        }
    }
}

#[derive(Default)]
struct PanelController {
    hwnd: Option<isize>,
    section: Option<PanelSection>,
    visible: bool,
    seq: u64,
    anchor_rect: Option<RECT>,
    opened_at: Option<Instant>,
    had_focus: bool,
    launching_until: Option<Instant>,
    pending_reposition: bool,
}

fn ctrl() -> &'static Mutex<PanelController> {
    PANEL_CTRL.get_or_init(|| Mutex::new(PanelController::default()))
}

#[derive(Serialize)]
struct DashboardPayload {
    quota: UsageSnapshot,
    analytics: AnalyticsSummary,
}

#[derive(Serialize)]
struct UiStatePayload {
    seq: u64,
    section: &'static str,
}

pub fn ensure_server_started() -> Option<u16> {
    if let Some(&port) = SERVER_PORT.get() {
        return Some(port);
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let _ = SERVER_PORT.set(port);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || handle_client(stream));
        }
    });
    Some(port)
}

fn handle_client(mut stream: TcpStream) {
    let mut buf = [0u8; 4096];
    let Ok(n) = stream.read(&mut buf) else {
        return;
    };
    if n == 0 {
        return;
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let first_line = req.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or("/");

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            write_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                DASHBOARD_HTML.as_bytes(),
            );
        }
        ("GET", "/api/stats") => {
            let payload = DashboardPayload {
                quota: crate::native::current_snapshot(),
                analytics: crate::analytics::current_summary(),
            };
            if let Ok(json) = serde_json::to_vec(&payload) {
                write_response(
                    &mut stream,
                    "200 OK",
                    "application/json; charset=utf-8",
                    &json,
                );
            } else {
                write_response(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    b"serialize error",
                );
            }
        }
        ("GET", "/api/ui-state") => {
            let payload = ctrl()
                .lock()
                .map(|g| UiStatePayload {
                    seq: g.seq,
                    section: g.section.unwrap_or(PanelSection::Overview).as_str(),
                })
                .unwrap_or(UiStatePayload {
                    seq: 0,
                    section: "overview",
                });
            if let Ok(json) = serde_json::to_vec(&payload) {
                write_response(
                    &mut stream,
                    "200 OK",
                    "application/json; charset=utf-8",
                    &json,
                );
            }
        }
        ("POST", "/api/refresh") => {
            let analytics = crate::analytics::refresh_now();
            crate::native::update_analytics(analytics.clone());
            let payload = DashboardPayload {
                quota: crate::native::current_snapshot(),
                analytics,
            };
            if let Ok(json) = serde_json::to_vec(&payload) {
                write_response(
                    &mut stream,
                    "200 OK",
                    "application/json; charset=utf-8",
                    &json,
                );
            } else {
                write_response(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    b"serialize error",
                );
            }
        }
        ("POST", "/api/close") => {
            hide_dashboard();
            write_response(&mut stream, "200 OK", "application/json", b"{\"ok\":true}");
        }
        _ => {
            write_response(&mut stream, "404 Not Found", "text/plain", b"Not Found");
        }
    }
}

fn write_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

unsafe extern "system" fn find_dashboard_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let mut buf = [0u16; 256];
    let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if len > 0 {
        let title = String::from_utf16_lossy(&buf[..len as usize]);
        if title.starts_with(DASHBOARD_TITLE_PREFIX) {
            let list = &mut *(lparam as *mut Vec<isize>);
            list.push(hwnd as isize);
        }
    }
    TRUE
}

fn find_all_dashboard_windows() -> Vec<HWND> {
    let mut found: Vec<isize> = Vec::new();
    unsafe {
        EnumWindows(
            Some(find_dashboard_cb),
            (&mut found as *mut Vec<isize>) as LPARAM,
        );
    }
    found.into_iter().map(|h| h as HWND).collect()
}

fn compute_popover_rect(anchor_x: i32, anchor_y: i32, section: PanelSection, scale: f32) -> RECT {
    let (base_w, base_h) = section.preferred_size();
    let w = (base_w as f32 * scale.clamp(1.0, 1.35)).round() as i32;
    let h = (base_h as f32 * scale.clamp(1.0, 1.35)).round() as i32;

    let pt = POINT {
        x: anchor_x,
        y: anchor_y,
    };
    let monitor = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut work = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    if !monitor.is_null() {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            rcMonitor: work,
            rcWork: work,
            dwFlags: 0,
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            work = info.rcWork;
        }
    }

    let max_w = (work.right - work.left - 16).max(460);
    let max_h = (work.bottom - anchor_y - 12).max(420);
    let final_w = w.min(max_w);
    let final_h = h.min(max_h);

    let mut left = anchor_x - final_w / 2;
    if left + final_w > work.right - 8 {
        left = work.right - final_w - 8;
    }
    if left < work.left + 8 {
        left = work.left + 8;
    }
    let top = (anchor_y + 4).clamp(work.top + 8, (work.bottom - final_h - 8).max(work.top + 8));

    RECT {
        left,
        top,
        right: left + final_w,
        bottom: top + final_h,
    }
}

fn app_profile_dir() -> Option<PathBuf> {
    let local = env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(local)
            .join("ConfigCrate")
            .join("CodexTitlebarMeter")
            .join("dashboard-clean"),
    )
}

pub fn toggle_or_switch_panel(section: PanelSection, anchor_x: i32, anchor_y: i32, scale: f32) {
    let Some(port) = ensure_server_started() else {
        return;
    };
    let desired_rect = compute_popover_rect(anchor_x, anchor_y, section, scale);
    let existing = find_all_dashboard_windows();

    let Ok(mut g) = ctrl().lock() else {
        return;
    };

    // Clean up any stray extra windows beyond the single instance
    if existing.len() > 1 {
        for &extra in &existing[1..] {
            unsafe {
                PostMessageW(extra, WM_CLOSE, 0, 0);
            }
        }
    }

    let cached_hwnd = g
        .hwnd
        .map(|h| h as HWND)
        .filter(|&h| unsafe { IsWindow(h) != 0 })
        .or_else(|| existing.first().copied());

    if let Some(hwnd) = cached_hwnd {
        let currently_visible = g.visible && unsafe { IsWindowVisible(hwnd) != 0 };
        // Same button clicked while visible -> hide instantly (keep warm for instant reopen!)
        if currently_visible && g.section == Some(section) {
            unsafe {
                ShowWindow(hwnd, SW_HIDE);
            }
            g.visible = false;
            g.had_focus = false;
            g.opened_at = None;
            return;
        }

        // Hidden or different button -> move cleanly into exact position BEFORE showing (zero flash!)
        g.hwnd = Some(hwnd as isize);
        g.section = Some(section);
        g.visible = true;
        g.seq = g.seq.wrapping_add(1);
        g.anchor_rect = Some(desired_rect);
        g.opened_at = Some(Instant::now());
        g.had_focus = false;
        g.pending_reposition = false;
        unsafe {
            if !currently_visible {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    desired_rect.left,
                    desired_rect.top,
                    desired_rect.right - desired_rect.left,
                    desired_rect.bottom - desired_rect.top,
                    SWP_HIDEWINDOW,
                );
            }
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                desired_rect.left,
                desired_rect.top,
                desired_rect.right - desired_rect.left,
                desired_rect.bottom - desired_rect.top,
                SWP_SHOWWINDOW,
            );
            SetForegroundWindow(hwnd);
        }
        return;
    }

    // Prevent rapid double-click spawning two browsers while first is still launching
    if let Some(until) = g.launching_until
        && Instant::now() < until
    {
        g.section = Some(section);
        g.seq = g.seq.wrapping_add(1);
        g.anchor_rect = Some(desired_rect);
        g.pending_reposition = true;
        return;
    }

    g.hwnd = None;
    g.section = Some(section);
    g.visible = true;
    g.seq = g.seq.wrapping_add(1);
    g.anchor_rect = Some(desired_rect);
    g.opened_at = Some(Instant::now());
    g.had_focus = false;
    g.launching_until = Some(Instant::now() + Duration::from_millis(1800));
    g.pending_reposition = true;

    let url = format!("http://127.0.0.1:{port}/?section={}", section.as_str());
    // Edge/Chrome --window-position / --window-size use DIP (logical pixels), not physical pixels
    let dip_x = (desired_rect.left as f32 / scale.max(1.0)).round() as i32;
    let dip_y = (desired_rect.top as f32 / scale.max(1.0)).round() as i32;
    let dip_w = ((desired_rect.right - desired_rect.left) as f32 / scale.max(1.0)).round() as i32;
    let dip_h = ((desired_rect.bottom - desired_rect.top) as f32 / scale.max(1.0)).round() as i32;
    let profile = app_profile_dir();
    drop(g);

    thread::spawn(move || {
        if let Some(browser) = find_chromium_browser() {
            let mut cmd = Command::new(browser);
            if let Some(dir) = profile {
                cmd.arg(format!("--user-data-dir={}", dir.display()));
            }
            cmd.arg(format!("--app={url}"))
                .arg("--bwsi")
                .arg("--disable-extensions")
                .arg("--disable-sync")
                .arg("--no-first-run")
                .arg("--no-default-browser-check")
                .arg("--disable-features=msImplicitSignIn,msEdgeFRE,msAccountConsistency")
                .arg(format!("--window-position={dip_x},{dip_y}"))
                .arg(format!("--window-size={dip_w},{dip_h}"));
            let _ = cmd.spawn();
        } else {
            let _ = Command::new("cmd")
                .args(["/C", "start", "", &url])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
    });
}

/// Called periodically (~100ms) from the main Win32 timer:
/// 1. Snaps newly-opened dashboard window directly under the clicked chip & closes duplicates.
/// 2. Auto-hides the dashboard the moment the user clicks outside it (back to Codex or another app).
pub fn poll_panel_lifecycle(overlay_hwnd: HWND) {
    let Ok(mut g) = ctrl().lock() else {
        return;
    };
    if !g.visible && g.launching_until.is_none() {
        return;
    }

    let existing = find_all_dashboard_windows();
    if existing.len() > 1 {
        for &extra in &existing[1..] {
            unsafe {
                PostMessageW(extra, WM_CLOSE, 0, 0);
            }
        }
    }

    let hwnd_opt = existing.first().copied().or_else(|| {
        g.hwnd
            .map(|h| h as HWND)
            .filter(|&h| unsafe { IsWindow(h) != 0 })
    });

    let Some(hwnd) = hwnd_opt else {
        if let Some(opened) = g.opened_at
            && opened.elapsed() > Duration::from_secs(4)
        {
            g.hwnd = None;
            g.visible = false;
            g.had_focus = false;
            g.opened_at = None;
            g.launching_until = None;
            g.pending_reposition = false;
        }
        return;
    };

    g.hwnd = Some(hwnd as isize);
    g.launching_until = None;

    if g.pending_reposition
        && let Some(rect) = g.anchor_rect
    {
        g.pending_reposition = false;
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_SHOWWINDOW,
            );
            SetForegroundWindow(hwnd);
        }
        return;
    }

    // If user manually closed the window via X
    if unsafe { IsWindowVisible(hwnd) == 0 } {
        g.visible = false;
        g.had_focus = false;
        g.opened_at = None;
        return;
    }

    let fg = unsafe { GetForegroundWindow() };
    if fg == hwnd {
        g.had_focus = true;
        return;
    }

    // Auto-hide when user clicks anywhere outside the popover (except our titlebar overlay)
    let grace_passed = g
        .opened_at
        .is_some_and(|t| t.elapsed() > Duration::from_millis(800));
    if (g.had_focus || grace_passed) && fg != overlay_hwnd {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
        g.visible = false;
        g.had_focus = false;
        g.opened_at = None;
    }
}

pub fn is_visible() -> bool {
    ctrl().lock().map(|g| g.visible).unwrap_or(false)
}

pub fn hide_dashboard() {
    if let Ok(mut g) = ctrl().lock() {
        if let Some(h) = g.hwnd {
            let hwnd = h as HWND;
            if unsafe { IsWindow(hwnd) != 0 } {
                unsafe {
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
        }
        g.visible = false;
        g.had_focus = false;
        g.opened_at = None;
    }
}

fn find_chromium_browser() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
    ];
    for c in candidates {
        let p = Path::new(c);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        for rel in [
            r"Google\Chrome\Application\chrome.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
        ] {
            let p = PathBuf::from(&local).join(rel);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn launch_codex_cli(cwd: Option<String>) {
    hide_dashboard();
    thread::spawn(move || {
        let valid_dir = cwd.filter(|d| Path::new(d).is_dir());
        let mut wt = Command::new("wt.exe");
        if let Some(ref dir) = valid_dir {
            wt.args(["-d", dir]);
        }
        wt.args(["powershell.exe", "-NoExit", "-Command", "codex"]);
        if wt.spawn().is_ok() {
            return;
        }
        let mut ps = Command::new("powershell.exe");
        if let Some(ref dir) = valid_dir {
            ps.current_dir(dir);
        }
        let _ = ps.args(["-NoExit", "-Command", "codex"]).spawn();
    });
}
