use super::protocol::{
    event_alignment, is_error_notification, is_server_request, reject_server_request, response_id,
    Alignment,
};
use super::{lock, POLL};
use crate::{child_job::ChildJob, planner};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

const READER_JOIN_WAIT: Duration = Duration::from_millis(200);
const QUEUE_CAPACITY: usize = 128;
const MAX_LINE: usize = 256 * 1024;
const MAX_OUTPUT: usize = 8 * 1024 * 1024;
const SERVER_ARGS: &[&str] = &[
    "app-server",
    "--listen",
    "stdio://",
    "--disable",
    "apps",
    "--disable",
    "hooks",
    "--disable",
    "shell_tool",
    "--disable",
    "unified_exec",
    "-c",
    "mcp_servers={}",
    "-c",
    r#"model_reasoning_effort="low""#,
    "-c",
    r#"web_search="disabled""#,
];

#[derive(Debug)]
pub(super) enum Inbound {
    Value(Value),
    Eof,
    Protocol(&'static str),
}

fn create_temp_dir() -> Result<PathBuf, String> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "skyrise-app-server-{}-{nonce}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir(&path).map_err(|_| "无法创建应用服务器临时工作目录。".to_string())?;
    Ok(path)
}

fn remove_temp_dir(path: &Path) {
    let base = std::env::temp_dir();
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if path.parent() == Some(base.as_path()) && name.starts_with("skyrise-app-server-") {
        // The planner is text-only. Do not recursively erase anything another
        // program may have created inside the temporary directory.
        let _ = std::fs::remove_dir(path);
    }
}

enum LineRead {
    Line(Vec<u8>),
    TooLong,
    Eof,
    Failed,
}

fn read_limited_line<R: BufRead>(reader: &mut R, limit: usize) -> LineRead {
    let mut line = Vec::new();
    loop {
        let available = match reader.fill_buf() {
            Ok([]) => {
                return if line.is_empty() {
                    LineRead::Eof
                } else {
                    LineRead::Line(line)
                }
            }
            Ok(buf) => buf,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return LineRead::Failed,
        };
        let newline = available.iter().position(|b| *b == b'\n');
        let take = newline.unwrap_or(available.len());
        if line.len().saturating_add(take) > limit {
            return LineRead::TooLong;
        }
        line.extend_from_slice(&available[..take]);
        if let Some(pos) = newline {
            reader.consume(pos + 1);
            return LineRead::Line(line);
        }
        let consumed = available.len();
        reader.consume(consumed);
    }
}

fn send_inbound(tx: &SyncSender<Inbound>, overflow: &AtomicBool, msg: Inbound) -> bool {
    match tx.try_send(msg) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
            overflow.store(true, Ordering::Release);
            false
        }
    }
}

fn run_reader(stdout: ChildStdout, tx: SyncSender<Inbound>, overflow: Arc<AtomicBool>) {
    let mut reader = BufReader::new(stdout);
    let mut total = 0usize;
    loop {
        let msg = match read_limited_line(&mut reader, MAX_LINE) {
            LineRead::Eof => Inbound::Eof,
            LineRead::Failed => Inbound::Protocol("读取应用服务器输出失败。"),
            LineRead::TooLong => Inbound::Protocol("应用服务器单行输出超过限制。"),
            LineRead::Line(line) => {
                total = total.saturating_add(line.len() + 1);
                if total > MAX_OUTPUT {
                    Inbound::Protocol("应用服务器输出总量超过限制。")
                } else if line.iter().all(|b| b.is_ascii_whitespace()) {
                    continue;
                } else {
                    match serde_json::from_slice::<Value>(&line) {
                        Ok(value) => Inbound::Value(value),
                        Err(_) => Inbound::Protocol("应用服务器输出不是有效 JSON。"),
                    }
                }
            }
        };
        let terminal = matches!(msg, Inbound::Eof | Inbound::Protocol(_));
        if !send_inbound(&tx, &overflow, msg) || terminal {
            break;
        }
    }
}

pub(super) struct Runtime {
    pub(super) child: Mutex<Option<Child>>,
    pub(super) stdin: Mutex<Option<Box<dyn Write + Send>>>,
    pub(super) job: Mutex<Option<ChildJob>>,
    pub(super) cwd: Mutex<Option<PathBuf>>,
    pub(super) reader: Mutex<Option<JoinHandle<()>>>,
    pub(super) events: Mutex<Receiver<Inbound>>,
    pub(super) overflow: Arc<AtomicBool>,
    pub(super) next_id: AtomicU64,
    pub(super) cleanup_lock: Mutex<()>,
    pub(super) cleaned: AtomicBool,
}

