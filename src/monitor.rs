//! Optional Windows control watch host. Only fixed control metadata leaves the helper.
use serde_json::{json, Map, Value};
use skyrise::{
    planner::background,
    session::{Flag, Input, Reply},
};
use std::{
    env,
    io::{self, BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_NAME_CHARS: usize = 60;
const MAX_LINE: usize = 4096;
const MAX_WATCH: Duration = Duration::from_secs(65);
const TICKET_TTL: Duration = Duration::from_secs(10);
const OBSERVATION_TTL: Duration = Duration::from_secs(3);
const IDLE_TIMEOUT: Duration = Duration::from_secs(5);
const APPLY_TIMEOUT: Duration = Duration::from_secs(10);
const DRIVER_TICK: Duration = Duration::from_millis(20);
const READER_GRACE: Duration = Duration::from_millis(500);

const ERR_NO_WATCH: &str = "当前没有正在运行的窗口监视。";
const ERR_STALE: &str = "确认已失效，请重新确认。";
const ERR_BUSY: &str = "已有窗口监视正在运行。";
const ERR_NAME: &str = "请输入 1 至 60 个字符的控件名。";
const ERR_HELPER: &str = "当前系统未安装窗口监视组件。";
const ERR_SPAWN: &str = "无法启动窗口监视。";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObsState {
    Selecting,
    Found,
    Missing,
    Ambiguous,
    Unsupported,
    Error,
    Ended,
    Applied,
    Stale,
    Unknown,
}

impl ObsState {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "selecting" => Self::Selecting,
            "found" => Self::Found,
            "missing" => Self::Missing,
            "ambiguous" => Self::Ambiguous,
            "unsupported" => Self::Unsupported,
            "error" => Self::Error,
            "ended" => Self::Ended,
            "applied" => Self::Applied,
            "stale" => Self::Stale,
            "unknown" => Self::Unknown,
            _ => return None,
        })
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Selecting => "selecting",
            Self::Found => "found",
            Self::Missing => "missing",
            Self::Ambiguous => "ambiguous",
            Self::Unsupported => "unsupported",
            Self::Error => "error",
            Self::Ended => "ended",
            Self::Applied => "applied",
            Self::Stale => "stale",
            Self::Unknown => "unknown",
        }
    }

    fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Unsupported
                | Self::Error
                | Self::Ended
                | Self::Applied
                | Self::Stale
                | Self::Unknown
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Button,
    Menu,
    Tab,
    Checkbox,
    Radio,
    Link,
}

impl Kind {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "button" => Self::Button,
            "menu" => Self::Menu,
            "tab" => Self::Tab,
            "checkbox" => Self::Checkbox,
            "radio" => Self::Radio,
            "link" => Self::Link,
            _ => return None,
        })
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Button => "button",
            Self::Menu => "menu",
            Self::Tab => "tab",
            Self::Checkbox => "checkbox",
            Self::Radio => "radio",
            Self::Link => "link",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Checked {
    Absent,
    Null,
    Bool(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Observation {
    state: ObsState,
    rev: u64,
    kind: Option<Kind>,
    checked: Checked,
    can_toggle: Option<bool>,
}

impl Observation {
    fn selecting() -> Self {
        Self {
            state: ObsState::Selecting,
            rev: 0,
            kind: None,
            checked: Checked::Absent,
            can_toggle: None,
        }
    }

    fn terminal(state: ObsState, rev: u64) -> Self {
        Self {
            state,
            rev,
            kind: None,
            checked: Checked::Absent,
            can_toggle: None,
        }
    }

    fn eligible(&self) -> bool {
        self.state == ObsState::Found
            && self.kind == Some(Kind::Checkbox)
            && matches!(self.checked, Checked::Bool(_))
            && self.can_toggle == Some(true)
    }

    fn checked_value(&self) -> Option<bool> {
        match self.checked {
            Checked::Bool(value) => Some(value),
            Checked::Absent | Checked::Null => None,
        }
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("state".into(), self.state.as_str().into());
        out.insert("rev".into(), self.rev.into());
        if let Some(kind) = self.kind {
            out.insert("kind".into(), kind.as_str().into());
        }
        match self.checked {
            Checked::Absent => {}
            Checked::Null => {
                out.insert("checked".into(), Value::Null);
            }
            Checked::Bool(value) => {
                out.insert("checked".into(), value.into());
            }
        }
        if let Some(value) = self.can_toggle {
            out.insert("canToggle".into(), value.into());
        }
        Value::Object(out)
    }
}

fn parse_observation(line: &[u8]) -> Result<Observation, ()> {
    let value: Value = serde_json::from_slice(line).map_err(|_| ())?;
    let object = value.as_object().ok_or(())?;
    let state = object
        .get("state")
        .and_then(Value::as_str)
        .and_then(ObsState::parse)
        .ok_or(())?;
    let rev = object.get("rev").and_then(Value::as_u64).ok_or(())?;
    let kind = match object.get("kind") {
        None => None,
        Some(Value::String(value)) => Some(Kind::parse(value).ok_or(())?),
        _ => return Err(()),
    };
    let checked = match object.get("checked") {
        None => Checked::Absent,
        Some(Value::Null) => Checked::Null,
        Some(Value::Bool(value)) => Checked::Bool(*value),
        _ => return Err(()),
    };
    let can_toggle = match object.get("canToggle") {
        None => None,
        Some(Value::Bool(value)) => Some(*value),
        _ => return Err(()),
    };
    Ok(Observation {
        state,
        rev,
        kind,
        checked,
        can_toggle,
    })
}

fn control_name(raw: &str) -> Result<&str, String> {
    let name = raw.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(|c| c.is_control() || c == '\u{feff}')
    {
        return Err(ERR_NAME.into());
    }
    Ok(name)
}

fn random_ticket() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "无法生成确认凭据。".to_string())?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Active,
    Applying {
        rev: u64,
        since: Instant,
        expect_checked: bool,
    },
    Terminal,
}

