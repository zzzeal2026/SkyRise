use super::transport::{Inbound, Runtime};
use super::{Failure, POLL};
use crate::flash;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Alignment {
    Current,
    Stale,
    Missing,
}

const MAX_EVENTS: usize = 4096;

pub(super) fn check_abort(cancel: &AtomicBool, retired: &AtomicBool) -> Result<(), Failure> {
    if cancel.load(Ordering::Acquire) {
        Err(Failure::Cancelled)
    } else if retired.load(Ordering::Acquire) {
        Err(Failure::Retired)
    } else {
        Ok(())
    }
}

pub(super) fn response_id(value: &Value) -> Option<u64> {
    value.get("id").and_then(Value::as_u64)
}
pub(super) fn is_server_request(value: &Value) -> bool {
    value.get("method").and_then(Value::as_str).is_some() && value.get("id").is_some()
}
pub(super) fn is_error_notification(method: &str) -> bool {
    matches!(
        method,
        "error" | "turn/error" | "turn/failed" | "thread/error"
    ) || method.ends_with("/failed")
}

pub(super) fn reject_server_request(runtime: &Runtime, request: &Value) -> Result<(), String> {
    runtime.send(&json!({
        "id": request.get("id").cloned().unwrap_or(Value::Null),
        "error": {"code": -32601, "message": "SkyRise does not allow tools or interactive requests."},
    }))
}

fn forbidden_method(method: &str) -> bool {
    let lower = method.to_ascii_lowercase();
    [
        "commandexecution",
        "command_execution",
        "exec_command",
        "filechange",
        "file_change",
        "apply_patch",
        "mcptoolcall",
        "mcp_tool_call",
        "dynamictoolcall",
        "dynamic_tool_call",
        "websearch",
        "web_search",
        "collabagenttoolcall",
        "collab_agent_tool_call",
        "toolcall",
        "tool_call",
        "patch_apply",
    ]
    .iter()
    .any(|token| lower.contains(token))
}

fn allowed_item_type(item_type: &str) -> bool {
    matches!(
        item_type,
        "agentMessage" | "reasoning" | "plan" | "userMessage" | "contextCompaction"
    )
}

fn event_is_forbidden(value: &Value, method: &str) -> bool {
    forbidden_method(method)
        || value
            .pointer("/params/item/type")
            .and_then(Value::as_str)
            .is_some_and(|t| !allowed_item_type(t))
}

pub(super) fn event_alignment(params: &Value, thread_id: &str, turn_id: &str) -> Alignment {
    let thread = params
        .get("threadId")
        .and_then(Value::as_str)
        .or_else(|| params.pointer("/thread/id").and_then(Value::as_str));
    let turn = params
        .get("turnId")
        .and_then(Value::as_str)
        .or_else(|| params.pointer("/turn/id").and_then(Value::as_str));
    match (thread, turn) {
        (Some(t), Some(v)) if t == thread_id && v == turn_id => Alignment::Current,
        (Some(t), _) if t != thread_id => Alignment::Stale,
        (_, Some(v)) if v != turn_id => Alignment::Stale,
        _ => Alignment::Missing,
    }
}

pub(super) fn parse_thread_start_result(result: &Value) -> Result<String, Failure> {
    if result.get("model").and_then(Value::as_str) != Some(flash::MODEL) {
        return Err(Failure::Protocol(
            "应用服务器返回的模型与 deepseek-flash 不一致。",
        ));
    }
    result
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or(Failure::Protocol("thread/start 响应缺少有效的 thread id。"))
}

