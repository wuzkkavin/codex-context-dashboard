#![allow(unsafe_op_in_unsafe_fn)]

use std::{
    ffi::c_void,
    mem::size_of,
    ptr, slice,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use chrono::Local;
use windows_sys::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM},
    Graphics::{
        Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute},
        Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC,
            CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS,
            DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC,
            DeleteObject, DrawTextW, EndPaint, FF_DONTCARE, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD,
            GdiFlush, GetMonitorInfoW, HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTONEAREST,
            MONITORINFO, MonitorFromPoint, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, SelectObject,
            SetBkMode, SetTextColor, TRANSPARENT,
        },
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, GetClientRect, GetCursorPos,
            GetWindowRect, HCURSOR, HWND_TOPMOST, IDC_HAND, IsWindowVisible, LoadCursorW,
            MA_NOACTIVATE, RegisterClassW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos,
            ShowWindow, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT,
            WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
        },
    },
};

use crate::{
    dashboard::PanelSection,
    model::{AnalyticsSummary, UsageSnapshot, format_compact_tokens},
};

const HOVER_CLASS_NAME: &str = "ConfigCrate.CodexTitlebarMeter.HoverCard";
const DWMWCP_ROUND: u32 = 2;
const LEAVE_GRACE: Duration = Duration::from_millis(200);
const ROW_COUNT: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoverZone {
    Quota5h,
    Quota7d,
    Context,
    Speed,
    Tokens,
    Cli,
    Menu,
}

#[derive(Default)]
struct HoverState {
    hwnd: Option<isize>,
    visible: bool,
    zone: Option<HoverZone>,
    hovered_row: Option<usize>,
    anchor_x: i32,
    anchor_y: i32,
    scale: f32,
    leave_since: Option<Instant>,
    last_rect: Option<RECT>,
}

static HOVER_STATE: OnceLock<Mutex<HoverState>> = OnceLock::new();

fn state() -> &'static Mutex<HoverState> {
    HOVER_STATE.get_or_init(|| Mutex::new(HoverState::default()))
}

pub fn init() {
    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    if instance.is_null() {
        return;
    }
    let class_name = wide(HOVER_CLASS_NAME);
    let cursor = unsafe { LoadCursorW(ptr::null_mut(), IDC_HAND) };
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(hover_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: ptr::null_mut(),
        hCursor: cursor as HCURSOR,
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    unsafe {
        let _ = RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            wide("Codex Hover Card").as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null_mut(),
        );
        if !hwnd.is_null() {
            let pref = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&pref as *const u32).cast(),
                size_of::<u32>() as u32,
            );
            if let Ok(mut g) = state().lock() {
                g.hwnd = Some(hwnd as isize);
            }
        }
    }
}

pub fn show_or_update(zone: HoverZone, anchor_x: i32, anchor_y: i32, scale: f32) {
    // Don't show hover card while the big dashboard popover is currently open
    if crate::dashboard::is_visible() {
        hide();
        return;
    }
    let Ok(mut g) = state().lock() else {
        return;
    };
    let Some(hwnd_val) = g.hwnd else {
        return;
    };
    let hwnd = hwnd_val as HWND;

    let zone_changed = g.zone != Some(zone);
    let was_visible = g.visible;
    g.zone = Some(zone);
    g.leave_since = None;
    g.anchor_x = anchor_x;
    g.anchor_y = anchor_y;
    g.scale = scale;
    if zone_changed {
        g.hovered_row = None;
    }

    let rect = compute_card_rect(anchor_x, anchor_y, scale);
    let rect_changed = !g
        .last_rect
        .is_some_and(|r| r.left == rect.left && r.top == rect.top && r.right == rect.right && r.bottom == rect.bottom);

    if !was_visible || rect_changed {
        g.visible = true;
        g.last_rect = Some(rect);
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            InvalidateRect(hwnd, ptr::null(), 0);
        }
    } else if zone_changed {
        unsafe {
            InvalidateRect(hwnd, ptr::null(), 0);
        }
    }
}

pub fn hide() {
    let Ok(mut g) = state().lock() else {
        return;
    };
    if !g.visible {
        return;
    }
    if let Some(hwnd_val) = g.hwnd {
        unsafe {
            ShowWindow(hwnd_val as HWND, SW_HIDE);
        }
    }
    g.visible = false;
    g.hovered_row = None;
    g.leave_since = None;
    g.last_rect = None;
}

