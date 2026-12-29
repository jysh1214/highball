//! `highball serve`: one session, many clients.
//!
//! The server owns a single [`Session`]. The browser UI talks to it over a
//! WebSocket, scripts and agents over `POST /api/command`; both send the same
//! protocol commands, and every client is pushed the new state whenever
//! anything changes. So a part placed by a script appears on screen, and a
//! button pressed on screen is seen by the script.
//!
//! The core has no notion of real time. "Playing" lives here: while the
//! clock runs, a timer advances the simulation in proportion to wall time.
//! That is the only thing the server adds, plus two commands to control it
//! (`run`, `pause`) and one to write the project back to its file
//! (`save_file`).
//!
//! The session is held by a [`Host`], which runs the processors of any
//! computer modules on the board. A computer may well be slower than real
//! time (a kernel booting is); the clock then gives it what time there is
//! between two ticks, and simulated time falls behind rather than the
//! server becoming deaf.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use highball_core::Result;
use highball_core::error::Error;
use highball_core::session::envelope;
use highball_core::time::format_time;
use highball_cosim::Host;
use serde_json::{Value as Json, json};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

/// How often the clock advances and changes are pushed.
const TICK: Duration = Duration::from_millis(33);
/// Events one tick may process; beyond that the simulation falls behind real
/// time instead of freezing the server.
const TICK_EVENT_BUDGET: u64 = 200_000;
/// How long one tick may keep the session to itself while a computer runs.
const TICK_WORK: Duration = Duration::from_millis(24);
/// How far behind real time the clock may fall and still make it up later.
/// A computer is busy in bursts; what a busy tick could not fit in, the
/// quiet ones after it can. Beyond this, the time is simply lost.
const CATCH_UP: Duration = Duration::from_millis(250);

pub struct Options {
    pub project: Option<PathBuf>,
    /// Whether a project file that does not exist may be started empty.
    pub create: bool,
    pub host: String,
    pub port: u16,
    pub paused: bool,
    pub web_dir: Option<PathBuf>,
}

/// The UI, compiled in so the binary is self-contained.
const ASSETS: &[(&str, &str, &str)] = &[
    (
        "index.html",
        "text/html; charset=utf-8",
        include_str!("../../../web/index.html"),
    ),
    (
        "style.css",
        "text/css; charset=utf-8",
        include_str!("../../../web/style.css"),
    ),
    (
        "board.css",
        "text/css; charset=utf-8",
        include_str!("../../../web/board.css"),
    ),
    (
        "pcb.css",
        "text/css; charset=utf-8",
        include_str!("../../../web/pcb.css"),
    ),
    (
        "export.js",
        "text/javascript; charset=utf-8",
        include_str!("../../../web/export.js"),
    ),
    (
        "pcb.js",
        "text/javascript; charset=utf-8",
        include_str!("../../../web/pcb.js"),
    ),
    (
        "app.js",
        "text/javascript; charset=utf-8",
        include_str!("../../../web/app.js"),
    ),
    (
        "api.js",
        "text/javascript; charset=utf-8",
        include_str!("../../../web/api.js"),
    ),
    (
        "view.js",
        "text/javascript; charset=utf-8",
        include_str!("../../../web/view.js"),
    ),
];

struct Hub {
    host: Host,
    /// Whether simulated time advances on its own.
    running: bool,
    /// Simulated seconds per real second while running.
    speed: f64,
    file: Option<PathBuf>,
    web_dir: Option<PathBuf>,
    updates: broadcast::Sender<Arc<str>>,
    /// What the last pushed state reflected, to push only real changes.
    pushed: Option<(u64, u64, u64, bool, u64)>,
    pushed_time: u64,
}

type Shared = Arc<Mutex<Hub>>;

fn lock(shared: &Shared) -> MutexGuard<'_, Hub> {
    shared
        .lock()
        .expect("a previous command panicked while holding the session")
}

impl Hub {
    fn state(&self) -> Json {
        let mut state = self.host.state();
        state["running"] = json!(self.running);
        state["speed"] = json!(self.speed);
        state["file"] = json!(self.file.as_ref().map(|path| path.display().to_string()));
        state
    }

    fn state_event(&self) -> String {
        json!({ "event": "state", "state": self.state() }).to_string()
    }

    /// Changes exactly when something in the pushed state does.
    fn stamp(&self) -> (u64, u64, u64, bool, u64) {
        (
            self.host.session().version(),
            self.host.session().sim().changes(),
            self.host.changes(),
            self.running,
            self.speed.to_bits(),
        )
    }

    /// Push the state to every client if anything in it changed.
    fn publish(&mut self) {
        let stamp = self.stamp();
        if self.pushed != Some(stamp) {
            self.pushed = Some(stamp);
            self.pushed_time = self.host.session().sim().time();
            // An error only means nobody is listening right now.
            let _ = self.updates.send(self.state_event().into());
        }
    }