pub(super) fn parse_turn_start_result(result: &Value, thread_id: &str) -> Result<String, Failure> {
    if let Some(model) = result.get("model").and_then(Value::as_str) {
        if model != flash::MODEL {
            return Err(Failure::Protocol("turn/start 响应返回了不同的模型。"));
        }
    }
    if let Some(returned) = result.get("threadId").and_then(Value::as_str) {
        if returned != thread_id {
            return Err(Failure::Protocol("turn/start 响应的 threadId 不匹配。"));
        }
    }
    result
        .pointer("/turn/id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or(Failure::Protocol("turn/start 响应缺少有效的 turn id。"))
}

fn poll_next(
    runtime: &Runtime,
    deadline: Instant,
    cancel: &AtomicBool,
    retired: &AtomicBool,
) -> Result<Option<Value>, Failure> {
    check_abort(cancel, retired)?;
    if runtime.overflowed() {
        return Err(Failure::Protocol("应用服务器输出超过限制或队列已满。"));
    }
    let now = Instant::now();
    if now >= deadline {
        return Err(Failure::Timeout);
    }
    let wait = deadline.saturating_duration_since(now).min(POLL);
    match runtime.recv_timeout(wait) {
        Ok(Inbound::Value(value)) => {
            check_abort(cancel, retired)?;
            if runtime.overflowed() {
                Err(Failure::Protocol("应用服务器输出超过限制或队列已满。"))
            } else {
                Ok(Some(value))
            }
        }
        Ok(Inbound::Eof) => Err(Failure::Connection),
        Ok(Inbound::Protocol(reason)) => Err(Failure::Protocol(reason)),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => Err(if runtime.overflowed() {
            Failure::Protocol("应用服务器输出超过限制或队列已满。")
        } else {
            Failure::Connection
        }),
    }
}

pub(super) fn wait_for_response(
    runtime: &Runtime,
    expected_id: u64,
    deadline: Instant,
    cancel: &AtomicBool,
    retired: &AtomicBool,
    mut buffer: Option<&mut Vec<Value>>,
) -> Result<Value, Failure> {
    let mut seen = 0usize;
    loop {
        let Some(value) = poll_next(runtime, deadline, cancel, retired)? else {
            continue;
        };
        seen = seen.saturating_add(1);
        if seen > MAX_EVENTS {
            return Err(Failure::Protocol("应用服务器事件数量超过限制。"));
        }
        if is_server_request(&value) {
            let _ = reject_server_request(runtime, &value);
            return Err(Failure::Protocol("应用服务器请求了禁用的工具或交互。"));
        }
        if let Some(method) = value.get("method").and_then(Value::as_str) {
            if event_is_forbidden(&value, method) {
                return Err(Failure::Protocol("应用服务器尝试使用被禁用的工具或能力。"));
            }
            if is_error_notification(method) && buffer.is_none() {
                return Err(Failure::Server);
            }
            if let Some(destination) = buffer.as_mut() {
                if destination.len() >= MAX_EVENTS {
                    return Err(Failure::Protocol("应用服务器事件数量超过限制。"));
                }
                destination.push(value);
            }
            continue;
        }
        if response_id(&value) == Some(expected_id) {
            if value.get("error").is_some() {
                return Err(Failure::Server);
            }
            return value
                .get("result")
                .cloned()
                .ok_or(Failure::Protocol("应用服务器响应缺少 result。"));
        }
    }
}

fn process_turn_event(
    value: &Value,
    thread_id: &str,
    turn_id: &str,
    reply: &mut Option<String>,
) -> Result<bool, Failure> {
    let Some(method) = value.get("method").and_then(Value::as_str) else {
        return Ok(false);
    };
    let params = value.get("params").unwrap_or(&Value::Null);
    if forbidden_method(method) {
        return Err(Failure::Protocol("应用服务器尝试使用被禁用的工具或能力。"));
    }
    if let Some(item_type) = params
        .get("item")
        .and_then(|item| item.get("type"))
        .and_then(Value::as_str)
    {
        if !allowed_item_type(item_type) {
            return Err(Failure::Protocol("应用服务器返回了工具调用或非文本项。"));
        }
    }
    if is_error_notification(method) {
        return if event_alignment(params, thread_id, turn_id) == Alignment::Stale {
            Ok(false)
        } else {
            Err(Failure::Server)
        };
    }
    if method == "turn/completed" {
        match event_alignment(params, thread_id, turn_id) {
            Alignment::Stale => return Ok(false),
            Alignment::Missing => {
                return Err(Failure::Protocol("回合完成事件缺少 threadId 或 turnId。"))
            }
            Alignment::Current => {}
        }
        if params
            .pointer("/turn/error")
            .is_some_and(|error| !error.is_null())
        {
            return Err(Failure::Server);
        }
        return if params.pointer("/turn/status").and_then(Value::as_str) == Some("completed") {
            Ok(true)
        } else {
            Err(Failure::Server)
        };
    }
    if method.starts_with("item/") {
        match event_alignment(params, thread_id, turn_id) {
            Alignment::Stale => return Ok(false),
            Alignment::Missing => {
                return Err(Failure::Protocol("模型事件缺少 threadId 或 turnId。"))
            }
            Alignment::Current => {}
        }
        if matches!(method, "item/started" | "item/completed" | "item/updated") {
            let item = params
                .get("item")
                .ok_or(Failure::Protocol("模型事件缺少 item。"))?;
            let item_type = item
                .get("type")
                .and_then(Value::as_str)
                .ok_or(Failure::Protocol("模型事件缺少 item 类型。"))?;
            if !allowed_item_type(item_type) {
                return Err(Failure::Protocol("应用服务器返回了工具调用或非文本项。"));
            }
            if method == "item/completed" && item_type == "agentMessage" {
                // A progress message is never a candidate, even if its content
                // happens to parse as JSON. Older providers may omit phase.
                match item.get("phase") {
                    Some(Value::String(phase)) if phase == "commentary" => return Ok(false),
                    Some(Value::String(phase)) if phase == "final_answer" => (),
                    Some(Value::Null) | None => (),
                    _ => return Err(Failure::Protocol("模型返回了未知的消息阶段。")),
                }
                let text = item
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or(Failure::Protocol("模型答案缺少文本。"))?;
                if reply.is_some() {
                    return Err(Failure::Protocol("收到多个模型答案，已拒绝结果。"));
                }
                *reply = Some(text.to_owned());
            }
        }
    }
    Ok(false)
}

pub(super) fn wait_for_turn(
    runtime: &Runtime,
    thread_id: &str,
    turn_id: &str,
    deadline: Instant,
    cancel: &AtomicBool,
    retired: &AtomicBool,
    buffered: Vec<Value>,
) -> Result<String, Failure> {
    let mut reply = None;
    let mut seen = 0usize;
    let mut pending = buffered.into_iter();
    loop {
        let value = match pending.next() {
            Some(value) => {
                check_abort(cancel, retired)?;
                value
            }
            None => match poll_next(runtime, deadline, cancel, retired)? {
                Some(value) => value,
                None => continue,
            },
        };
        seen = seen.saturating_add(1);
        if seen > MAX_EVENTS {
            return Err(Failure::Protocol("应用服务器事件数量超过限制。"));
        }
        if is_server_request(&value) {
            let _ = reject_server_request(runtime, &value);
            return Err(Failure::Protocol("应用服务器请求了禁用的工具或交互。"));
        }
        if process_turn_event(&value, thread_id, turn_id, &mut reply)? {
            check_abort(cancel, retired)?;
            if runtime.overflowed() {
                return Err(Failure::Protocol("应用服务器输出超过限制或队列已满。"));
            }
            return reply.ok_or(Failure::Protocol("模型回合完成但未返回最终答案。"));
        }
    }
}