pub fn poll_hover_lifecycle(overlay_hwnd: HWND) {
    let Ok(mut g) = state().lock() else {
        return;
    };
    if !g.visible {
        return;
    }
    let Some(hwnd_val) = g.hwnd else {
        return;
    };
    let hwnd = hwnd_val as HWND;

    if crate::dashboard::is_visible() || unsafe { IsWindowVisible(overlay_hwnd) == 0 } {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
        g.visible = false;
        g.hovered_row = None;
        g.leave_since = None;
        g.last_rect = None;
        return;
    }

    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return;
    }

    let mut ov_rect = empty_rect();
    let mut card_rect = empty_rect();
    unsafe {
        GetWindowRect(overlay_hwnd, &mut ov_rect);
        GetWindowRect(hwnd, &mut card_rect);
    }

    // Include a small vertical bridge between the titlebar overlay and hover card so crossing feels seamless
    let in_overlay = pt.x >= ov_rect.left - 4
        && pt.x <= ov_rect.right + 4
        && pt.y >= ov_rect.top - 4
        && pt.y <= ov_rect.bottom + 10;
    let in_card = pt.x >= card_rect.left - 4
        && pt.x <= card_rect.right + 4
        && pt.y >= card_rect.top - 10
        && pt.y <= card_rect.bottom + 4;

    if in_overlay || in_card {
        g.leave_since = None;
    } else {
        let now = Instant::now();
        match g.leave_since {
            None => g.leave_since = Some(now),
            Some(since) if now.duration_since(since) >= LEAVE_GRACE => {
                unsafe {
                    ShowWindow(hwnd, SW_HIDE);
                }
                g.visible = false;
                g.hovered_row = None;
                g.leave_since = None;
                g.last_rect = None;
            }
            _ => {}
        }
    }
}

fn card_metrics(scale: f32) -> (i32, i32, i32, i32, i32) {
    let w = (336.0 * scale).round() as i32;
    let pad = (10.0 * scale).round() as i32;
    let info_h = (82.0 * scale).round() as i32;
    let row_h = (30.0 * scale).round() as i32;
    let footer_h = (22.0 * scale).round() as i32;
    let h = pad + info_h + (8.0 * scale).round() as i32 + (row_h * ROW_COUNT as i32) + footer_h + pad;
    (w, h, pad, info_h, row_h)
}

fn compute_card_rect(anchor_x: i32, anchor_y: i32, scale: f32) -> RECT {
    let (w, h, _, _, _) = card_metrics(scale);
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

    let mut left = anchor_x - w / 2;
    if left + w > work.right - 8 {
        left = work.right - w - 8;
    }
    if left < work.left + 8 {
        left = work.left + 8;
    }
    let top = (anchor_y + 4).min(work.bottom - h - 8).max(work.top + 8);
    RECT {
        left,
        top,
        right: left + w,
        bottom: top + h,
    }
}

fn row_at_y(y: i32, scale: f32) -> Option<usize> {
    let (_, _, pad, info_h, row_h) = card_metrics(scale);
    let rows_top = pad + info_h + (8.0 * scale).round() as i32;
    if y < rows_top {
        return None;
    }
    let idx = ((y - rows_top) / row_h) as usize;
    (idx < ROW_COUNT).then_some(idx)
}