    /// While the clock runs and nothing else changes, clients still want to
    /// see the time move.
    fn publish_time(&mut self) {
        let time = self.host.session().sim().time();
        if time != self.pushed_time {
            self.pushed_time = time;
            let event = json!({ "event": "time", "time_ps": time, "time": format_time(time) });
            let _ = self.updates.send(event.to_string().into());
        }
    }

    fn save_file(&self) -> Result<Json> {
        let Some(path) = &self.file else {
            return Err(Error::new(
                "no_file",
                "the server was started without a project file; use \"save\" and keep the text yourself",
            ));
        };
        std::fs::write(path, self.host.session().project().to_file_text())
            .map_err(|e| Error::new("io_error", format!("cannot write {}: {e}", path.display())))?;
        Ok(json!({ "file": path.display().to_string() }))
    }

    /// Run one command: the server's own three, or anything the core knows.
    fn execute(&mut self, request: Json) -> Result<Json> {
        let cmd = request
            .get("cmd")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string();
        match cmd.as_str() {
            "run" => {
                match request.get("speed") {
                    None | Some(Json::Null) => {}
                    Some(speed) => match speed.as_f64().filter(|s| s.is_finite() && *s > 0.0) {
                        Some(speed) => self.speed = speed,
                        None => {
                            return Err(Error::new(
                                "bad_value",
                                "run: speed is simulated seconds per real second, a positive number",
                            ));
                        }
                    },
                }
                self.running = true;
                Ok(json!({ "running": true, "speed": self.speed }))
            }
            "pause" => {
                self.running = false;
                Ok(json!({ "running": false }))
            }
            "save_file" => self.save_file(),
            _ => {
                let mut result = self.host.execute(request)?;
                match cmd.as_str() {
                    "state" => {
                        result = self.state();
                    }
                    "help" => {
                        let commands = &mut result["commands"];
                        commands["run"] = json!(
                            "Server only: let time advance on its own. Args: speed (simulated seconds per real second)."
                        );
                        commands["pause"] = json!(
                            "Server only: stop the clock, so time moves only on step / settle."
                        );
                        commands["save_file"] = json!(
                            "Server only: write the project back to the file it was opened from."
                        );
                    }
                    _ => {}
                }
                Ok(result)
            }
        }
    }

    /// Run a command given as text and return the reply envelope. A `"tag"`
    /// in the request is echoed in the reply so that a client with several
    /// requests in flight can pair them up. (Not `"id"`: that is an argument
    /// of several commands.)
    fn respond(&mut self, text: &str) -> String {
        let reply = match serde_json::from_str::<Json>(text) {
            Ok(mut request) => {
                let tag = request
                    .as_object_mut()
                    .and_then(|object| object.remove("tag"));
                let mut reply = envelope(self.execute(request));
                if let Some(tag) = tag {
                    reply["tag"] = tag;
                }
                reply
            }
            Err(e) => envelope(Err(Error::new(
                "bad_request",
                format!("the request is not valid JSON: {e}"),
            ))),
        };
        self.publish();
        reply.to_string()
    }
}

/// Advance the clock and push changes, forever.
async fn clock(shared: Shared) {
    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last = Instant::now();
    let mut ticks: u32 = 0;
    // Simulated picoseconds that have been due for longer than a tick.
    let mut owed: f64 = 0.0;
    loop {
        ticker.tick().await;
        let now = Instant::now();
        // Cap the step so a stalled process does not lurch forward.
        let elapsed = now.duration_since(last).min(Duration::from_millis(100));
        last = now;
        ticks = ticks.wrapping_add(1);

        let mut hub = lock(&shared);
        if hub.running {
            let per_second = hub.speed * 1e12;
            owed = (owed + elapsed.as_secs_f64() * per_second)
                .min(CATCH_UP.as_secs_f64() * per_second);
            let before = hub.host.session().sim().time();
            let until = before.saturating_add(owed as u64);
            hub.host
                .advance(until, TICK_EVENT_BUDGET, Some(now + TICK_WORK));
            owed -= (hub.host.session().sim().time() - before) as f64;
        } else {
            owed = 0.0;
        }
        hub.publish();
        if ticks % 8 == 0 {
            hub.publish_time();
        }
    }
}

async fn command(State(shared): State<Shared>, body: String) -> Response {
    let reply = lock(&shared).respond(&body);
    ([(header::CONTENT_TYPE, "application/json")], reply).into_response()
}

