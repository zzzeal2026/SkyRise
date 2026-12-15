//! On-demand speech bridge. Only an explicit /voice/start spawns --listen.
use serde_json::{json, Value};
use skyrise::{
    planner::background,
    session::{Flag, Input, Sessions},
};
use std::{
    env,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
struct Lease;
impl Drop for Lease {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Release)
    }
}
fn bridge() -> Option<PathBuf> {
    let path = env::current_exe().ok()?.with_file_name("skyrise-voice.exe");
    path.is_file().then_some(path)
}
pub fn available() -> bool {
    let Some(p) = bridge() else { return false };
    let mut cmd = Command::new(p);
    background(&mut cmd);
    cmd.arg("--check")
        .output()
        .ok()
        .and_then(|r| serde_json::from_slice::<Value>(&r.stdout).ok())
        .is_some_and(|v| v["available"] == true)
}
pub fn listen(sessions: Arc<Sessions>, input: Input, canceled: Flag) -> Result<(), String> {
    let path = bridge().ok_or("未安装中文语音组件。")?;
    if ACTIVE.swap(true, Ordering::AcqRel) {
        return Err("上一次录音正在结束，请稍后重试。".into());
    }
    let lease = Lease;
    let mut cmd = Command::new(path);
    background(&mut cmd);
    let mut child = cmd
        .arg("--listen")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法打开语音组件。")?;
    let job = skyrise::child_job::ChildJob::attach(&mut child)?;
    let reader = BufReader::new(child.stdout.take().expect("piped"));
    thread::spawn(move || {
        let _lease = lease;
        let _job = job;
        let start = Instant::now();
        let watcher = thread::spawn(move || loop {
            if canceled.load(Ordering::Acquire) || start.elapsed() > Duration::from_secs(15) {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            match child.try_wait() {
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                _ => break,
            }
        });
        let mut finished = false;
        for line in reader.lines().map_while(Result::ok) {
            if let Ok(e) = serde_json::from_str::<Value>(&line) {
                let done = matches!(e["type"].as_str(), Some("final" | "error"));
                if sessions.voice_set(&input, e).is_err() {
                    break;
                }
                if done {
                    finished = true;
                    break;
                }
            }
        }
        let _ = watcher.join();
        if !finished {
            let _ = sessions.voice_set(
                &input,
                json!({"type":"error","message":"未听清指令，请重试。"}),
            );
        }
    });
    Ok(())
}