struct Pending {
    ticket: String,
    rev: u64,
    checked: bool,
    expires: Instant,
}

struct Core {
    flag: Flag,
    started: Instant,
    updated: Instant,
    observation: Observation,
    pending: Option<Pending>,
    phase: Phase,
    toggle_sent: bool,
}

impl Core {
    fn new(flag: Flag, now: Instant) -> Self {
        Self {
            flag,
            started: now,
            updated: now,
            observation: Observation::selecting(),
            pending: None,
            phase: Phase::Active,
            toggle_sent: false,
        }
    }

    fn terminated(&self) -> bool {
        self.phase == Phase::Terminal
    }

    fn toggle_sent(&self) -> bool {
        self.toggle_sent
    }

    fn finish(&mut self, active: ObsState, applying: ObsState) {
        self.pending = None;
        match self.phase {
            Phase::Terminal => {}
            Phase::Applying { rev, .. } => {
                self.observation = Observation::terminal(applying, rev);
                self.phase = Phase::Terminal;
            }
            Phase::Active => {
                self.observation = Observation::terminal(active, self.observation.rev);
                self.phase = Phase::Terminal;
            }
        }
    }

    fn cancel(&mut self) -> bool {
        if self.terminated() {
            self.pending = None;
            return false;
        }
        self.finish(ObsState::Ended, ObsState::Unknown);
        true
    }

    fn timeout(&mut self) {
        if !self.terminated() {
            self.finish(ObsState::Ended, ObsState::Unknown);
        }
    }

    fn on_eof(&mut self) {
        if !self.terminated() {
            self.finish(ObsState::Ended, ObsState::Unknown);
        }
    }

    fn read_failure(&mut self) {
        if !self.terminated() {
            self.finish(ObsState::Error, ObsState::Unknown);
        }
    }

    fn expire_if_needed(&mut self, now: Instant) -> bool {
        if self.terminated() {
            return false;
        }
        let apply_expired = matches!(self.phase, Phase::Applying { since, .. }
            if now.saturating_duration_since(since) >= APPLY_TIMEOUT);
        let watch_expired = now.saturating_duration_since(self.started) >= MAX_WATCH;
        let idle_expired = now.saturating_duration_since(self.updated) >= IDLE_TIMEOUT;
        if apply_expired || watch_expired || idle_expired {
            self.timeout();
            return true;
        }
        false
    }

    fn ingest(&mut self, parsed: Result<Observation, ()>, now: Instant) -> bool {
        if self.terminated() {
            return true;
        }
        let obs = match parsed {
            Ok(obs) => obs,
            Err(()) => {
                self.read_failure();
                return true;
            }
        };
        if obs.state.is_terminal() {
            self.ingest_terminal(obs, now);
            return true;
        }
        if obs.rev < self.observation.rev {
            self.read_failure();
            return true;
        }
        if obs == self.observation {
            self.updated = now;
            return false;
        }
        if obs.rev == self.observation.rev {
            self.read_failure();
            return true;
        }
        self.pending = None;
        self.observation = obs;
        self.updated = now;
        false
    }

    fn ingest_terminal(&mut self, obs: Observation, now: Instant) {
        self.pending = None;
        self.updated = now;
        match self.phase {
            Phase::Applying {
                rev,
                expect_checked,
                ..
            } => {
                self.observation = match obs.state {
                    ObsState::Applied
                        if self.toggle_sent
                            && obs.rev == rev.saturating_add(1)
                            && obs.kind == Some(Kind::Checkbox)
                            && obs.can_toggle == Some(false)
                            && obs.checked == Checked::Bool(expect_checked) =>
                    {
                        obs
                    }
                    ObsState::Stale | ObsState::Unknown => obs,
                    ObsState::Error | ObsState::Ended | ObsState::Applied => {
                        Observation::terminal(ObsState::Unknown, rev)
                    }
                    _ => Observation::terminal(ObsState::Unknown, rev),
                };
                self.phase = Phase::Terminal;
            }
            Phase::Active => {
                self.observation = if obs.state == ObsState::Applied {
                    Observation::terminal(ObsState::Error, obs.rev)
                } else {
                    obs
                };
                self.phase = Phase::Terminal;
            }
            Phase::Terminal => {}
        }
    }

    fn snapshot(&self) -> Value {
        match self.phase {
            Phase::Applying { rev, .. } => json!({"state":"applying","rev":rev}),
            Phase::Active | Phase::Terminal => self.observation.to_json(),
        }
    }
}

