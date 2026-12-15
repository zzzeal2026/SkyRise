use super::protocol::{
    check_abort, parse_thread_start_result, parse_turn_start_result, wait_for_response,
    wait_for_turn,
};
use super::transport::Runtime;
use super::{lock, Failure, POLL};
use crate::{engine::Side, flash};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const MAX_TURNS: u32 = 24;
pub(super) const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const OVERALL_TIMEOUT: Duration = Duration::from_secs(45);
const INIT_TIMEOUT: Duration = Duration::from_secs(15);
const RETIRE_LOCK_WAIT: Duration = Duration::from_millis(500);
const CANCEL_GRACE: Duration = Duration::from_millis(1500);

pub(super) struct SessionState {
    pub(super) runtime: Option<Arc<Runtime>>,
    pub(super) thread_id: Option<String>,
    pub(super) turns: u32,
    pub(super) last_activity: Instant,
}

pub(super) struct Session {
    pub(super) state: Mutex<SessionState>,
    request_lock: Mutex<()>,
    active: AtomicBool,
    pub(super) retired: AtomicBool,
    cleanup_scheduled: AtomicBool,
}

struct RequestGuard<'a> {
    _lock: MutexGuard<'a, ()>,
    session: &'a Session,
}

impl Drop for RequestGuard<'_> {
    fn drop(&mut self) {
        self.session.touch();
        self.session.active.store(false, Ordering::Release);
    }
}

