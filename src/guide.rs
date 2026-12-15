//! Optional Windows-only locator. It never returns the target's name or handle.
use serde_json::json;
use skyrise::{
    planner::background,
    session::{Flag, Reply},
};
use std::{
    env,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

static RUNNING: AtomicBool = AtomicBool::new(false);
struct Lease;
impl Drop for Lease {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::Release)
    }
}
fn helper() -> Option<PathBuf> {
    let p = env::current_exe().ok()?.with_file_name("skyrise-guide.exe");
    (cfg!(windows) && p.is_file()).then_some(p)
}
pub fn available() -> bool {
    helper().is_some()
}
pub fn find(target: &str, flag: Flag) -> Reply {
    let name = target.trim();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err("请输入 1 至 60 个字符的控件名。".into());
    }
    let path = helper().ok_or("当前系统未安装窗口指引组件。")?;
    if RUNNING.swap(true, Ordering::AcqRel) {
        return Err("已有窗口指引正在运行。".into());
    }
    let _lease = Lease;
    let mut cmd = Command::new(path);
    background(&mut cmd);
    let mut child = cmd
        .arg("--find")
        .env("SKYRISE_HOST_PID", std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动窗口指引。")?;
    let _job = skyrise::child_job::ChildJob::attach(&mut child)?;
    let start = Instant::now();
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut p| writeln!(p, "{name}").is_ok());
    loop {
        if !sent || flag.load(Ordering::Acquire) || start.elapsed() > Duration::from_secs(13) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("指引已取消或超时。".into());
        }
        match child.try_wait() {
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Ok(Some(_)) => break,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("无法获取窗口指引结果。".into());
            }
        }
    }
    let mut s = String::new();
    if let Some(out) = child.stdout.take() {
        let _ = out.take(80).read_to_string(&mut s);
    }
    match s.trim() {
        "found" => Ok(json!({"found":true})),
        "ambiguous" => Err("有多个匹配项，请输入更完整的控件名。".into()),
        "missing" => Err("没有找到可见的匹配控件。请核对名称，或换一个标准窗口。".into()),
        "unsupported" => Err("无法读取此窗口的控件，请把鼠标移到其他应用的可见区域。".into()),
        _ => Err("此窗口未提供可用的辅助功能信息。".into()),
    }
}