impl Core {
    fn prepare(&mut self, version: u64, now: Instant) -> Result<(String, u64, bool), String> {
        if self.flag.load(Ordering::Acquire) {
            self.cancel();
            return Err(ERR_STALE.into());
        }
        if self.phase != Phase::Active {
            return Err("当前状态不能确认。".into());
        }
        if now.saturating_duration_since(self.updated) > OBSERVATION_TTL {
            self.pending = None;
            return Err("窗口观察已过期，请重试。".into());
        }
        if self.observation.rev != version {
            self.pending = None;
            return Err(ERR_STALE.into());
        }
        if !self.observation.eligible() {
            self.pending = None;
            return Err("当前控件不能执行此操作。".into());
        }
        let Some(checked) = self.observation.checked_value() else {
            self.pending = None;
            return Err("当前控件不能执行此操作。".into());
        };
        self.pending = None;
        let ticket = random_ticket()?;
        let rev = self.observation.rev;
        self.pending = Some(Pending {
            ticket: ticket.clone(),
            rev,
            checked,
            expires: now + TICKET_TTL,
        });
        if self.flag.load(Ordering::Acquire) {
            self.cancel();
            return Err(ERR_STALE.into());
        }
        Ok((ticket, rev, checked))
    }

    fn apply(&mut self, version: u64, ticket: &str, now: Instant) -> Result<u64, String> {
        if self.flag.load(Ordering::Acquire) {
            self.cancel();
            return Err(ERR_STALE.into());
        }
        if self.phase != Phase::Active {
            return Err(ERR_STALE.into());
        }
        let Some(pending) = self.pending.as_ref() else {
            return Err(ERR_STALE.into());
        };
        if pending.ticket != ticket || pending.rev != version || version != self.observation.rev {
            return Err(ERR_STALE.into());
        }
        if now >= pending.expires {
            self.pending = None;
            return Err("确认已过期，请重新确认。".into());
        }
        if now.saturating_duration_since(self.updated) > OBSERVATION_TTL {
            self.pending = None;
            return Err("窗口观察已过期，请重新确认。".into());
        }
        if !self.observation.eligible() {
            self.pending = None;
            return Err("控件状态已变化，请重新确认。".into());
        }
        if self.flag.load(Ordering::Acquire) {
            self.pending = None;
            self.cancel();
            return Err(ERR_STALE.into());
        }
        let pending = self.pending.take().ok_or(ERR_STALE)?;
        let rev = pending.rev;
        self.phase = Phase::Applying {
            rev,
            since: now,
            expect_checked: !pending.checked,
        };
        Ok(rev)
    }

    fn authorize_toggle(&mut self, rev: u64, now: Instant) -> bool {
        if self.toggle_sent || self.flag.load(Ordering::Acquire) {
            return false;
        }
        let Phase::Applying { rev: applying, .. } = self.phase else {
            return false;
        };
        if applying != rev
            || self.observation.rev != rev
            || !self.observation.eligible()
            || now.saturating_duration_since(self.updated) > OBSERVATION_TTL
        {
            return false;
        }
        self.toggle_sent = true;
        true
    }

    fn reject_toggle(&mut self, rev: u64) {
        if matches!(self.phase, Phase::Applying { rev: applying, .. } if applying == rev) {
            let current = self.observation.rev;
            self.observation = Observation::terminal(ObsState::Stale, current);
            self.phase = Phase::Terminal;
            self.pending = None;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Toggle(u64),
}

#[derive(Clone)]
struct Watch {
    client: String,
    seq: u64,
    flag: Flag,
    core: Arc<Mutex<Core>>,
    child: Option<Arc<Mutex<Child>>>,
    control: mpsc::Sender<Control>,
}

impl Watch {
    fn matches(&self, input: &Input) -> bool {
        self.client == input.client && self.seq == input.seq
    }

    fn kill(&self) {
        if let Some(child) = &self.child {
            if let Ok(mut child) = child.lock() {
                let _ = child.kill();
            }
        }
    }

    fn settle(&self, now: Instant) -> bool {
        let terminal = match self.core.lock() {
            Ok(mut core) => {
                if self.flag.load(Ordering::Acquire) {
                    core.cancel();
                }
                core.expire_if_needed(now);
                core.terminated()
            }
            Err(_) => true,
        };
        if terminal {
            self.kill();
        }
        terminal
    }
}

#[derive(Default)]
struct Hub {
    slot: Mutex<Option<Watch>>,
}

static HUB: OnceLock<Hub> = OnceLock::new();

fn hub() -> &'static Hub {
    HUB.get_or_init(Hub::default)
}

impl Hub {
    fn find(&self, input: &Input) -> Result<Watch, String> {
        let slot = self.slot.lock().map_err(|_| ERR_NO_WATCH.to_string())?;
        slot.as_ref()
            .filter(|watch| watch.matches(input))
            .cloned()
            .ok_or_else(|| ERR_NO_WATCH.to_string())
    }

    fn start_with<F>(&self, launch: F) -> Reply
    where
        F: FnOnce() -> Result<Watch, String>,
    {
        let mut slot = self.slot.lock().map_err(|_| ERR_NO_WATCH.to_string())?;
        if let Some(old) = slot.as_ref() {
            if !old.settle(Instant::now()) {
                return Err(ERR_BUSY.into());
            }
            old.kill();
        }
        let watch = launch()?;
        *slot = Some(watch);
        Ok(json!({"state":"selecting","rev":0}))
    }

    fn poll(&self, input: &Input) -> Reply {
        let watch = self.find(input)?;
        let now = Instant::now();
        let (reply, kill) = {
            let mut core = watch.core.lock().map_err(|_| ERR_NO_WATCH.to_string())?;
            let mut kill = false;
            if watch.flag.load(Ordering::Acquire) {
                kill |= core.cancel();
            }
            kill |= core.expire_if_needed(now);
            (core.snapshot(), kill)
        };
        if kill {
            watch.kill();
        }
        Ok(reply)
    }