impl Session {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(SessionState {
                runtime: None,
                thread_id: None,
                turns: 0,
                last_activity: Instant::now(),
            }),
            request_lock: Mutex::new(()),
            active: AtomicBool::new(false),
            retired: AtomicBool::new(false),
            cleanup_scheduled: AtomicBool::new(false),
        }
    }

    fn touch(&self) {
        lock(&self.state).last_activity = Instant::now();
    }

    pub(super) fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub(super) fn last_activity(&self) -> Instant {
        lock(&self.state).last_activity
    }

    pub(super) fn idle_expired(&self, now: Instant) -> bool {
        if self.active.load(Ordering::Acquire) {
            return false;
        }
        now.saturating_duration_since(lock(&self.state).last_activity) >= IDLE_TIMEOUT
    }

    pub(super) fn can_reuse_thread(&self, now: Instant) -> bool {
        let state = lock(&self.state);
        match (state.runtime.as_ref(), state.thread_id.as_ref()) {
            (Some(runtime), Some(thread_id)) if !thread_id.is_empty() => {
                state.turns < MAX_TURNS
                    && now.saturating_duration_since(state.last_activity) < IDLE_TIMEOUT
                    && !runtime.has_exited()
                    && !runtime.overflowed()
            }
            _ => false,
        }
    }

    fn record_completed_turn(&self) -> bool {
        let mut state = lock(&self.state);
        state.turns = state.turns.saturating_add(1);
        state.last_activity = Instant::now();
        state.turns >= MAX_TURNS
    }

    fn cleanup_current_sync(&self) {
        let runtime = {
            let mut state = lock(&self.state);
            state.thread_id = None;
            state.turns = 0;
            state.last_activity = Instant::now();
            state.runtime.take()
        };
        if let Some(runtime) = runtime {
            runtime.cleanup();
        }
    }

    fn acquire_request<'a>(
        &'a self,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<RequestGuard<'a>, Failure> {
        loop {
            check_abort(cancel, &self.retired)?;
            match self.request_lock.try_lock() {
                Ok(guard) => {
                    self.active.store(true, Ordering::Release);
                    let request = RequestGuard {
                        _lock: guard,
                        session: self,
                    };
                    check_abort(cancel, &self.retired)?;
                    return Ok(request);
                }
                Err(TryLockError::Poisoned(poison)) => {
                    self.active.store(true, Ordering::Release);
                    let request = RequestGuard {
                        _lock: poison.into_inner(),
                        session: self,
                    };
                    check_abort(cancel, &self.retired)?;
                    return Ok(request);
                }
                Err(TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return Err(Failure::Timeout);
                    }
                    thread::sleep(POLL);
                }
            }
        }
    }

    pub(super) fn retire_async(self: &Arc<Self>, interrupt: Option<(String, String)>) {
        self.retired.store(true, Ordering::Release);
        if self.cleanup_scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let session = Arc::clone(self);
        if thread::Builder::new()
            .name("skyrise-app-server-retire".into())
            .spawn(move || session.run_retire(interrupt))
            .is_err()
        {
            if let Some(runtime) = lock(&self.state).runtime.take() {
                runtime.cleanup();
            }
        }
    }

    fn run_retire(&self, interrupt: Option<(String, String)>) {
        let deadline = Instant::now() + RETIRE_LOCK_WAIT;
        let guard = loop {
            match self.request_lock.try_lock() {
                Ok(guard) => break Some(guard),
                Err(TryLockError::Poisoned(poison)) => break Some(poison.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(TryLockError::WouldBlock) => break None,
            }
        };
        let (runtime, thread_id) = {
            let mut state = lock(&self.state);
            let runtime = state.runtime.take();
            let thread_id = state.thread_id.take();
            state.turns = 0;
            state.last_activity = Instant::now();
            (runtime, thread_id)
        };
        if let Some(runtime) = runtime {
            if guard.is_some() {
                if let Some((thread, turn)) = interrupt {
                    if thread_id.as_deref() == Some(thread.as_str()) {
                        runtime.interrupt_and_wait(&thread, &turn, CANCEL_GRACE);
                    }
                }
            }
            runtime.cleanup();
        }
    }

    fn ensure_thread(
        &self,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<(Arc<Runtime>, String, bool), Failure> {
        check_abort(cancel, &self.retired)?;
        if self.can_reuse_thread(Instant::now()) {
            let pair = {
                let state = lock(&self.state);
                state
                    .runtime
                    .as_ref()
                    .zip(state.thread_id.as_ref())
                    .map(|(rt, tid)| (Arc::clone(rt), tid.clone()))
            };
            if let Some((runtime, thread_id)) = pair {
                check_abort(cancel, &self.retired)?;
                return Ok((runtime, thread_id, true));
            }
        } else {
            let old = {
                let mut state = lock(&self.state);
                let old = state.runtime.take();
                state.thread_id = None;
                state.turns = 0;
                old
            };
            if let Some(old) = old {
                old.cleanup();
            }
        }
        let (runtime, thread_id) = self.start_thread(deadline, cancel)?;
        check_abort(cancel, &self.retired)?;
        Ok((runtime, thread_id, false))
    }

    fn start_thread(
        &self,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<(Arc<Runtime>, String), Failure> {
        check_abort(cancel, &self.retired)?;
        let runtime = Runtime::spawn().map_err(|_| Failure::Connection)?;
        {
            let mut state = lock(&self.state);
            if self.retired.load(Ordering::Acquire) {
                drop(state);
                runtime.cleanup();
                return Err(Failure::Retired);
            }
            state.runtime = Some(Arc::clone(&runtime));
            state.thread_id = None;
            state.turns = 0;
            state.last_activity = Instant::now();
        }
        let init_deadline = (deadline).min(Instant::now() + INIT_TIMEOUT);
        let init_id = runtime.next_id();
        let init = json!({
            "id": init_id, "method": "initialize",
            "params": {
                "clientInfo": {"name": "skyrise", "title": "SkyRise text-only planner", "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi": true},
            },
        });
        runtime.send(&init).map_err(|_| Failure::Connection)?;
        wait_for_response(
            &runtime,
            init_id,
            init_deadline,
            cancel,
            &self.retired,
            None,
        )?;
        runtime
            .send(&json!({"method": "initialized", "params": {}}))
            .map_err(|_| Failure::Connection)?;

        let thread_req = runtime.next_id();
        let cwd = runtime
            .cwd_string()
            .ok_or(Failure::Protocol("应用服务器工作目录不可用。"))?;
        let params = json!({
            "model": flash::MODEL, "allowProviderModelFallback": false, "ephemeral": true,
            "cwd": cwd, "sandbox": "read-only", "approvalPolicy": "never",
        });
        runtime
            .send(&json!({"id": thread_req, "method": "thread/start", "params": params}))
            .map_err(|_| Failure::Connection)?;
        let result =
            wait_for_response(&runtime, thread_req, deadline, cancel, &self.retired, None)?;
        let thread_id = parse_thread_start_result(&result)?;

        let mut state = lock(&self.state);
        let same_runtime = state
            .runtime
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &runtime));
        if self.retired.load(Ordering::Acquire) || !same_runtime {
            drop(state);
            runtime.cleanup();
            return Err(Failure::Retired);
        }
        state.thread_id = Some(thread_id.clone());
        state.turns = 0;
        state.last_activity = Instant::now();
        Ok((runtime, thread_id))
    }

    fn run_request(
        &self,
        active_turn: &mut Option<(String, String)>,
        deadline: Instant,
        input: &str,
        cancel: &AtomicBool,
    ) -> Result<(String, bool), Failure> {
        let (runtime, thread_id, reused) = self.ensure_thread(deadline, cancel)?;
        check_abort(cancel, &self.retired)?;
        let request_id = runtime.next_id();
        let params = json!({"threadId": thread_id, "model": flash::MODEL, "effort": "low", "input": [{"type": "text", "text": input}]});
        runtime
            .send(&json!({"id": request_id, "method": "turn/start", "params": params}))
            .map_err(|_| Failure::Connection)?;
        let mut buffered = Vec::new();
        let ack = wait_for_response(
            &runtime,
            request_id,
            deadline,
            cancel,
            &self.retired,
            Some(&mut buffered),
        )?;
        let turn_id = parse_turn_start_result(&ack, &thread_id)?;
        *active_turn = Some((thread_id.clone(), turn_id.clone()));
        check_abort(cancel, &self.retired)?;
        let reply = wait_for_turn(
            &runtime,
            &thread_id,
            &turn_id,
            deadline,
            cancel,
            &self.retired,
            buffered,
        )?;
        Ok((reply, reused))
    }

    #[cfg(test)]
    pub(super) fn hold_request_lock(&self) -> MutexGuard<'_, ()> {
        lock(&self.request_lock)
    }
}

