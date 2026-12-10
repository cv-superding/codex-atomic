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

/// Single-instance enforcement for the double-click case: a named mutex plus an
/// instance info file. A second launch hands the user the running console
/// instead of spawning a competing gateway. Explicit --port/--state runs (dev,
/// tests) and CODEX_ATOMIC_NO_SINGLETON=1 opt out.
#[cfg(windows)]
mod singleton {
    use std::path::PathBuf;
    extern "system" {
        fn CreateMutexW(attrs: *mut std::ffi::c_void, initial_owner: i32, name: *const u16) -> *mut std::ffi::c_void;
        fn GetLastError() -> u32;
        fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
    }
    pub struct Guard(pub *mut std::ffi::c_void);
    unsafe impl Send for Guard {}

    pub fn instance_file() -> PathBuf {
        crate::config::state_path().with_file_name("codex-atomic-instance.json")
    }

    pub fn enabled(args: &super::Args) -> bool {
        args.port.is_none()
            && args.state.is_none()
            && std::env::var("CODEX_ATOMIC_NO_SINGLETON")
                .map(|v| v != "1")
                .unwrap_or(true)
    }

    /// First instance gets Some(guard); a second instance opens the running
    /// console (when allowed) and exits, so old+new never coexist.
    pub fn acquire(open_console: bool) -> Option<Guard> {
        let name: Vec<u16> = "Local\\codex-atomic-singleton-v1"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let h = CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr());
            if h.is_null() {
                return None;
            }
            if GetLastError() == 183 {
                CloseHandle(h);
                if let Ok(txt) = std::fs::read_to_string(instance_file()) {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                        let url = v.get("consoleUrl").and_then(|x| x.as_str()).unwrap_or("");
                        let port = v.get("port").and_then(|x| x.as_u64()).unwrap_or(0);
                        if port > 0
                            && std::net::TcpStream::connect(("127.0.0.1", port as u16)).is_ok()
                        {
                            eprintln!("[codex-atomic] already running on port {port}; opening its console instead of starting a second gateway");
                            if open_console && !url.is_empty() {
                                crate::open_window(url);
                            }
                            std::process::exit(0);
                        }
                    }
                }
                eprintln!("[codex-atomic] another instance is running but its console info is missing; close the old window first");
                std::process::exit(1);
            }
            Some(Guard(h))
        }
    }

    pub fn publish(port: u16, host: &str, console_url: &str) {
        let v = serde_json::json!({
            "pid": std::process::id(),
            "port": port,
            "host": host,
            "consoleUrl": console_url,
            "version": env!("CARGO_PKG_VERSION"),
            "at": crate::util::now_iso(),
        });
        let _ = std::fs::write(instance_file(), serde_json::to_vec_pretty(&v).unwrap_or_default());
    }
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

/// A stale gateway from an earlier run keeps the port (or shares it via
/// SO_REUSEADDR, which Node/libuv sets), the new instance slides or splits
/// traffic, and the desktop keeps talking to the *old* one — console tests
/// pass while every desktop turn fails. Reclaim the port from every verifiable
/// gateway process: our own exe copies AND the Node edition of this plugin.
fn reclaim_stale_port(host: &str, port: u16) -> bool {
    let _ = host;
    #[cfg(windows)]
    {
        let pids = listening_pids(port);
        if pids.is_empty() {
            return false;
        }
        let info = process_info(&pids);
        let me = std::process::id();
        let mut killed = false;
        for pid in pids {
            if pid == me {
                continue;
            }
            let Some((image, cmd)) = info.get(&pid) else { continue };
            if !is_gateway_process(image, cmd) {
                continue;
            }
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/F"])
                .output();
            eprintln!("[codex-atomic] reclaimed port {port} from stale gateway (pid {pid}, {image})");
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

#[cfg(windows)]
fn listening_pids(port: u16) -> Vec<u32> {
    let Ok(out) = std::process::Command::new("netstat")
        .args(["-ano", "-p", "TCP"])
        .output()
    else {
        return vec![];
    };
    let listing = String::from_utf8_lossy(&out.stdout);
    let needle = format!(":{port}");
    let mut pids: Vec<u32> = vec![];
    for line in listing.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 5
            && parts[0].eq_ignore_ascii_case("TCP")
            && parts[1].ends_with(&needle)
            && parts[3].eq_ignore_ascii_case("LISTENING")
        {
            if let Ok(p) = parts[4].parse::<u32>() {
                if !pids.contains(&p) {
                    pids.push(p);
                }
            }
        }
    }
    pids
}

/// pid -> (image name, command line). One tasklist + one CIM query for all pids.
#[cfg(windows)]
fn process_info(pids: &[u32]) -> std::collections::HashMap<u32, (String, String)> {
    let mut map: std::collections::HashMap<u32, (String, String)> = std::collections::HashMap::new();
    if let Ok(out) = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .output()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let fields: Vec<&str> = line.split("\",\"").collect();
            if fields.len() >= 2 {
                let name = fields[0].trim_matches('"').to_string();
                if let Ok(pid) = fields[1].trim_matches('"').parse::<u32>() {
                    if pids.contains(&pid) {
                        map.entry(pid).or_insert_with(|| (name.clone(), String::new()));
                    }
                }
            }
        }
    }
    let filter = pids
        .iter()
        .map(|p| format!("ProcessId={p}"))
        .collect::<Vec<_>>()
        .join(" or ");
    let script = format!(
        "Get-CimInstance Win32_Process -Filter '{filter}' | ForEach-Object {{ \"$($_.ProcessId)|$($_.CommandLine)\" }}"
    );
    if let Ok(out) = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .output()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some((pid, cmd)) = line.split_once('|') {
                if let Ok(pid) = pid.trim().parse::<u32>() {
                    if let Some(entry) = map.get_mut(&pid) {
                        entry.1 = cmd.to_string();
                    }
                }
            }
        }
    }
    map
}