    fn prepare(&self, input: &Input) -> Reply {
        let watch = self.find(input)?;
        let now = Instant::now();
        let (result, kill) = {
            let mut core = watch.core.lock().map_err(|_| ERR_NO_WATCH.to_string())?;
            if watch.flag.load(Ordering::Acquire) {
                core.cancel();
                (Err(ERR_STALE.to_string()), true)
            } else if core.expire_if_needed(now) {
                (Err("窗口观察已过期，请重试。".to_string()), true)
            } else {
                let result = core.prepare(input.version, now);
                if watch.flag.load(Ordering::Acquire) {
                    core.cancel();
                    (Err(ERR_STALE.to_string()), true)
                } else {
                    (result, false)
                }
            }
        };
        if kill {
            watch.kill();
        }
        let (ticket, rev, checked) = result?;
        if watch.flag.load(Ordering::Acquire) {
            if let Ok(mut core) = watch.core.lock() {
                core.cancel();
            }
            watch.kill();
            return Err(ERR_STALE.into());
        }
        Ok(json!({"ticket":ticket,"rev":rev,"checked":checked}))
    }

    fn apply(&self, input: &Input) -> Reply {
        let watch = self.find(input)?;
        let now = Instant::now();
        let (result, kill) = {
            let mut core = watch.core.lock().map_err(|_| ERR_NO_WATCH.to_string())?;
            if watch.flag.load(Ordering::Acquire) {
                core.cancel();
                (Err(ERR_STALE.to_string()), true)
            } else if core.expire_if_needed(now) {
                (Err("窗口状态已过期，请重新确认。".to_string()), true)
            } else {
                let result = core.apply(input.version, &input.ticket, now);
                if watch.flag.load(Ordering::Acquire) {
                    core.cancel();
                    (Err(ERR_STALE.to_string()), true)
                } else {
                    (result, false)
                }
            }
        };
        if kill {
            watch.kill();
        }
        let rev = result?;
        if watch.flag.load(Ordering::Acquire) {
            if let Ok(mut core) = watch.core.lock() {
                core.cancel();
            }
            watch.kill();
            return Err(ERR_STALE.into());
        }
        match watch.control.send(Control::Toggle(rev)) {
            Ok(()) => Ok(json!({"state":"applying","rev":rev})),
            Err(_) => {
                if let Ok(mut core) = watch.core.lock() {
                    core.read_failure();
                }
                watch.kill();
                Err("窗口监视已结束，无法执行操作。".into())
            }
        }
    }

    fn stop(&self, input: &Input) -> Reply {
        let watch = self.find(input)?;
        if let Ok(mut core) = watch.core.lock() {
            core.cancel();
        }
        watch.kill();
        Ok(json!({"stopped":true}))
    }
}

fn helper() -> Option<PathBuf> {
    let path = env::current_exe().ok()?.with_file_name("skyrise-guide.exe");
    (cfg!(windows) && path.is_file()).then_some(path)
}

pub fn available() -> bool {
    helper().is_some()
}

pub fn start(input: &Input, flag: Flag) -> Reply {
    let name = control_name(&input.text)?;
    let path = helper().ok_or_else(|| ERR_HELPER.to_string())?;
    hub().start_with(|| spawn_watch(input, flag, path, name))
}

pub fn poll(input: &Input) -> Reply {
    hub().poll(input)
}

pub fn prepare(input: &Input) -> Reply {
    hub().prepare(input)
}

pub fn apply(input: &Input) -> Reply {
    hub().apply(input)
}

pub fn stop(input: &Input) -> Reply {
    hub().stop(input)
}

fn spawn_watch(input: &Input, flag: Flag, path: PathBuf, name: &str) -> Result<Watch, String> {
    let started = Instant::now();
    let mut cmd = Command::new(path);
    background(&mut cmd);
    let mut child = cmd
        .arg("--watch")
        .env("SKYRISE_HOST_PID", std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ERR_SPAWN.to_string())?;
    let job = skyrise::child_job::ChildJob::attach(&mut child)
        .map_err(|_| "无法托管窗口监视进程。".to_string())?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        drop(job);
        return Err("无法连接窗口监视进程。".into());
    };
    let sent = stdin
        .write_all(name.as_bytes())
        .and_then(|_| stdin.write_all(b"\n"))
        .and_then(|_| stdin.flush());
    if sent.is_err() {
        drop(stdin);
        drop(stdout);
        let _ = child.kill();
        let _ = child.wait();
        drop(job);
        return Err("无法发送控件名。".into());
    }
    let child = Arc::new(Mutex::new(child));
    let core = Arc::new(Mutex::new(Core::new(flag.clone(), started)));
    let (control, receiver) = mpsc::channel();
    let reader_done = Arc::new(AtomicBool::new(false));
    let child_driver = child.clone();
    let core_driver = core.clone();
    let flag_driver = flag.clone();
    let done_driver = reader_done.clone();
    let driver = thread::Builder::new()
        .name("skyrise-monitor-driver".into())
        .spawn(move || {
            drive(
                child_driver,
                Some(stdin),
                job,
                core_driver,
                flag_driver,
                receiver,
                done_driver,
            )
        });
    if driver.is_err() {
        if let Ok(mut core) = core.lock() {
            core.read_failure();
        }
        if let Ok(mut child) = child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        drop(stdout);
        return Err("无法启动窗口监视线程。".into());
    }
    let core_reader = core.clone();
    let done_reader = reader_done.clone();
    let reader = thread::Builder::new()
        .name("skyrise-monitor-reader".into())
        .spawn(move || read_helper(stdout, core_reader, done_reader));
    if reader.is_err() {
        reader_done.store(true, Ordering::Release);
        if let Ok(mut core) = core.lock() {
            core.read_failure();
        }
        if let Ok(mut child) = child.lock() {
            let _ = child.kill();
        }
        return Err("无法启动窗口监视读取线程。".into());
    }
    Ok(Watch {
        client: input.client.clone(),
        seq: input.seq,
        flag,
        core,
        child: Some(child),
        control,
    })
}

