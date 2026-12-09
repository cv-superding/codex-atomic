#![cfg_attr(feature = "gui", windows_subsystem = "windows")]
#![allow(dead_code)]
// The SSE renderers are a direct port of the original state machine: several
// bookkeeping flags are written in every branch but only read in some of them.
#![allow(unused_assignments)]
//! Codex Atomic — a lightweight Rust gateway that wraps Codex Cloud's
//! `aeon_child` thread service as a standard OpenAI / Anthropic compatible API.

mod auth;
mod config;
mod engine;
mod rpc;
mod server;
mod session;
mod sse;
mod state;
mod translate;
mod util;

use axum::Router;
use std::net::TcpListener as StdTcpListener;
use std::path::PathBuf;

struct Args {
    port: Option<u16>,
    host: Option<String>,
    state: Option<PathBuf>,
    open: bool,
}

fn parse_args() -> Args {
    let headless = std::env::var("CODEX_ATOMIC_NO_OPEN").map(|v| v != "0").unwrap_or(false);
    let mut args = Args {
        port: None,
        host: None,
        state: None,
        // Double-clicking the exe should behave like a desktop app: start the
        // gateway and pop the console window, token included.
        open: !headless,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--port" | "-p" => {
                args.port = it.next().and_then(|v| v.trim().parse::<u16>().ok());
            }
            "--host" => args.host = it.next(),
            "--state" => args.state = it.next().map(PathBuf::from),
            "--open" | "--gui" => args.open = true,
            "--no-open" => args.open = false,
            "--version" | "-V" => {
                println!("codex-atomic {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--help" | "-h" => {
                print_help();
                std::process::exit(0);
            }
            other => {
                if let Some(rest) = other.strip_prefix("--port=") {
                    args.port = rest.parse::<u16>().ok();
                } else if let Some(rest) = other.strip_prefix("--host=") {
                    args.host = Some(rest.to_string());
                } else if let Some(rest) = other.strip_prefix("--state=") {
                    args.state = Some(PathBuf::from(rest));
                }
            }
        }
    }
    args
}

fn print_help() {
    println!(
        r#"Codex Atomic {}

USAGE:
    codex-atomic [OPTIONS]

OPTIONS:
    -p, --port <PORT>    Listen port (default 14336, env CODEX_ATOMIC_PORT)
        --host <HOST>    Listen host (default 127.0.0.1)
        --state <PATH>   State file (default ~/.config/magpie/codex-atomic-state.json)
        --open           Open the console in an app window after boot (default)
        --no-open        Headless: serve only, never open a window
    -V, --version        Print version
    -h, --help           Print this help

ENV:
    CODEX_ATOMIC_NO_OPEN  Set to 1 to behave like --no-open
    CODEX_ATOMIC_PROXY   Force an outbound proxy, e.g. http://127.0.0.1:7897
    CODEX_HOME           Codex home (default ~/.codex)
    MAGPIE_CONFIG_DIR    magpie config dir (default ~/.config/magpie)
"#,
        env!("CARGO_PKG_VERSION")
    );
}

fn can_bind(host: &str, port: u16) -> bool {
    StdTcpListener::bind((host, port)).is_ok()
}

/// A stale gateway from an earlier run keeps the default port, the new instance
/// slides to port+1, and the desktop keeps talking to the *old* one — console
/// tests pass while every desktop turn times out. Reclaim the port instead:
/// only ever kill a process that is verifiably another codex-atomic.
fn reclaim_stale_port(host: &str, port: u16) -> bool {
    use std::io::{Read, Write};
    // 1) Is the occupant actually a codex-atomic gateway?
    let Ok(mut sock) = std::net::TcpStream::connect((host, port)) else {
        return false;
    };
    let _ = sock.set_read_timeout(Some(std::time::Duration::from_millis(1500)));
    let _ = sock.set_write_timeout(Some(std::time::Duration::from_millis(1500)));
    let req = format!("GET /health HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    if sock.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    let _ = sock.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    if !text.contains("\"provider\":\"codex-atomic\"") {
        return false;
    }

    // 2) Find the owning PID and verify the image name before killing.
    #[cfg(windows)]
    {
        let out = std::process::Command::new("netstat")
            .args(["-ano", "-p", "TCP"])
            .output();
        let Ok(out) = out else { return false };
        let listing = String::from_utf8_lossy(&out.stdout);
        let needle = format!(":{port}");
        let mut pids: Vec<String> = vec![];
        for line in listing.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 5
                && parts[0].eq_ignore_ascii_case("TCP")
                && parts[1].ends_with(&needle)
                && parts[3].eq_ignore_ascii_case("LISTENING")
            {
                pids.push(parts[4].to_string());
            }
        }
        let mut killed = false;
        for pid in pids {
            let Ok(task) = std::process::Command::new("tasklist")
                .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
                .output()
            else {
                continue;
            };
            let name = String::from_utf8_lossy(&task.stdout).to_lowercase();
            if !name.contains("codex-atomic") {
                continue;
            }
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid, "/F"])
                .output();
            eprintln!("[codex-atomic] reclaimed port {port} from stale instance (pid {pid})");
            killed = true;
        }
        if killed {
            std::thread::sleep(std::time::Duration::from_millis(600));
        }
        killed
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn find_browser() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = vec![];
    for var in ["ProgramFiles(x86)", "ProgramFiles", "ProgramW6432"] {
        if let Ok(base) = std::env::var(var) {
            candidates.push(
                PathBuf::from(&base)
                    .join("Microsoft")
                    .join("Edge")
                    .join("Application")
                    .join("msedge.exe"),
            );
            candidates.push(
                PathBuf::from(&base)
                    .join("Google")
                    .join("Chrome")
                    .join("Application")
                    .join("chrome.exe"),
            );
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(&local)
                .join("Microsoft")
                .join("Edge")
                .join("Application")
                .join("msedge.exe"),
        );
        candidates.push(
            PathBuf::from(&local)
                .join("Google")
                .join("Chrome")
                .join("Application")
                .join("chrome.exe"),
        );
    }
    candidates.into_iter().find(|p| p.exists())
}