/// The picture on a screen, as bytes: `width` x `height` pixels of four
/// bytes each (red, green, blue, 255), the top row first. The JSON command
/// `screen` gives the same picture in base64; a browser that redraws it
/// several times a second is better off without that.
///
/// `?seen=<frame>` asks only for a picture other than the one already had:
/// 200 with a new picture (its checksum in `X-Frame`), 304 if it has not
/// changed, 204 if the screen has nothing to show.
async fn screen(
    State(shared): State<Shared>,
    Path(id): Path<String>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let frame = lock(&shared).host.frame(&id);
    match frame {
        Err(e) => {
            let status = match e.code {
                "unknown_part" => StatusCode::NOT_FOUND,
                _ => StatusCode::BAD_REQUEST,
            };
            (
                status,
                [(header::CONTENT_TYPE, "application/json")],
                envelope(Err(e)).to_string(),
            )
                .into_response()
        }
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Ok(Some(frame)) => {
            let checksum = format!("{:016x}", frame.checksum);
            if query.get("seen") == Some(&checksum) {
                return StatusCode::NOT_MODIFIED.into_response();
            }
            (
                [
                    (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                    (header::CACHE_CONTROL, "no-store".to_string()),
                    (header::HeaderName::from_static("x-frame"), checksum),
                    (
                        header::HeaderName::from_static("x-width"),
                        frame.width.to_string(),
                    ),
                    (
                        header::HeaderName::from_static("x-height"),
                        frame.height.to_string(),
                    ),
                    (header::HeaderName::from_static("x-source"), frame.source),
                ],
                frame.rgba,
            )
                .into_response()
        }
    }
}

async fn websocket(State(shared): State<Shared>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| client(socket, shared))
}