#[allow(clippy::too_many_arguments)]
fn drive(
    child: Arc<Mutex<Child>>,
    mut stdin: Option<ChildStdin>,
    job: skyrise::child_job::ChildJob,
    core: Arc<Mutex<Core>>,
    flag: Flag,
    receiver: mpsc::Receiver<Control>,
    reader_done: Arc<AtomicBool>,
) {
    let mut toggle_sent = false;
    loop {
        let now = Instant::now();
        let terminal = match core.lock() {
            Ok(mut core) => {
                if flag.load(Ordering::Acquire) {
                    core.cancel();
                }
                core.expire_if_needed(now);
                core.terminated()
            }
            Err(_) => true,
        };
        if terminal {
            break;
        }
        while let Ok(Control::Toggle(rev)) = receiver.try_recv() {
            if toggle_sent {
                continue;
            }
            let result = match core.lock() {
                Ok(mut core) => {
                    if core.expire_if_needed(now) || core.terminated() || core.toggle_sent() {
                        Some(false)
                    } else if flag.load(Ordering::Acquire) {
                        core.cancel();
                        Some(false)
                    } else if core.authorize_toggle(rev, now) {
                        if flag.load(Ordering::Acquire) {
                            core.cancel();
                            Some(false)
                        } else {
                            let written = stdin.as_mut().is_some_and(|pipe| {
                                pipe.write_all(format!("toggle {rev}\n").as_bytes()).is_ok()
                                    && pipe.flush().is_ok()
                            });
                            if !written {
                                core.read_failure();
                            }
                            Some(written)
                        }
                    } else {
                        core.reject_toggle(rev);
                        Some(false)
                    }
                }
                Err(_) => None,
            };
            match result {
                Some(true) => toggle_sent = true,
                Some(false) | None => break,
            }
        }
        let terminal = match core.lock() {
            Ok(core) => core.terminated(),
            Err(_) => true,
        };
        if terminal {
            break;
        }
        let exited = match child.lock() {
            Ok(mut child) => !matches!(child.try_wait(), Ok(None)),
            Err(_) => true,
        };
        if exited {
            break;
        }
        thread::sleep(DRIVER_TICK);
    }
    let _ = stdin.take();
    if let Ok(mut child) = child.lock() {
        let _ = child.kill();
        let _ = child.wait();
    }
    drop(job);
    let until = Instant::now() + READER_GRACE;
    while !reader_done.load(Ordering::Acquire) && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
    if let Ok(mut core) = core.lock() {
        if flag.load(Ordering::Acquire) {
            core.cancel();
        } else {
            core.expire_if_needed(Instant::now());
        }
        core.on_eof();
    }
}

fn read_helper(stdout: ChildStdout, core: Arc<Mutex<Core>>, done: Arc<AtomicBool>) {
    let mut reader = BufReader::new(stdout);
    loop {
        let stop = match read_line_limited(&mut reader, MAX_LINE) {
            Ok(None) => {
                if let Ok(mut core) = core.lock() {
                    core.on_eof();
                }
                true
            }
            Ok(Some(line)) => {
                let parsed = parse_observation(&line);
                match core.lock() {
                    Ok(mut core) => core.ingest(parsed, Instant::now()),
                    Err(_) => true,
                }
            }
            Err(_) => {
                if let Ok(mut core) = core.lock() {
                    core.read_failure();
                }
                true
            }
        };
        if stop {
            break;
        }
    }
    done.store(true, Ordering::Release);
}