fn open_window(url: &str) {
    let Some(browser) = find_browser() else {
        let _ = open_default(url);
        return;
    };
    let mut cmd = std::process::Command::new(browser);
    cmd.arg(format!("--app={url}"))
        .arg("--window-size=1180,860")
        .arg("--disable-features=Translate")
        .arg("--no-first-run");
    let _ = cmd.spawn();
}

fn open_default(url: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(opener).arg(url).spawn().map(|_| ())
    }
}

#[tokio::main]
async fn main() {
    let args = parse_args();
    let host = args.host.unwrap_or_else(config::default_host);
    let requested = args.port.unwrap_or_else(config::default_port);

    // Bind with a small fallback range so a stale instance doesn't block boot.
    // First try to reclaim the requested port from an older codex-atomic: a
    // silent port slide is what splits the console and the desktop apart.
    if !can_bind(&host, requested) {
        reclaim_stale_port(&host, requested);
    }
    let mut chosen: Option<(u16, tokio::net::TcpListener)> = None;
    for candidate in requested..=requested.saturating_add(9) {
        if !can_bind(&host, candidate) {
            continue;
        }
        if let Ok(listener) = tokio::net::TcpListener::bind((host.as_str(), candidate)).await {
            chosen = Some((candidate, listener));
            break;
        }
    }
    let Some((port, listener)) = chosen else {
        eprintln!(
            "[codex-atomic] cannot bind {host}:{requested} (and the next 9 ports are busy)"
        );
        std::process::exit(1);
    };
    if port != requested {
        eprintln!(
            "[codex-atomic] warning: {requested} 被其它程序占用，改用 {port}；桌面端若仍指向旧端口，请重新点「接管桌面端」"
        );
    }

    let state = server::new_state(port, host.clone(), args.state.clone());
    {
        let mut store = state.store.lock().unwrap();
        let current = store.get().get("port").and_then(|v| v.as_u64()).unwrap_or(0);
        if current != port as u64 {
            store.update(&serde_json::json!({
                "port": port,
                "baseUrl": format!("http://{host}:{port}/v1"),
            }));
        }
    }

    let ui_token = state.ui_token.clone();
    server::set_global(state.clone());
    let mut app: Router = Router::new();
    {
        let bound = state.clone();
        app = app.fallback_service(tower::service_fn(move |req: axum::http::Request<axum::body::Body>| {
            let st = bound.clone();
            async move {
                Ok::<_, std::convert::Infallible>(server::handle_with(st, req).await)
            }
        }));
    }

    let url = format!("http://{host}:{port}/");
    let console_url = format!("{url}?token={ui_token}");
    println!("[codex-atomic] v{} — Rust edition", env!("CARGO_PKG_VERSION"));
    println!("[codex-atomic] Console      {console_url}");
    println!("[codex-atomic] OpenAI base  http://{host}:{port}/v1");
    println!("[codex-atomic] Anthropic    http://{host}:{port}");
    println!("[codex-atomic] Caller key   {}", {
        let store = state.store.lock().unwrap();
        store.active_caller_key()
    });

    if args.open {
        // The window must carry the one-time UI token, otherwise the console
        // answers 403 and the user sees a blank page.
        let target = console_url.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            open_window(&target);
        });
    }

    let shutdown = async {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        #[cfg(windows)]
        {
            ctrl_c.await;
        }
        #[cfg(not(windows))]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut term = signal(SignalKind::terminate()).expect("SIGTERM");
            tokio::select! {
                _ = ctrl_c => {},
                _ = term.recv() => {},
            }
        }
    };

    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
    {
        eprintln!("[codex-atomic] server error: {e}");
        std::process::exit(1);
    }
    println!("[codex-atomic] stopped");
}