impl Runtime {
    pub(super) fn spawn() -> Result<Arc<Self>, String> {
        let exe = planner::cli_binary()
            .ok_or_else(|| "未找到本机 Codex CLI，请检查安装路径。".to_string())?;
        let cwd = create_temp_dir()?;
        let mut command = Command::new(exe);
        planner::background(&mut command);
        let mut child = command
            .current_dir(&cwd)
            .args(SERVER_ARGS)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| {
                remove_temp_dir(&cwd);
                "无法启动 Codex 应用服务器。".to_string()
            })?;
        let job = ChildJob::attach(&mut child).inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
            remove_temp_dir(&cwd);
        })?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        if stdin.is_none() || stdout.is_none() {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            drop(job);
            remove_temp_dir(&cwd);
            return Err("无法建立应用服务器管道。".to_string());
        }
        let (sender, receiver) = sync_channel(QUEUE_CAPACITY);
        let overflow = Arc::new(AtomicBool::new(false));
        let spawned = {
            let overflow = Arc::clone(&overflow);
            let stdout = stdout.expect("checked");
            thread::Builder::new()
                .name("skyrise-app-server-reader".into())
                .spawn(move || run_reader(stdout, sender, overflow))
        };
        let reader = match spawned {
            Ok(handle) => handle,
            Err(_) => {
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
                drop(job);
                remove_temp_dir(&cwd);
                return Err("无法启动应用服务器读取线程。".to_string());
            }
        };
        Ok(Arc::new(Self {
            child: Mutex::new(Some(child)),
            stdin: Mutex::new(Some(
                Box::new(stdin.expect("checked")) as Box<dyn Write + Send>
            )),
            job: Mutex::new(Some(job)),
            cwd: Mutex::new(Some(cwd)),
            reader: Mutex::new(Some(reader)),
            events: Mutex::new(receiver),
            overflow,
            next_id: AtomicU64::new(1),
            cleanup_lock: Mutex::new(()),
            cleaned: AtomicBool::new(false),
        }))
    }

    pub(super) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }
    pub(super) fn cwd_string(&self) -> Option<String> {
        lock(&self.cwd)
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
    }
    pub(super) fn overflowed(&self) -> bool {
        self.overflow.load(Ordering::Acquire)
    }

    pub(super) fn recv_timeout(&self, wait: Duration) -> Result<Inbound, RecvTimeoutError> {
        lock(&self.events).recv_timeout(wait)
    }

    pub(super) fn send(&self, message: &Value) -> Result<(), String> {
        let mut encoded =
            serde_json::to_vec(message).map_err(|_| "无法编码应用服务器请求。".to_string())?;
        encoded.push(b'\n');
        let mut guard = lock(&self.stdin);
        let writer = guard
            .as_mut()
            .ok_or_else(|| "应用服务器输入已关闭。".to_string())?;
        writer
            .write_all(&encoded)
            .and_then(|_| writer.flush())
            .map_err(|_| "无法写入应用服务器。".to_string())
    }

    pub(super) fn has_exited(&self) -> bool {
        let mut guard = lock(&self.child);
        match guard.as_mut() {
            Some(child) => !matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    pub(super) fn cleanup(&self) {
        let _cleanup = lock(&self.cleanup_lock);
        if self.cleaned.load(Ordering::Acquire) {
            return;
        }
        if let Some(mut child) = lock(&self.child).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = lock(&self.stdin).take();
        let _ = lock(&self.job).take();
        if let Some(handle) = lock(&self.reader).take() {
            let deadline = Instant::now() + READER_JOIN_WAIT;
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
        if let Some(path) = lock(&self.cwd).take() {
            remove_temp_dir(&path);
        }
        self.cleaned.store(true, Ordering::Release);
    }

    pub(super) fn interrupt_and_wait(&self, thread_id: &str, turn_id: &str, grace: Duration) {
        let request_id = self.next_id();
        let interrupt = json!({"id": request_id, "method": "turn/interrupt", "params": {"threadId": thread_id, "turnId": turn_id}});
        if self.send(&interrupt).is_err() {
            return;
        }
        let deadline = Instant::now() + grace;
        loop {
            let now = Instant::now();
            if now >= deadline || self.overflowed() {
                break;
            }
            let event = self.recv_timeout((deadline.saturating_duration_since(now)).min(POLL));
            match event {
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
                Ok(Inbound::Eof | Inbound::Protocol(_)) => break,
                Ok(Inbound::Value(value)) => {
                    if is_server_request(&value) {
                        let _ = reject_server_request(self, &value);
                        break;
                    }
                    if let Some(method) = value.get("method").and_then(Value::as_str) {
                        if is_error_notification(method) {
                            break;
                        }
                        if method == "turn/completed"
                            && event_alignment(
                                value.get("params").unwrap_or(&Value::Null),
                                thread_id,
                                turn_id,
                            ) == Alignment::Current
                        {
                            break;
                        }
                    } else if response_id(&value) == Some(request_id)
                        && value.get("error").is_some()
                    {
                        break;
                    }
                }
            }
        }
    }
}
