//! Backends propose a side only. The application binds objects and confirms locally.
use crate::{engine::Side, flash};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    env,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Local,
    Api,
    Cli,
    Server,
}

pub fn decide(
    backend: Backend,
    text: &str,
    source: &str,
    anchor: &str,
    cancel: &AtomicBool,
) -> Result<Side, String> {
    decide_for("standalone", backend, text, source, anchor, cancel).map(|(side, _)| side)
}

/// The second field is true only if the persistent backend actually reused a thread.
pub fn decide_for(
    client: &str,
    backend: Backend,
    text: &str,
    source: &str,
    anchor: &str,
    cancel: &AtomicBool,
) -> Result<(Side, bool), String> {
    if !matches!(source, "A" | "B" | "C") || !matches!(anchor, "A" | "B" | "C") || source == anchor
    {
        return Err("请选择两个不同的节点。".into());
    }
    if text.trim().is_empty() || text.chars().count() > 200 {
        return Err("请输入 1 至 200 个字符的移动指令。".into());
    }
    if cancel.load(Ordering::Acquire) {
        return Err("指令已停止。".into());
    }
    let result = match backend {
        Backend::Local => local(text, source, anchor).map(|v| (v, false)),
        Backend::Api => flash::plan(text, source, anchor).map(|v| (v, false)),
        Backend::Cli => cli(text, source, anchor, cancel).map(|v| (v, false)),
        Backend::Server => crate::app_server::plan(
            client,
            &classification_prompt(text, source, anchor),
            source,
            anchor,
            cancel,
        ),
    };
    if cancel.load(Ordering::Acquire) {
        return Err("这条指令已停止。".to_owned());
    }
    result
}

fn local(text: &str, source: &str, anchor: &str) -> Result<Side, String> {
    let mut s = text.replace(
        [' ', '，', '。', ',', '！', '!', '、', '；', ';', '\n', '\t'],
        "",
    );
    let clarify = || "请说清方向，例如“把这个放到那个右边”。".to_string();
    if s.contains(['不', '别', '停', '撤', '或', '删', '取', '发', '？', '?']) {
        return Err(clarify());
    }
    let names = [("A", "离线评估"), ("B", "模型训练"), ("C", "数据准备")];
    for (id, name) in names {
        if s.contains(name) {
            if id == source {
                s = s.replace(name, "这个")
            } else if id == anchor {
                s = s.replace(name, "那个")
            } else {
                return Err("指令中的节点与选中对象不同，请重新指选。".into());
            }
        }
    }
    if s.contains("那个") && !s.contains("这个") {
        return Err(clarify());
    }
    let mut command = s.as_str();
    for sep in ["等等", "改到", "改成", "改为", "还是"] {
        if let Some((_, last)) = command.rsplit_once(sep) {
            command = last;
        }
    }
    for prefixes in [
        &["请"][..],
        &["把", "将", "让"],
        &["这个"],
        &[
            "移动到",
            "移动至",
            "移到",
            "放在",
            "放到",
            "挪到",
            "放",
            "挪",
            "在",
            "移",
        ],
        &["那个"],
        &["的"],
        &["正"],
    ] {
        if let Some(rest) = prefixes
            .iter()
            .find_map(|prefix| command.strip_prefix(prefix))
        {
            command = rest;
        }
    }
    let command = command
        .trim_start_matches(['向', '往', '朝'])
        .trim_end_matches(['吧', '。', '去']);
    let command = ["移动", "挪", "放", "移"]
        .iter()
        .find_map(|suffix| command.strip_suffix(suffix))
        .unwrap_or(command);
    match command {
        "右边" | "右方" | "右侧" | "右面" | "右" => Ok(Side::Right),
        "左边" | "左方" | "左侧" | "左面" | "左" => Ok(Side::Left),
        "上边" | "上面" | "上方" | "上侧" | "上" | "顶部" | "顶上" => Ok(Side::Above),
        "下边" | "下面" | "下方" | "下侧" | "下" | "底部" | "底下" => Ok(Side::Below),
        _ => Err(clarify()),
    }
}

/// Resolve a native executable, never a command interpreter or a shell string.
pub fn cli_binary() -> Option<PathBuf> {
    if let Some(p) = env::var_os("SKYRISE_CODEX_EXE") {
        let p = PathBuf::from(p);
        return (p.is_absolute() && p.is_file()).then_some(p);
    }
    #[cfg(windows)]
    if let Some(path) = env::var_os("APPDATA") {
        let binary = PathBuf::from(path)
            .join("npm/node_modules/@openai/codex/node_modules/@openai")
            .join("codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe");
        if binary.is_file() {
            return Some(binary);
        }
    }
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    env::split_paths(&env::var_os("PATH")?)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(name))
        .find(|p| p.is_file())
}