pub(super) enum AttemptError {
    RetiredBeforeDispatch,
    Failed(String),
}

pub(super) fn session_attempt(
    session: &Arc<Session>,
    input: &str,
    source: &str,
    anchor: &str,
    cancel: &AtomicBool,
) -> Result<(Side, bool), AttemptError> {
    let deadline = Instant::now() + OVERALL_TIMEOUT;
    let _request = match session.acquire_request(deadline, cancel) {
        Ok(guard) => guard,
        Err(Failure::Retired) => return Err(AttemptError::RetiredBeforeDispatch),
        Err(failure) => return Err(AttemptError::Failed(failure.message())),
    };
    let mut active_turn = None;
    match session.run_request(&mut active_turn, deadline, input, cancel) {
        Ok((reply, reused)) => {
            if cancel.load(Ordering::Acquire) {
                session.retire_async(None);
                return Err(AttemptError::Failed(Failure::Cancelled.message()));
            }
            if session.retired.load(Ordering::Acquire) {
                session.retire_async(None);
                return Err(AttemptError::Failed(Failure::Retired.message()));
            }
            if session.record_completed_turn() {
                session.retire_async(None);
            }
            flash::parse_action(&reply, source, anchor)
                .map(|side| (side, reused))
                .map_err(AttemptError::Failed)
        }
        Err(Failure::Cancelled) => {
            session.retire_async(active_turn);
            Err(AttemptError::Failed(Failure::Cancelled.message()))
        }
        Err(Failure::Retired) => {
            session.retire_async(None);
            Err(AttemptError::Failed(Failure::Retired.message()))
        }
        Err(failure) => {
            session.cleanup_current_sync();
            Err(AttemptError::Failed(failure.message()))
        }
    }
}

#[cfg(test)]
pub(super) fn session_plan(
    session: &Arc<Session>,
    input: &str,
    source: &str,
    anchor: &str,
    cancel: &AtomicBool,
) -> Result<(Side, bool), String> {
    session_attempt(session, input, source, anchor, cancel).map_err(|error| match error {
        AttemptError::RetiredBeforeDispatch => Failure::Retired.message(),
        AttemptError::Failed(message) => message,
    })
}