fn read_line_limited<R: BufRead>(reader: &mut R, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Ok(Some(line))
            };
        }
        let (take, complete) = match available.iter().position(|&b| b == b'\n') {
            Some(index) => (index, true),
            None => (available.len(), false),
        };
        if line.len().saturating_add(take) > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "monitor line too long",
            ));
        }
        line.extend_from_slice(&available[..take]);
        reader.consume(if complete { take + 1 } else { take });
        if complete {
            return Ok(Some(line));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, sync::mpsc};

    const FOUND: &str =
        r#"{"state":"found","rev":1,"kind":"checkbox","checked":true,"canToggle":true}"#;

    fn test_flag() -> Flag {
        Arc::new(AtomicBool::new(false))
    }

    fn input(client: &str, seq: u64, version: u64) -> Input {
        serde_json::from_value(json!({"client":client,"seq":seq,"version":version})).unwrap()
    }

    fn obs(line: &str) -> Observation {
        parse_observation(line.as_bytes()).unwrap()
    }

    fn fresh_core() -> (Core, Instant, Observation) {
        let t0 = Instant::now();
        let mut core = Core::new(test_flag(), t0);
        let found = obs(FOUND);
        assert!(!core.ingest(Ok(found.clone()), t0));
        (core, t0, found)
    }

    fn fake_watch(client: &str, seq: u64) -> (Watch, mpsc::Receiver<Control>, Flag) {
        let flag = test_flag();
        let core = Arc::new(Mutex::new(Core::new(flag.clone(), Instant::now())));
        let (control, receiver) = mpsc::channel();
        (
            Watch {
                client: client.into(),
                seq,
                flag: flag.clone(),
                core,
                child: None,
                control,
            },
            receiver,
            flag,
        )
    }

    fn install(hub: &Hub, watch: Watch) {
        *hub.slot.lock().unwrap() = Some(watch);
    }

    fn feed(hub: &Hub, line: &str) -> bool {
        let watch = hub.slot.lock().unwrap().as_ref().unwrap().clone();
        let mut core = watch.core.lock().unwrap();
        core.ingest(parse_observation(line.as_bytes()), Instant::now())
    }

    #[test]
    fn fixed_fields_only_and_strict_protocol() {
        let line = br#"{"state":"found","rev":7,"kind":"checkbox","checked":null,"canToggle":false,"text":"secret","rect":[1,2,3,4]}"#;
        let value = obs(std::str::from_utf8(line).unwrap()).to_json();
        assert_eq!(
            value,
            json!({"state":"found","rev":7,"kind":"checkbox","checked":null,"canToggle":false})
        );
        assert_eq!(
            obs(r#"{"state":"selecting","rev":0}"#).to_json(),
            json!({"state":"selecting","rev":0})
        );
        for bad in [
            r#"{"state":"found","rev":1,"kind":"edit"}"#,
            r#"{"state":"found","rev":1,"checked":1}"#,
            r#"{"state":"found","rev":1,"canToggle":null}"#,
            r#"{"state":"found","rev":"1"}"#,
            r#"{"state":"found","rev":-1}"#,
            r#"{"state":"unknown-state","rev":1}"#,
            r#"[1,2]"#,
        ] {
            assert!(parse_observation(bad.as_bytes()).is_err(), "{bad}");
        }
        assert!(parse_observation(br#"{"state":"found","rev":1,"text":"leak"}"#).is_ok());
        let oversized = vec![b'x'; MAX_LINE + 1];
        let mut reader = BufReader::new(&oversized[..]);
        assert!(read_line_limited(&mut reader, MAX_LINE).is_err());
        let mut reader = BufReader::new(&b"ok\n"[..]);
        assert_eq!(
            read_line_limited(&mut reader, MAX_LINE).unwrap(),
            Some(b"ok".to_vec())
        );
    }

    #[test]
    fn control_names_are_trimmed_bounded_and_single_line() {
        assert_eq!(control_name("  Save  ").unwrap(), "Save");
        assert!(control_name(&"字".repeat(60)).is_ok());
        for bad in [
            "".to_string(),
            "   ".to_string(),
            "x".repeat(61),
            "a\nb".into(),
            "a\rb".into(),
            "a\0b".into(),
            "a\u{1f}b".into(),
            "\u{feff}Save".into(),
        ] {
            assert!(control_name(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn prepare_requires_fresh_unique_toggleable_checkbox() {
        let t0 = Instant::now();
        let mut core = Core::new(test_flag(), t0);
        assert!(core.prepare(0, t0).is_err());
        for line in [
            r#"{"state":"found","rev":1,"kind":"button","checked":true,"canToggle":true}"#,
            r#"{"state":"found","rev":2,"kind":"checkbox","checked":null,"canToggle":true}"#,
            r#"{"state":"found","rev":3,"kind":"checkbox","checked":true,"canToggle":false}"#,
            r#"{"state":"ambiguous","rev":4,"kind":"checkbox","checked":true,"canToggle":true}"#,
        ] {
            let item = obs(line);
            let rev = item.rev;
            assert!(!core.ingest(Ok(item), t0));
            assert!(core.prepare(rev, t0).is_err());
        }
        for (rev, checked) in [(5, false), (6, true)] {
            let line = format!(
                r#"{{"state":"found","rev":{rev},"kind":"checkbox","checked":{checked},"canToggle":true}}"#
            );
            assert!(!core.ingest(Ok(obs(&line)), t0));
            let (ticket, got_rev, got_checked) = core.prepare(rev, t0).unwrap();
            assert_eq!(got_rev, rev);
            assert_eq!(got_checked, checked);
            assert_eq!(ticket.len(), 32);
            assert!(ticket.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert!(core
            .prepare(6, t0 + OBSERVATION_TTL + Duration::from_millis(1))
            .is_err());
        assert!(core.prepare(5, t0).is_err());
    }

    fn core_with_checked(checked: bool) -> (Core, Instant, Observation) {
        let t0 = Instant::now();
        let mut core = Core::new(test_flag(), t0);
        let line = format!(
            r#"{{"state":"found","rev":1,"kind":"checkbox","checked":{checked},"canToggle":true}}"#
        );
        let item = obs(&line);
        assert!(!core.ingest(Ok(item.clone()), t0));
        (core, t0, item)
    }

    #[test]
    fn ticket_expires_and_apply_is_single_use() {
        let (mut core, t0, found) = fresh_core();
        let (expired, _, _) = core.prepare(1, t0).unwrap();
        for second in [2, 4, 6, 8] {
            assert!(!core.ingest(Ok(found.clone()), t0 + Duration::from_secs(second)));
        }
        let error = core
            .apply(1, &expired, t0 + Duration::from_secs(10))
            .unwrap_err();
        assert!(error.contains("过期"), "{error}");
        assert!(core
            .apply(1, &expired, t0 + Duration::from_secs(10))
            .is_err());

        let (mut core, t0, found) = fresh_core();
        let (old, _, _) = core.prepare(1, t0).unwrap();
        let (ticket, rev, checked) = core.prepare(1, t0).unwrap();
        assert_eq!(rev, 1);
        assert!(checked);
        assert_ne!(old, ticket);
        assert!(core.apply(1, &old, t0).is_err());
        for second in [2, 4, 6, 8] {
            assert!(!core.ingest(Ok(found.clone()), t0 + Duration::from_secs(second)));
        }
        assert_eq!(
            core.apply(1, &ticket, t0 + Duration::from_millis(9_999)),
            Ok(1)
        );
        assert!(core
            .apply(1, &ticket, t0 + Duration::from_millis(9_999))
            .is_err());
    }

    #[test]
    fn state_changes_and_bad_revisions_invalidate_tickets() {
        let (mut core, t0, _) = fresh_core();
        let (ticket, _, _) = core.prepare(1, t0).unwrap();
        assert!(!core.ingest(
            Ok(obs(r#"{"state":"missing","rev":2}"#)),
            t0 + Duration::from_millis(100)
        ));
        assert!(core
            .apply(1, &ticket, t0 + Duration::from_millis(200))
            .is_err());
        assert_eq!(core.snapshot()["state"], "missing");
        assert_eq!(core.snapshot()["rev"], 2);

        let (mut core, t0, _) = fresh_core();
        assert!(core.ingest(
            Ok(obs(r#"{"state":"missing","rev":1}"#)),
            t0 + Duration::from_millis(10)
        ));
        assert_eq!(core.snapshot()["state"], "error");

        let (mut core, t0, found) = fresh_core();
        assert!(!core.ingest(Ok(found), t0 + Duration::from_millis(10)));
        assert!(core.ingest(
            parse_observation(br#"{"state":"missing","rev":0}"#),
            t0 + Duration::from_millis(20)
        ));
        assert_eq!(core.snapshot()["state"], "error");

        let (mut core, t0, _) = fresh_core();
        assert!(core.ingest(
            Ok(obs(r#"{"state":"unsupported","rev":2}"#)),
            t0 + Duration::from_millis(10)
        ));
        assert_eq!(core.snapshot()["state"], "unsupported");
    }

    #[test]
    fn applied_requires_toggle_and_exact_checked_reversal() {
        for initial in [true, false] {
            let (mut core, t0, _) = core_with_checked(initial);
            let (ticket, rev, checked) = core.prepare(1, t0).unwrap();
            assert_eq!(checked, initial);
            assert_eq!(core.apply(1, &ticket, t0), Ok(rev));
            let premature = format!(
                r#"{{"state":"applied","rev":2,"kind":"checkbox","checked":{},"canToggle":false}}"#,
                !initial
            );
            assert!(core.ingest(Ok(obs(&premature)), t0));
            assert_eq!(core.snapshot()["state"], "unknown");

            let (mut core, t0, _) = core_with_checked(initial);
            let (ticket, rev, _) = core.prepare(1, t0).unwrap();
            assert_eq!(core.apply(1, &ticket, t0), Ok(rev));
            assert!(core.authorize_toggle(rev, t0));
            assert!(!core.authorize_toggle(rev, t0));

            let wrong = format!(
                r#"{{"state":"applied","rev":2,"kind":"checkbox","checked":{initial},"canToggle":false}}"#
            );
            assert!(core.ingest(Ok(obs(&wrong)), t0));
            assert_ne!(core.snapshot()["state"], "applied");

            let (mut core, t0, _) = core_with_checked(initial);
            let (ticket, rev, _) = core.prepare(1, t0).unwrap();
            assert_eq!(core.apply(1, &ticket, t0), Ok(rev));
            assert!(core.authorize_toggle(rev, t0));
            let right = format!(
                r#"{{"state":"applied","rev":2,"kind":"checkbox","checked":{},"canToggle":false}}"#,
                !initial
            );
            assert!(core.ingest(Ok(obs(&right)), t0));
            let done = core.snapshot();
            assert_eq!(done["state"], "applied");
            assert_eq!(done["checked"], !initial);
        }
    }

    #[test]
    fn readback_cannot_come_from_a_different_control_or_revision() {
        for line in [
            r#"{"state":"applied","rev":1,"kind":"checkbox","checked":true,"canToggle":false}"#,
            r#"{"state":"applied","rev":3,"kind":"checkbox","checked":true,"canToggle":false}"#,
            r#"{"state":"applied","rev":2,"kind":"button","checked":true,"canToggle":false}"#,
            r#"{"state":"applied","rev":2,"kind":"checkbox","checked":true,"canToggle":true}"#,
        ] {
            let (mut core, t0, _) = core_with_checked(false);
            let (ticket, _, _) = core.prepare(1, t0).unwrap();
            core.apply(1, &ticket, t0).unwrap();
            assert!(core.authorize_toggle(1, t0));
            assert!(core.ingest(Ok(obs(line)), t0));
            assert_eq!(core.snapshot()["state"], "unknown");
        }
    }

    #[test]
    fn failures_and_timeouts_never_claim_applied() {
        let (mut core, t0, _) = fresh_core();
        let (ticket, _, _) = core.prepare(1, t0).unwrap();
        assert_eq!(core.apply(1, &ticket, t0), Ok(1));
        assert!(core.ingest(Err(()), t0));
        assert_eq!(core.snapshot()["state"], "unknown");

        let (mut core, t0, _) = fresh_core();
        let (ticket, _, _) = core.prepare(1, t0).unwrap();
        assert_eq!(core.apply(1, &ticket, t0), Ok(1));
        core.on_eof();
        assert_eq!(core.snapshot()["state"], "unknown");

        let (mut core, t0, _) = fresh_core();
        let (ticket, _, _) = core.prepare(1, t0).unwrap();
        assert_eq!(core.apply(1, &ticket, t0), Ok(1));
        assert!(core.authorize_toggle(1, t0));
        assert!(core.ingest(
            Ok(obs(r#"{"state":"error","rev":2}"#)),
            t0 + Duration::from_millis(10)
        ));
        assert_eq!(core.snapshot()["state"], "unknown");

        let (mut core, t0, _) = fresh_core();
        let (ticket, _, _) = core.prepare(1, t0).unwrap();
        assert!(core.expire_if_needed(t0 + IDLE_TIMEOUT));
        assert_eq!(core.snapshot()["state"], "ended");
        assert!(core.apply(1, &ticket, t0 + IDLE_TIMEOUT).is_err());

        let (mut core, t0, found) = fresh_core();
        let (ticket, _, _) = core.prepare(1, t0).unwrap();
        assert_eq!(core.apply(1, &ticket, t0), Ok(1));
        for second in [2, 4, 6, 8] {
            assert!(!core.ingest(Ok(found.clone()), t0 + Duration::from_secs(second)));
        }
        assert!(core.expire_if_needed(t0 + APPLY_TIMEOUT));
        assert_eq!(core.snapshot()["state"], "unknown");

        let (mut core, t0, found) = fresh_core();
        assert!(!core.ingest(Ok(found), t0 + Duration::from_secs(64)));
        assert!(core.expire_if_needed(t0 + MAX_WATCH));
        assert_eq!(core.snapshot()["state"], "ended");
    }

    #[test]
    fn hub_isolates_clients_and_cancels_inflight_ticket() {
        let h = Hub::default();
        let (watch, _rx, flag) = fake_watch("alice", 1);
        install(&h, watch);
        feed(&h, FOUND);
        let alice = input("alice", 1, 1);
        let bob = input("bob", 1, 1);
        let alice_old_seq = input("alice", 2, 1);
        let no_watch = Hub::default().poll(&bob).unwrap_err();
        assert_eq!(h.poll(&bob).unwrap_err(), no_watch);
        assert_eq!(h.prepare(&bob).unwrap_err(), no_watch);
        assert_eq!(h.apply(&bob).unwrap_err(), no_watch);
        assert_eq!(h.stop(&bob).unwrap_err(), no_watch);
        assert_eq!(h.poll(&alice_old_seq).unwrap_err(), no_watch);
        assert_eq!(h.stop(&alice_old_seq).unwrap_err(), no_watch);
        let launched = Cell::new(false);
        assert_eq!(
            h.start_with(|| {
                launched.set(true);
                Err("不应启动".into())
            })
            .unwrap_err(),
            ERR_BUSY
        );
        assert!(!launched.get());
        let prepared = h.prepare(&alice).unwrap();
        assert_eq!(prepared["checked"], true);
        let mut alice = alice;
        alice.ticket = prepared["ticket"].as_str().unwrap().into();
        flag.store(true, Ordering::Release);
        assert!(h.apply(&alice).is_err());
        assert!(matches!(_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert_eq!(h.poll(&alice).unwrap()["state"], "ended");
        assert!(h.poll(&bob).is_err());

        let (bob_watch, _bob_rx, _) = fake_watch("bob", 2);
        let reply = h.start_with(|| Ok(bob_watch)).unwrap();
        assert_eq!(reply, json!({"state":"selecting","rev":0}));
        assert!(h.poll(&alice).is_err());
        assert_eq!(h.poll(&input("bob", 2, 0)).unwrap()["state"], "selecting");
    }

    #[test]
    fn hub_duplicate_apply_sends_once_and_requires_reversal() {
        let h = Hub::default();
        let (watch, rx, _flag) = fake_watch("alice", 1);
        install(&h, watch);
        feed(&h, FOUND);
        let mut alice = input("alice", 1, 1);
        let prepared = h.prepare(&alice).unwrap();
        alice.ticket = prepared["ticket"].as_str().unwrap().into();
        assert_eq!(
            h.apply(&alice).unwrap(),
            json!({"state":"applying","rev":1})
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(Control::Toggle(1))
        );
        assert!(h.apply(&alice).is_err());
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert_eq!(h.poll(&alice).unwrap()["state"], "applying");
        feed(
            &h,
            r#"{"state":"applied","rev":2,"kind":"checkbox","checked":false,"canToggle":false}"#,
        );
        let done = h.poll(&alice).unwrap();
        assert_eq!(done["state"], "unknown");
        assert_eq!(done["rev"], 1);

        let h = Hub::default();
        let (watch, rx, flag) = fake_watch("alice", 1);
        install(&h, watch);
        feed(&h, FOUND);
        let mut alice = input("alice", 1, 1);
        let prepared = h.prepare(&alice).unwrap();
        alice.ticket = prepared["ticket"].as_str().unwrap().into();
        assert!(h.apply(&alice).is_ok());
        assert!(matches!(rx.try_recv(), Ok(Control::Toggle(1))));
        let watch = h.slot.lock().unwrap().as_ref().unwrap().clone();
        assert!(watch
            .core
            .lock()
            .unwrap()
            .authorize_toggle(1, Instant::now()));
        assert!(feed(
            &h,
            r#"{"state":"applied","rev":2,"kind":"checkbox","checked":false,"canToggle":false}"#,
        ));
        assert_eq!(h.poll(&alice).unwrap()["state"], "applied");
        flag.store(true, Ordering::Release);
        assert_eq!(h.stop(&alice).unwrap(), json!({"stopped":true}));
        assert!(h.prepare(&alice).is_err());
        assert!(h.apply(&alice).is_err());
    }
}