unsafe extern "system" fn hover_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            let y = ((lparam >> 16) as u16) as i16 as i32;
            let dpi = GetDpiForWindow(hwnd).max(96);
            let scale = dpi as f32 / 96.0_f32;
            let new_row = row_at_y(y, scale);
            if let Ok(mut g) = state().lock() {
                g.leave_since = None;
                if g.hovered_row != new_row {
                    g.hovered_row = new_row;
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
            }
            0
        }
        WM_LBUTTONDOWN => {
            let y = ((lparam >> 16) as u16) as i16 as i32;
            let dpi = GetDpiForWindow(hwnd).max(96);
            let scale = dpi as f32 / 96.0_f32;
            let row = row_at_y(y, scale);
            let (anchor_x, anchor_y, zone) = state()
                .lock()
                .map(|g| (g.anchor_x, g.anchor_y, g.zone))
                .unwrap_or((1200, 40, Some(HoverZone::Tokens)));

            hide();

            match row {
                Some(0) => crate::dashboard::toggle_or_switch_panel(PanelSection::Quota, anchor_x, anchor_y, scale),
                Some(1) => crate::dashboard::toggle_or_switch_panel(PanelSection::Sessions, anchor_x, anchor_y, scale),
                Some(2) => crate::dashboard::toggle_or_switch_panel(PanelSection::Models, anchor_x, anchor_y, scale),
                Some(3) | Some(4) => crate::dashboard::toggle_or_switch_panel(PanelSection::Overview, anchor_x, anchor_y, scale),
                Some(5) => crate::dashboard::toggle_or_switch_panel(PanelSection::Sessions, anchor_x, anchor_y, scale),
                Some(6) => {
                    let cwd = crate::analytics::current_summary().active_cwd;
                    crate::dashboard::launch_codex_cli(cwd);
                }
                Some(7) => crate::native::cycle_palette_from_external(),
                None => {
                    // Clicked top explanation card -> open matching big panel
                    let sec = match zone {
                        Some(HoverZone::Quota5h | HoverZone::Quota7d) => PanelSection::Quota,
                        Some(HoverZone::Context) => PanelSection::Sessions,
                        Some(HoverZone::Speed) => PanelSection::Models,
                        _ => PanelSection::Overview,
                    };
                    crate::dashboard::toggle_or_switch_panel(sec, anchor_x, anchor_y, scale);
                }
                _ => {}
            }
            0
        }
        WM_PAINT => {
            paint_hover_card(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

fn format_countdown(resets_at: Option<&chrono::DateTime<Local>>) -> String {
    let Some(dt) = resets_at else {
        return "--".to_string();
    };
    let diff = dt.timestamp() - Local::now().timestamp();
    if diff <= 0 {
        return "即將重置".to_string();
    }
    let days = diff / 86_400;
    let hours = (diff % 86_400) / 3_600;
    let mins = (diff % 3_600) / 60;
    if days > 0 {
        format!("{days}天{hours}小時")
    } else if hours > 0 {
        format!("{hours}小時{mins}分")
    } else {
        format!("{mins}分")
    }
}

fn zone_explanation(
    zone: HoverZone,
    snap: &UsageSnapshot,
    a: &AnalyticsSummary,
) -> (String, String, String) {
    match zone {
        HoverZone::Quota5h | HoverZone::Quota7d => {
            let p5 = snap
                .primary
                .as_ref()
                .map(|w| {
                    let t = w
                        .resets_at
                        .as_ref()
                        .map(|d| d.format("%H:%M").to_string())
                        .unwrap_or_else(|| "--".to_string());
                    format!("5h：{}%（{} 重置，剩 {}）", w.remaining_percent, t, format_countdown(w.resets_at.as_ref()))
                })
                .unwrap_or_else(|| "5h：讀取中…".to_string());
            let p7 = snap
                .weekly
                .as_ref()
                .map(|w| {
                    let t = w
                        .resets_at
                        .as_ref()
                        .map(|d| d.format("%m/%d %H:%M").to_string())
                        .unwrap_or_else(|| "--".to_string());
                    format!("7d：{}%（{}，剩 {}）", w.remaining_percent, t, format_countdown(w.resets_at.as_ref()))
                })
                .unwrap_or_else(|| "7d：讀取中…".to_string());
            let title = if zone == HoverZone::Quota5h {
                "模型額度 · 5小時滾動窗口".to_string()
            } else {
                "模型額度 · 1週總配額窗口".to_string()
            };
            (title, p5, p7)
        }
        HoverZone::Context => {
            let pct = a.active_context_percent.unwrap_or(0);
            let title = format!("目前對話 Context · 已占用 {pct}%");
            let line1 = format!(
                "已用 {} / {} · 模型：{}",
                format_compact_tokens(a.active_context_used),
                format_compact_tokens(a.active_context_window),
                a.active_model.as_deref().unwrap_or("codex")
            );
            let line2 = "點擊開啟會話與上下文大視窗，查看各專案占用率".to_string();
            (title, line1, line2)
        }
        HoverZone::Speed => {
            let spd = a
                .recent_tokens_per_sec
                .map(|v| format!("{v:.1} tok/s"))
                .unwrap_or_else(|| "--".to_string());
            let title = format!("最近生成速度 · {spd}");
            let line1 = format!(
                "目前模型：{} · 累計請求 {} 次",
                a.active_model.as_deref().unwrap_or("codex"),
                a.total.requests
            );
            let line2 = "點擊開啟「依模型統計」大視窗比較各模型用量".to_string();
            (title, line1, line2)
        }
        HoverZone::Tokens => {
            let title = format!(
                "本機累計 Token · {}（今日 {}）",
                format_compact_tokens(a.total.total_tokens),
                format_compact_tokens(a.today.total_tokens)
            );
            let nt = (a.total.estimated_cost_usd * 32.0).round() as u64;
            let line1 = format!(
                "快取命中率 {:.1}% · 等效參考費用 ≈ ${:.2} (NT${})",
                a.cache_hit_rate_percent, a.total.estimated_cost_usd, nt
            );
            let line2 = "點擊開啟完整儀表板與年度紫色熱力圖".to_string();
            (title, line1, line2)
        }
        HoverZone::Cli => {
            let cwd = a
                .active_cwd
                .as_deref()
                .unwrap_or("預設工作目錄");
            (
                "啟動 Codex CLI 終端機".to_string(),
                format!("工作目錄：{cwd}"),
                "點擊直接開啟 Windows Terminal 執行 codex".to_string(),
            )
        }
        HoverZone::Menu => (
            "主題配色與快捷選單".to_string(),
            format!("目前主題：{}", crate::native::current_palette_name()),
            "點擊切換紫／藍／綠配色，或點下方項目開大視窗".to_string(),
        ),
    }
}

fn fill_rect_bgra(pixels: &mut [u8], w: i32, h: i32, r: RECT, c: (u8, u8, u8)) {
    let x0 = r.left.max(0);
    let y0 = r.top.max(0);
    let x1 = r.right.min(w);
    let y1 = r.bottom.min(h);
    for y in y0..y1 {
        let row_off = (y * w) as usize;
        for x in x0..x1 {
            let i = (row_off + x as usize) * 4;
            if i + 3 < pixels.len() {
                pixels[i] = c.2;
                pixels[i + 1] = c.1;
                pixels[i + 2] = c.0;
                pixels[i + 3] = 255;
            }
        }
    }
}

fn draw_dot_aa(pixels: &mut [u8], w: i32, h: i32, cx: f32, cy: f32, r: f32, c: (u8, u8, u8)) {
    let x0 = (cx - r - 1.0).floor().max(0.0) as i32;
    let x1 = (cx + r + 1.0).ceil().min((w - 1) as f32) as i32;
    let y0 = (cy - r - 1.0).floor().max(0.0) as i32;
    let y1 = (cy + r + 1.0).ceil().min((h - 1) as f32) as i32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let mut hits = 0.0_f32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let dx = (px as f32 + (sx as f32 + 0.5) * 0.25) - cx;
                    let dy = (py as f32 + (sy as f32 + 0.5) * 0.25) - cy;
                    if dx * dx + dy * dy <= r * r {
                        hits += 1.0;
                    }
                }
            }
            if hits > 0.0 {
                let a = hits / 16.0;
                let inv = 1.0 - a;
                let idx = ((py * w + px) * 4) as usize;
                if idx + 3 < pixels.len() {
                    pixels[idx] = (pixels[idx] as f32 * inv + c.2 as f32 * a).round() as u8;
                    pixels[idx + 1] = (pixels[idx + 1] as f32 * inv + c.1 as f32 * a).round() as u8;
                    pixels[idx + 2] = (pixels[idx + 2] as f32 * inv + c.0 as f32 * a).round() as u8;
                    pixels[idx + 3] = 255;
                }
            }
        }
    }
}