async fn client(mut socket: WebSocket, shared: Shared) {
    let (mut updates, hello) = {
        let hub = lock(&shared);
        (hub.updates.subscribe(), hub.state_event())
    };
    if socket.send(Message::Text(hello.into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    let reply = lock(&shared).respond(text.as_str());
                    if socket.send(Message::Text(reply.into())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            update = updates.recv() => {
                let text = match update {
                    Ok(text) => text.to_string(),
                    // This client was too slow and missed some pushes. Each
                    // one is a complete state, so just send the current one.
                    Err(RecvError::Lagged(_)) => lock(&shared).state_event(),
                    Err(RecvError::Closed) => break,
                };
                if socket.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
        }
    }
}

async fn asset(State(shared): State<Shared>, path: Option<Path<String>>) -> Response {
    let name = path.map_or_else(|| "index.html".to_string(), |Path(path)| path);
    let Some((name, content_type, built_in)) =
        ASSETS.iter().find(|(asset, ..)| *asset == name).copied()
    else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    // Only names from the fixed list above ever reach the file system.
    let web_dir = lock(&shared).web_dir.clone();
    let body = match web_dir {
        // A few small local files: a blocking read is fine here.
        Some(dir) => match std::fs::read_to_string(dir.join(name)) {
            Ok(text) => text,
            Err(e) => return (StatusCode::NOT_FOUND, format!("{name}: {e}")).into_response(),
        },
        None => built_in.to_string(),
    };
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

/// Browsers let any web page talk to a server on localhost, so the API
/// refuses requests that a page from somewhere else caused.
///
/// * If the browser says where the request came from (`Origin`), that must
///   be this very server. Tools that are not browsers (curl, the Python
///   client) send no `Origin` and are let in.
/// * The `Host` must be one of the server's own addresses. That stops DNS
///   rebinding, where a page on some other name makes that name resolve to
///   127.0.0.1 and so looks same-origin to the first check. `None` (the
///   server was told to listen beyond loopback) skips this check.
async fn local_requests_only(
    State(own_hosts): State<Arc<Option<Vec<String>>>>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    let header_text = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let host = header_text(header::HOST);
    if let Some(own_hosts) = own_hosts.as_ref() {
        let ours =
            host.is_some_and(|host| own_hosts.iter().any(|own| own.eq_ignore_ascii_case(host)));
        if !ours {
            return (
                StatusCode::FORBIDDEN,
                "this server only answers to its own address",
            )
                .into_response();
        }
    }
    if let Some(origin) = header_text(header::ORIGIN) {
        let origin_host = origin.split_once("://").map_or(origin, |(_, rest)| rest);
        if host != Some(origin_host) {
            return (
                StatusCode::FORBIDDEN,
                "cross-origin requests are not allowed",
            )
                .into_response();
        }
    }
    next.run(request).await
}

pub fn serve(options: Options) -> std::result::Result<(), String> {
    let session = match &options.project {
        Some(path) if path.exists() => {
            let session = crate::open(path)?;
            let parts = session.project().parts.len();
            println!("opened {}: {parts} parts", path.display());
            session
        }
        Some(path) if options.create => {
            println!(
                "{} does not exist yet; it will be created when you save",
                path.display()
            );
            highball_core::Session::default()
        }
        // A mistyped path, or the right path from the wrong directory, must
        // not quietly turn into an empty board.
        Some(path) => {
            let from = match std::env::current_dir() {
                Ok(dir) if path.is_relative() => format!(" (looked in {})", dir.display()),
                _ => String::new(),
            };
            return Err(format!(
                "{}: no such file{from}. To start an empty board that is saved there, add --new",
                path.display()
            ));
        }
        None => highball_core::Session::default(),
    };
    let mut host = Host::new(session);
    // Firmware that the project names is looked for next to the project.
    let beside = options.project.as_deref().and_then(std::path::Path::parent);
    host.set_dir(beside.map(|dir| match dir.as_os_str().is_empty() {
        true => PathBuf::from("."),
        false => dir.to_path_buf(),
    }));
    // By its whole path, by which the page tells one project from another.
    let file = options.project.as_ref();
    let file = file.map(|path| std::path::absolute(path).unwrap_or_else(|_| path.clone()));
    let (updates, _) = broadcast::channel(64);
    let mut hub = Hub {
        host,
        running: !options.paused,
        speed: 1.0,
        file,
        web_dir: options.web_dir.clone(),
        updates,
        pushed: None,
        pushed_time: 0,
    };
    // Every client is sent the state when it connects, so there is nothing
    // to push until something changes.
    hub.pushed = Some(hub.stamp());
    let shared: Shared = Arc::new(Mutex::new(hub));

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the async runtime: {e}"))?;
    runtime.block_on(async move {
        let address = format!("{}:{}", options.host, options.port);
        let listener = tokio::net::TcpListener::bind(&address)
            .await
            .map_err(|e| format!("cannot listen on {address}: {e}"))?;
        let local: SocketAddr = listener.local_addr().map_err(|e| e.to_string())?;

        let own_hosts = local.ip().is_loopback().then(|| {
            let port = local.port();
            let mut hosts: Vec<String> = ["127.0.0.1", "localhost", "[::1]"]
                .iter()
                .map(|name| format!("{name}:{port}"))
                .collect();
            if port == 80 {
                // Browsers leave the default port out of `Host`.
                hosts.extend(["127.0.0.1", "localhost", "[::1]"].map(String::from));
            }
            hosts
        });
        if own_hosts.is_none() {
            println!("warning: listening beyond this machine; anyone who can reach {local} can edit the board");
        }
        let api = Router::new()
            .route("/api/command", post(command))
            .route("/api/ws", get(websocket))
            .route("/api/screen/{id}", get(screen))
            .layer(middleware::from_fn_with_state(Arc::new(own_hosts), local_requests_only));
        let app = Router::new()
            .route("/", get(asset))
            .route("/{name}", get(asset))
            .merge(api)
            .with_state(Arc::clone(&shared));

        println!("highball is serving http://{local}");
        println!("  browser UI:  http://{local}/");
        println!(
            "  command API: POST http://{local}/api/command   (try {{\"cmd\": \"help\"}})"
        );
        println!("  Python:      highball.attach(\"http://{local}\")");
        tokio::spawn(clock(shared));
        // Stop at once when asked to. (A graceful shutdown would wait for
        // every connection to close, and an open browser tab never closes
        // its own.) Returning from here is what stops the computers and
        // clears up after them.
        let asked = asked_to_stop()?;
        tokio::select! {
            served = async { axum::serve(listener, app).await } => served.map_err(|e| e.to_string()),
            _ = asked => Ok(()),
        }
    })
}

/// Resolves when the server is asked to stop: by Ctrl+C, by `kill`, or by
/// its terminal going away. Left to themselves the last two would end the
/// process on the spot, with its simulators still running and their files
/// still there.
fn asked_to_stop() -> std::result::Result<impl Future<Output = ()>, String> {
    use tokio::signal::unix::{SignalKind, signal};
    /// Whether the signal is set to be ignored, as `nohup` sets a hangup:
    /// then that is how it stays.
    fn ignored(signal: libc::c_int) -> bool {
        // SAFETY: with no new action given, this only reads the current
        // one, into a structure that is all zeros until then.
        unsafe {
            let mut current: libc::sigaction = std::mem::zeroed();
            libc::sigaction(signal, std::ptr::null(), &mut current) == 0
                && current.sa_sigaction == libc::SIG_IGN
        }
    }
    let listen =
        |kind: SignalKind| signal(kind).map_err(|e| format!("cannot wait for signals: {e}"));
    let mut interrupt = listen(SignalKind::interrupt())?;
    let mut terminate = listen(SignalKind::terminate())?;
    let mut hangup = match ignored(libc::SIGHUP) {
        true => None,
        false => Some(listen(SignalKind::hangup())?),
    };
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
            _ = async {
                match &mut hangup {
                    Some(hangup) => { hangup.recv().await; }
                    None => std::future::pending().await,
                }
            } => {}
        }
    })
}
