//! Resident, tool-free Codex App Server client for SkyRise.
//! One on-demand stdio process per client; fresh turns with strict alignment.

mod protocol;
mod session;
#[cfg(test)]
mod tests;
mod transport;

use crate::engine::Side;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use session::{session_attempt, AttemptError, Session};

pub(super) const POLL: Duration = Duration::from_millis(20);
const MAX_ACTIVE_CLIENTS: usize = 4;

static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<Session>>>> = OnceLock::new();
static REAPER: OnceLock<()> = OnceLock::new();

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Cancelled,
    Retired,
    Timeout,
    Server,
    Connection,
    Protocol(&'static str),
}

impl Failure {
    pub(super) fn message(self) -> String {
        match self {
            Failure::Cancelled => "指令已停止。".into(),
            Failure::Retired => "会话已重置。".into(),
            Failure::Timeout => "模型超过 45 秒未返回。".into(),
            Failure::Server => "应用服务器返回错误，请检查模型配置或登录状态。".into(),
            Failure::Connection => "应用服务器连接中断，请重试。".into(),
            Failure::Protocol(reason) => format!("应用服务器协议异常：{reason}"),
        }
    }
}

pub fn plan(
    client: &str,
    input: &str,
    source: &str,
    anchor: &str,
    cancel: &AtomicBool,
) -> Result<(Side, bool), String> {
    ensure_reaper();
    plan_with(client, input, source, anchor, cancel, || {
        acquire_session(client)
    })
}

fn plan_with<F>(
    client: &str,
    input: &str,
    source: &str,
    anchor: &str,
    cancel: &AtomicBool,
    mut next_session: F,
) -> Result<(Side, bool), String>
where
    F: FnMut() -> (Arc<Session>, Vec<Arc<Session>>),
{
    if cancel.load(Ordering::Acquire) {
        return Err(Failure::Cancelled.message());
    }
    validate_bindings(source, anchor)?;
    for _ in 0..3 {
        let (session, retired_old) = next_session();
        for old in retired_old {
            old.retire_async(None);
        }
        let outcome = session_attempt(&session, input, source, anchor, cancel);
        if session.retired.load(Ordering::Acquire) {
            remove_if_same(client, &session);
        }
        match outcome {
            Ok(value) => return Ok(value),
            // Only a waiter that has not sent anything may move to a fresh session.
            Err(AttemptError::RetiredBeforeDispatch) => {
                if cancel.load(Ordering::Acquire) {
                    return Err(Failure::Cancelled.message());
                }
            }
            Err(AttemptError::Failed(message)) => return Err(message),
        }
    }
    Err(Failure::Retired.message())
}

/// Forget a client immediately; process release is asynchronous.
pub fn reset(client: &str) {
    let session = lock(registry()).remove(client);
    if let Some(session) = session {
        session.retire_async(None);
    }
}

fn validate_bindings(source: &str, anchor: &str) -> Result<(), String> {
    if !matches!(source, "A" | "B" | "C") || !matches!(anchor, "A" | "B" | "C") {
        return Err("绑定的移动对象或参照对象无效，请重新指定。".into());
    }
    if source == anchor {
        return Err("移动对象和参照对象不能相同，请重新指定。".into());
    }
    Ok(())
}

fn registry() -> &'static Mutex<HashMap<String, Arc<Session>>> {
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ensure_reaper() {
    REAPER.get_or_init(|| {
        let _ = thread::Builder::new()
            .name("skyrise-app-server-reaper".into())
            .spawn(|| loop {
                thread::sleep(Duration::from_secs(1));
                reap_idle_sessions();
            });
    });
}

fn reap_idle_sessions() {
    let now = Instant::now();
    let expired: Vec<_> = {
        let mut map = lock(registry());
        let keys: Vec<String> = map
            .iter()
            .filter(|(_, s)| s.retired.load(Ordering::Acquire) || s.idle_expired(now))
            .map(|(k, _)| k.clone())
            .collect();
        keys.into_iter().filter_map(|k| map.remove(&k)).collect()
    };
    for session in expired {
        session.retire_async(None);
    }
}

fn acquire_session(client: &str) -> (Arc<Session>, Vec<Arc<Session>>) {
    let mut map = lock(registry());
    let replace = map
        .get(client)
        .is_none_or(|s| s.retired.load(Ordering::Acquire) || s.idle_expired(Instant::now()));
    if !replace {
        return (Arc::clone(map.get(client).expect("checked")), Vec::new());
    }
    let mut retired_old: Vec<Arc<Session>> = map.remove(client).into_iter().collect();
    let fresh = Arc::new(Session::new());
    map.insert(client.to_owned(), Arc::clone(&fresh));
    while map.len() > MAX_ACTIVE_CLIENTS {
        let victim = map
            .iter()
            .filter(|(key, _)| key.as_str() != client)
            .min_by_key(|(_, session)| (session.is_active(), session.last_activity()))
            .map(|(key, _)| key.clone());
        let Some(victim) = victim else {
            break;
        };
        if let Some(session) = map.remove(&victim) {
            retired_old.push(session);
        }
    }
    (fresh, retired_old)
}

fn remove_if_same(client: &str, session: &Arc<Session>) {
    let mut map = lock(registry());
    if map
        .get(client)
        .is_some_and(|current| Arc::ptr_eq(current, session))
    {
        map.remove(client);
    }
}