unsafe fn make_font(height: i32, weight: i32, face: &str) -> *mut c_void {
    let w = wide(face);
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
        w.as_ptr(),
    )
}

unsafe fn draw_text(dc: *mut c_void, text: &str, r: RECT, flags: u32, color: COLORREF) {
    let wtext = wide(text);
    let mut rect = r;
    SetTextColor(dc, color);
    DrawTextW(dc, wtext.as_ptr(), -1, &mut rect, flags);
}

unsafe fn paint_hover_card(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let screen_dc = BeginPaint(hwnd, &mut ps);
    if screen_dc.is_null() {
        return;
    }
    let mut client = empty_rect();
    GetClientRect(hwnd, &mut client);
    let w = (client.right - client.left).max(1);
    let h = (client.bottom - client.top).max(1);
    let dpi = GetDpiForWindow(hwnd).max(96);
    let scale = dpi as f32 / 96.0_f32;

    let (zone, hovered_row) = state()
        .lock()
        .map(|g| (g.zone.unwrap_or(HoverZone::Tokens), g.hovered_row))
        .unwrap_or((HoverZone::Tokens, None));
    let snap = crate::native::current_snapshot();
    let analytics = crate::analytics::current_summary();
    let accent = crate::native::current_accent_rgb();

    let mem_dc = CreateCompatibleDC(screen_dc);
    if mem_dc.is_null() {
        EndPaint(hwnd, &mut ps);
        return;
    }
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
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
    let pixels = slice::from_raw_parts_mut(bits_ptr as *mut u8, (w * h * 4) as usize);

    // Base dark surface #14151B + 1px border #2D3040
    fill_rect_bgra(pixels, w, h, RECT { left: 0, top: 0, right: w, bottom: h }, (45, 48, 64));
    fill_rect_bgra(
        pixels,
        w,
        h,
        RECT {
            left: 1,
            top: 1,
            right: w - 1,
            bottom: h - 1,
        },
        (20, 21, 27),
    );

    let (_, _, pad, info_h, row_h) = card_metrics(scale);

    // Top contextual explanation inset box #1C1E28
    let info_rect = RECT {
        left: pad,
        top: pad,
        right: w - pad,
        bottom: pad + info_h,
    };
    fill_rect_bgra(pixels, w, h, info_rect, (28, 30, 40));
    // Left accent stripe on info box
    fill_rect_bgra(
        pixels,
        w,
        h,
        RECT {
            left: info_rect.left,
            top: info_rect.top,
            right: info_rect.left + (3.0 * scale).round() as i32,
            bottom: info_rect.bottom,
        },
        accent,
    );

    let rows_top = pad + info_h + (8.0 * scale).round() as i32;
    let q_val = match (&snap.primary, &snap.weekly) {
        (Some(p), Some(wk)) => format!("{}% · {}%", p.remaining_percent, wk.remaining_percent),
        (Some(p), None) => format!("{}%", p.remaining_percent),
        (None, Some(wk)) => format!("{}%", wk.remaining_percent),
        (None, None) => "--".to_string(),
    };
    let ctx_val = analytics
        .active_context_percent
        .map(|v| format!("{v}%"))
        .unwrap_or_else(|| "--".to_string());
    let spd_val = analytics
        .recent_tokens_per_sec
        .map(|v| format!("{:.1} tok/s", v))
        .unwrap_or_else(|| "--".to_string());
    let tok_val = format_compact_tokens(analytics.total.total_tokens);
    let cache_val = format!("{:.1}%", analytics.cache_hit_rate_percent);
    let sess_val = format!("{} 個會話", analytics.session_count);
    let theme_val = crate::native::current_palette_name().to_string();

    let rows: [(&str, String, (u8, u8, u8)); ROW_COUNT] = [
        ("模型額度 (5h / 7d)", q_val, (52, 211, 153)),
        ("目前 Context 占用", ctx_val, (229, 231, 235)),
        ("輸出速度與模型", spd_val, (251, 191, 36)),
        ("Token 累計用量", tok_val, (167, 139, 250)),
        ("快取命中率", cache_val, (192, 132, 252)),
        ("本機活躍會話", sess_val, (96, 165, 250)),
        ("啟動 CLI 終端機", "codex".to_string(), accent),
        ("切換主題配色", theme_val, accent),
    ];

    // Draw row hover background & colored dots
    for (idx, (_, _, dot_c)) in rows.iter().enumerate() {
        let ry = rows_top + idx as i32 * row_h;
        if hovered_row == Some(idx) {
            fill_rect_bgra(
                pixels,
                w,
                h,
                RECT {
                    left: pad,
                    top: ry + 1,
                    right: w - pad,
                    bottom: ry + row_h - 1,
                },
                (38, 41, 56),
            );
        }
        draw_dot_aa(
            pixels,
            w,
            h,
            (pad + (12.0 * scale).round() as i32) as f32,
            ry as f32 + row_h as f32 * 0.5,
            3.6 * scale,
            *dot_c,
        );
    }

    // Subtle divider above footer
    let footer_top = rows_top + ROW_COUNT as i32 * row_h + (2.0 * scale).round() as i32;
    fill_rect_bgra(
        pixels,
        w,
        h,
        RECT {
            left: pad,
            top: footer_top,
            right: w - pad,
            bottom: footer_top + 1,
        },
        (38, 41, 54),
    );

    GdiFlush();

    let title_font = make_font(-((13.5 * scale).round() as i32), FW_SEMIBOLD as i32, "Microsoft JhengHei UI");
    let sub_font = make_font(-((11.5 * scale).round() as i32), FW_NORMAL as i32, "Microsoft JhengHei UI");
    let row_font = make_font(-((13.0 * scale).round() as i32), FW_MEDIUM as i32, "Microsoft JhengHei UI");
    let val_font = make_font(-((13.0 * scale).round() as i32), FW_SEMIBOLD as i32, "Segoe UI");
    let foot_font = make_font(-((10.5 * scale).round() as i32), FW_NORMAL as i32, "Segoe UI");
    let prev_font = SelectObject(mem_dc, title_font as HGDIOBJ);
    SetBkMode(mem_dc, TRANSPARENT as i32);

    // Draw top explanation text
    let (exp_title, exp_line1, exp_line2) = zone_explanation(zone, &snap, &analytics);
    let tx = info_rect.left + (11.0 * scale).round() as i32;
    let tr = info_rect.right - (8.0 * scale).round() as i32;
    let line_h = info_h / 3;
    SelectObject(mem_dc, title_font as HGDIOBJ);
    draw_text(
        mem_dc,
        &exp_title,
        RECT {
            left: tx,
            top: info_rect.top + (3.0 * scale).round() as i32,
            right: tr,
            bottom: info_rect.top + line_h + (3.0 * scale).round() as i32,
        },
        DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        rgb(240, 242, 248),
    );
    SelectObject(mem_dc, sub_font as HGDIOBJ);
    draw_text(
        mem_dc,
        &exp_line1,
        RECT {
            left: tx,
            top: info_rect.top + line_h,
            right: tr,
            bottom: info_rect.top + line_h * 2,
        },
        DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        rgb(186, 192, 208),
    );
    draw_text(
        mem_dc,
        &exp_line2,
        RECT {
            left: tx,
            top: info_rect.top + line_h * 2 - (2.0 * scale).round() as i32,
            right: tr,
            bottom: info_rect.bottom - (2.0 * scale).round() as i32,
        },
        DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        rgb(accent.0, accent.1, accent.2),
    );

    // Draw 8 quick-action rows
    for (idx, (label, val, _)) in rows.iter().enumerate() {
        let ry = rows_top + idx as i32 * row_h;
        SelectObject(mem_dc, row_font as HGDIOBJ);
        draw_text(
            mem_dc,
            label,
            RECT {
                left: pad + (24.0 * scale).round() as i32,
                top: ry,
                right: w - pad - (95.0 * scale).round() as i32,
                bottom: ry + row_h,
            },
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
            if hovered_row == Some(idx) {
                rgb(255, 255, 255)
            } else {
                rgb(218, 222, 232)
            },
        );
        SelectObject(mem_dc, val_font as HGDIOBJ);
        draw_text(
            mem_dc,
            val,
            RECT {
                left: w - pad - (110.0 * scale).round() as i32,
                top: ry,
                right: w - pad - (8.0 * scale).round() as i32,
                bottom: ry + row_h,
            },
            DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
            rgb(236, 238, 245),
        );
    }

    // Footer copyright
    SelectObject(mem_dc, foot_font as HGDIOBJ);
    draw_text(
        mem_dc,
        "©Copyright WUZK Studio.",
        RECT {
            left: pad,
            top: footer_top + 2,
            right: w - pad,
            bottom: h - (4.0 * scale).round() as i32,
        },
        DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        rgb(120, 126, 142),
    );

    SelectObject(mem_dc, prev_font);
    DeleteObject(title_font as HGDIOBJ);
    DeleteObject(sub_font as HGDIOBJ);
    DeleteObject(row_font as HGDIOBJ);
    DeleteObject(val_font as HGDIOBJ);
    DeleteObject(foot_font as HGDIOBJ);

    GdiFlush();
    BitBlt(screen_dc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(dib as HGDIOBJ);
    DeleteDC(mem_dc);
    EndPaint(hwnd, &ps);
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | ((g as u32) << 8) | ((b as u32) << 16)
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
