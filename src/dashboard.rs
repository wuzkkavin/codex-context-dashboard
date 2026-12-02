use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    thread,
};

use serde::Serialize;

use crate::model::{AnalyticsSummary, UsageSnapshot};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DASHBOARD_HTML: &str = include_str!("dashboard.html");

static SERVER_PORT: OnceLock<u16> = OnceLock::new();

#[derive(Serialize)]
struct DashboardPayload {
    quota: UsageSnapshot,
    analytics: AnalyticsSummary,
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
    let path = parts.next().unwrap_or("/");

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            write_response(&mut stream, "200 OK", "text/html; charset=utf-8", DASHBOARD_HTML.as_bytes());
        }
        ("GET", "/api/stats") => {
            let payload = DashboardPayload {
                quota: crate::native::current_snapshot(),
                analytics: crate::analytics::current_summary(),
            };
            if let Ok(json) = serde_json::to_vec(&payload) {
                write_response(&mut stream, "200 OK", "application/json; charset=utf-8", &json);
            } else {
                write_response(&mut stream, "500 Internal Server Error", "text/plain", b"serialize error");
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
                write_response(&mut stream, "200 OK", "application/json; charset=utf-8", &json);
            } else {
                write_response(&mut stream, "500 Internal Server Error", "text/plain", b"serialize error");
            }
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

pub fn open_dashboard() {
    let Some(port) = ensure_server_started() else {
        return;
    };
    let url = format!("http://127.0.0.1:{port}/");
    thread::spawn(move || {
        if let Some(browser) = find_chromium_browser() {
            let _ = Command::new(browser)
                .arg(format!("--app={url}"))
                .arg("--window-size=1000,820")
                .spawn();
        } else {
            let _ = Command::new("cmd")
                .args(["/C", "start", "", &url])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
    });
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
    thread::spawn(move || {
        let valid_dir = cwd.filter(|d| Path::new(d).is_dir());
        // Try Windows Terminal first, fall back to PowerShell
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