#[cfg(windows)]
fn is_gateway_process(image: &str, cmd: &str) -> bool {
    let i = image.to_lowercase();
    let c = cmd.to_lowercase();
    i.contains("codex-atomic")
        || c.contains("codex-atomic")
        || c.contains("codex-aeon")
        || (i.contains("node") && c.contains("atomic"))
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
    // Single instance for the double-click case; a second launch opens the
    // running console and exits instead of spawning a competing gateway.
    #[cfg(windows)]
    let singleton_on = singleton::enabled(&args);
    #[cfg(windows)]
    let _singleton_guard = if singleton_on {
        singleton::acquire(args.open)
    } else {
        None
    };
    let host = args.host.unwrap_or_else(config::default_host);
    let requested = args.port.unwrap_or_else(config::default_port);

    // Bind with a small fallback range so a stale instance doesn't block boot.
    // First try to reclaim the requested port from an older codex-atomic: a
    // silent port slide is what splits the console and the desktop apart.
    if !can_bind(&host, requested) {
        reclaim_stale_port(&host, requested);
    }
    // The desktop config may point at a different (stale) port; clear that one
    // too so the alias listener below can serve it instead of a dead gateway.
    // Test runs (--state) never kill processes outside their own port.
    if args.state.is_none() {
        if let Some(q) = server::desktop_config_port() {
            if q != requested && !can_bind(&host, q) {
                reclaim_stale_port(&host, q);
            }
        }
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
                let started = std::time::Instant::now();
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let bytes = req
                    .headers()
                    .get(axum::http::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<i64>().ok())
                    .unwrap_or(-1);
                let resp = server::handle_with(st.clone(), req).await;
                if path.starts_with("/v1/") || path == "/responses" || path == "/chat/completions" || path == "/messages" {
                    let status = resp.status().as_u16();
                    let ms = started.elapsed().as_millis() as u64;
                    let mut store = st.store.lock().unwrap();
                    store.record_request(&method, &path, bytes, status, ms);
                }
                Ok::<_, std::convert::Infallible>(resp)
            }
        }));
    }

    // Port-drift immunity: the desktop may still point at an older port (config
    // written by a previous instance). Listen there too when it is free, and
    // heal our own provider table to the live port so a restart always lands
    // on this instance. Test runs (--state) never touch the real config.
    let mut aliases: Vec<u16> = Vec::new();
    if args.state.is_none() {
        if let Some(q) = server::desktop_config_port() {
            if q != port {
                aliases.push(q);
            }
        }
    }
    if requested != port && !aliases.contains(&requested) {
        aliases.push(requested);
    }
    for q in aliases {
        if can_bind(&host, q) {
            if let Ok(l) = tokio::net::TcpListener::bind((host.as_str(), q)).await {
                let alias_app = app.clone();
                tokio::spawn(async move {
                    let _ = axum::serve(l, alias_app).await;
                });
                eprintln!("[codex-atomic] alias listener on {q} (stale desktop config port)");
            }
        }
    }
    if args.state.is_none() && port == config::default_port() && server::sync_desktop_port(port) {
        eprintln!("[codex-atomic] desktop config port healed to {port}");
    }

    let url = format!("http://{host}:{port}/");
    let console_url = format!("{url}?token={ui_token}");
    #[cfg(windows)]
    if singleton_on {
        singleton::publish(port, &host, &console_url);
    }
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
