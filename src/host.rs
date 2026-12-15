//! The same local API powers WebView2 and the headless integration tests.
use crate::{guide, monitor, voice};
use serde_json::{json, Value};
use skyrise::{
    app_server, flash, planner,
    session::{Input, Reply, Sessions},
};
use std::{
    io::Read,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
};
use tiny_http::{Header, Method, Request, Response, Server};

pub struct Host {
    pub url: String,
    server: Server,
    state: Arc<State>,
}
struct State {
    origin: String,
    token: String,
    sessions: Arc<Sessions>,
    voice: bool,
    cli: bool,
    api: bool,
    jobs: AtomicUsize,
}
fn header(req: &Request, name: &str) -> String {
    req.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_owned())
        .unwrap_or_default()
}
fn response(req: Request, status: u16, kind: &str, body: impl Into<String>) {
    let mut res = Response::from_data(body.into().into_bytes()).with_status_code(status);
    let csp = concat!(
        "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; ",
        "object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"
    );
    for (key, val) in [
        ("Content-Type", kind),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Frame-Options", "DENY"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("Content-Security-Policy", csp),
    ] {
        res.add_header(Header::from_bytes(key.as_bytes(), val.as_bytes()).unwrap());
    }
    let _ = req.respond(res);
}
fn api_response(req: Request, r: Reply) {
    let obj = r.unwrap_or_else(|e| json!({"error":e}));
    response(req, 200, "application/json; charset=utf-8", obj.to_string())
}
fn reject(req: Request, code: u16) {
    response(req, code, "text/plain; charset=utf-8", "Request rejected")
}

impl Host {
    pub fn new(port: u16) -> Result<Self, String> {
        let server = Server::http(("127.0.0.1", port)).map_err(|e| e.to_string())?;
        let url = format!("http://{}", server.server_addr());
        let mut entropy = [0u8; 16];
        getrandom::fill(&mut entropy).map_err(|e| e.to_string())?;
        let token = format!("{:032x}", u128::from_le_bytes(entropy));
        let state = Arc::new(State {
            origin: url.clone(),
            token,
            sessions: Arc::new(Sessions::default()),
            voice: voice::available(),
            cli: planner::cli_binary().is_some(),
            api: flash::configured(),
            jobs: AtomicUsize::new(0),
        });
        Ok(Self { url, server, state })
    }
    pub fn run(self) {
        for req in self.server.incoming_requests() {
            let state = self.state.clone();
            // Keep a few dispatch slots free for a stop, even during slow model calls.
            let limit = if matches!(req.url(), "/stop" | "/reset" | "/watch/stop") {
                28
            } else {
                24
            };
            if state.jobs.fetch_add(1, Ordering::AcqRel) >= limit {
                state.jobs.fetch_sub(1, Ordering::AcqRel);
                reject(req, 503);
                continue;
            }
            thread::spawn(move || {
                state.handle(req);
                state.jobs.fetch_sub(1, Ordering::AcqRel);
            });
        }
    }
}
impl State {
    fn handle(&self, mut req: Request) {
        if format!("http://{}", header(&req, "Host")) != self.origin {
            return reject(req, 403);
        }
        let path = req.url().to_owned();
        if req.method() == &Method::Get {
            match path.as_str() {
                "/" => response(
                    req,
                    200,
                    "text/html; charset=utf-8",
                    include_str!("../ui/index.html").replace("@TOKEN@", &self.token),
                ),
                "/app.css" => response(
                    req,
                    200,
                    "text/css; charset=utf-8",
                    include_str!("../ui/app.css"),
                ),
                "/app.js" => response(
                    req,
                    200,
                    "text/javascript; charset=utf-8",
                    include_str!("../ui/app.js"),
                ),
                "/window-panel.js" => response(
                    req,
                    200,
                    "text/javascript; charset=utf-8",
                    include_str!("../ui/window-panel.js"),
                ),
                "/mark.svg" => response(req, 200, "image/svg+xml", include_str!("../ui/mark.svg")),
                "/capabilities" => api_response(
                    req,
                    Ok(json!({
                        "voice": self.voice, "guide": guide::available(), "watch": monitor::available(),
                        "server": self.cli, "cli": self.cli, "api": self.api, "model": flash::MODEL,
                        "version": env!("CARGO_PKG_VERSION")
                    })),
                ),
                _ => reject(req, 404),
            }
            return;
        }
        if req.method() != &Method::Post
            || header(&req, "Origin") != self.origin
            || header(&req, "X-SkyRise") != self.token
            || header(&req, "Content-Type") != "application/json"
        {
            return reject(req, 403);
        }
        if req.body_length().is_none_or(|n| n > 32768) {
            return reject(req, 413);
        }
        let mut data = Vec::new();
        if req.as_reader().take(32769).read_to_end(&mut data).is_err() || data.len() > 32768 {
            return reject(req, 400);
        }
        let Ok(i) = serde_json::from_slice::<Input>(&data) else {
            return reject(req, 400);
        };
        let result: Result<Value, String> = match path.as_str() {
            "/plan" => self.sessions.plan(&i),
            "/reset" => self.sessions.begin(&i).map(|_| {
                app_server::reset(&i.client);
                json!({"reset":true})
            }),
            "/watch/start" if monitor::available() => self
                .sessions
                .begin(&i)
                .and_then(|flag| monitor::start(&i, flag)),
            "/watch/poll" => self
                .sessions
                .check_current(&i)
                .and_then(|_| monitor::poll(&i)),
            "/watch/prepare" => self
                .sessions
                .check_current(&i)
                .and_then(|_| monitor::prepare(&i)),
            "/watch/apply" => self
                .sessions
                .check_current(&i)
                .and_then(|_| monitor::apply(&i)),
            "/watch/stop" => self.sessions.stop_watch(&i).map(|_| {
                let _ = monitor::stop(&i);
                json!({"stopped":true})
            }),
            "/confirm" => self.sessions.confirm(&i),
            "/stop" => self.sessions.begin(&i).map(|_| json!({"stopped":true})),
            "/guide" if guide::available() => self
                .sessions
                .begin(&i)
                .and_then(|flag| guide::find(&i.text, flag)),
            "/voice/start" if self.voice => self.sessions.begin(&i).and_then(|flag| {
                voice::listen(self.sessions.clone(), i, flag).map(|_| json!({"started":true}))
            }),
            "/voice/poll" => self.sessions.voice_get(&i),
            _ => return reject(req, 404),
        };
        api_response(req, result)
    }
}