pub fn background(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}
fn classification_prompt(text: &str, source: &str, anchor: &str) -> String {
    let prompt = flash::build_request(text, source, anchor);
    let msgs = &prompt["messages"];
    format!(
        "仅处理本轮数据，历史意图不适用于本轮。这是无工具的文本分类。禁止调用工具、读写文件或运行命令。只返回一个 JSON 对象。\n{}\n待分类数据：\n{}",
        msgs[0]["content"].as_str().unwrap_or_default(),
        msgs[1]["content"].as_str().unwrap_or_default()
    )
}

fn cli(text: &str, source: &str, anchor: &str, cancel: &AtomicBool) -> Result<Side, String> {
    let exe = cli_binary().ok_or("未找到本机 Codex CLI，请选择本地规则或配置官方 API。")?;
    let input = classification_prompt(text, source, anchor);
    let mut cmd = Command::new(exe);
    background(&mut cmd);
    let mut child = cmd
        .current_dir(env::temp_dir())
        .args([
            "exec",
            "--model",
            flash::MODEL,
            "--ephemeral",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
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
            "--json",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动本机 Flash 通道。")?;
    let _job = crate::child_job::ChildJob::attach(&mut child)?;
    let stdout = child.stdout.take().ok_or("无法读取 Flash 输出。")?;
    let reader = thread::spawn(move || {
        let mut data = Vec::new();
        stdout.take(256 * 1024).read_to_end(&mut data).map(|_| data)
    });
    if child
        .stdin
        .take()
        .is_none_or(|mut pipe| pipe.write_all(input.as_bytes()).is_err())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err("模型通道不可用。".into());
    }
    let started = Instant::now();
    loop {
        if cancel.load(Ordering::Acquire) || started.elapsed() > Duration::from_secs(45) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("已中止或模型超过 45 秒未返回。".into());
        }
        match child.try_wait() {
            Ok(Some(s)) if s.success() => break,
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Flash 通道运行失败。请检查 CLI 登录状态或切换到本地规则。".into());
            }
        }
    }
    drop(_job); // close any remaining pipe holders before joining the reader
    let bytes = reader
        .join()
        .ok()
        .and_then(Result::ok)
        .ok_or("读取 Flash 输出失败。")?;
    let out = std::str::from_utf8(&bytes).map_err(|_| "无效的模型编码。")?;
    let mut reply = None;
    let mut completed = false;
    for line in out.lines() {
        let e: Value = serde_json::from_str(line).map_err(|_| "模型通道输出异常。")?;
        let item = &e["item"];
        if e["type"] == "turn.completed" {
            completed = true;
        }
        if e["type"] == "turn.failed" || e["type"] == "error" {
            return Err("Flash 返回错误，请检查模型配置。".into());
        }
        if let Some(t) = item["type"].as_str() {
            match t {
                "agent_message" if e["type"] == "item.completed" => {
                    if reply.is_some() {
                        return Err("收到多个模型答案，请重新预览。".into());
                    }
                    reply = item["text"].as_str().map(str::to_owned)
                }
                "error" | "reasoning" | "agent_message" => {}
                _ => return Err("拒绝非文本的模型事件。".into()),
            }
        }
    }
    if !completed {
        return Err("模型未完成本轮回复。".into());
    }
    flash::parse_action(&reply.ok_or("未收到模型回复。")?, source, anchor)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_commands() {
        for (text, dir) in [
            ("把这个放到那个右边", Side::Right),
            ("放下面", Side::Below),
            ("向右移", Side::Right),
            ("往上放", Side::Above),
            ("等等改到下方", Side::Below),
            ("右移", Side::Right),
            ("请把离线评估移动到模型训练正上方", Side::Above),
            ("放右边，等等，改到左侧", Side::Left),
        ] {
            assert_eq!(local(text, "A", "B"), Ok(dir))
        }
    }
    #[test]
    fn do_not_guess() {
        for text in [
            "随便放",
            "右边或左边",
            "退出",
            "别放右边",
            "把数据准备放到模型训练右边",
            "把模型训练放到离线评估下面",
            "删除后放下面",
        ] {
            assert!(local(text, "A", "B").is_err(), "{text}")
        }
    }
}
