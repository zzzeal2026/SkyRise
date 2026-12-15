use super::protocol::{parse_thread_start_result, parse_turn_start_result, wait_for_turn};
use super::session::{session_plan, IDLE_TIMEOUT, MAX_TURNS};
use super::transport::{Inbound, Runtime};
use super::*;
use crate::flash;
use serde_json::{json, Value};
use std::io::{self, Write};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{sync_channel, SyncSender};

static TEST_CLIENT_SEQ: AtomicU64 = AtomicU64::new(1);

struct SharedWriter(Arc<Mutex<Vec<u8>>>);

impl Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        lock(&self.0).extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn test_runtime() -> (Arc<Runtime>, SyncSender<Inbound>, Arc<Mutex<Vec<u8>>>) {
    let (tx, rx) = sync_channel(256);
    let sink = Arc::new(Mutex::new(Vec::new()));
    let runtime = Arc::new(Runtime {
        child: Mutex::new(None),
        stdin: Mutex::new(Some(
            Box::new(SharedWriter(Arc::clone(&sink))) as Box<dyn Write + Send>
        )),
        job: Mutex::new(None),
        cwd: Mutex::new(None),
        reader: Mutex::new(None),
        events: Mutex::new(rx),
        overflow: Arc::new(AtomicBool::new(false)),
        next_id: AtomicU64::new(1),
        cleanup_lock: Mutex::new(()),
        cleaned: AtomicBool::new(false),
    });
    (runtime, tx, sink)
}

fn session_with(runtime: Arc<Runtime>, thread_id: &str, turns: u32) -> Arc<Session> {
    let session = Arc::new(Session::new());
    {
        let mut state = lock(&session.state);
        state.runtime = Some(runtime);
        state.thread_id = Some(thread_id.to_string());
        state.turns = turns;
        state.last_activity = Instant::now();
    }
    session
}

fn sent_messages(sink: &Arc<Mutex<Vec<u8>>>) -> Vec<Value> {
    let bytes = lock(sink).clone();
    String::from_utf8(bytes)
        .unwrap()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn send(tx: &SyncSender<Inbound>, value: Value) {
    tx.send(Inbound::Value(value)).unwrap();
}

fn agent_event(thread: &str, turn: &str, text: &str) -> Value {
    json!({"method": "item/completed", "params": {"threadId": thread, "turnId": turn, "item": {"type": "agentMessage", "text": text}}})
}

fn completed_event(thread: &str, turn: &str, status: &str) -> Value {
    json!({"method": "turn/completed", "params": {"threadId": thread, "turn": {"id": turn, "status": status}}})
}

fn turn_ack(id: u64, turn: &str) -> Value {
    json!({"id": id, "result": {"turn": {"id": turn}}})
}

fn wait_for(mut predicate: impl FnMut() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    predicate()
}

const RIGHT: &str = r#"{"action":"move","source":"A","anchor":"B","side":"right"}"#;
const LEFT: &str = r#"{"action":"move","source":"A","anchor":"B","side":"left"}"#;

#[test]
fn reuses_thread_and_ignores_late_or_duplicate_results() {
    let (rt, tx, sink) = test_runtime();
    let session = session_with(Arc::clone(&rt), "thread-1", 0);
    send(&tx, json!({"id": 99, "result": {"stale": true}}));
    send(
        &tx,
        json!({"method": "error", "params": {"threadId": "thread-1", "turnId": "old-turn"}}),
    );
    send(&tx, turn_ack(1, "turn-1"));
    send(&tx, agent_event("thread-1", "old-turn", "stale"));
    send(&tx, completed_event("thread-1", "old-turn", "completed"));
    send(&tx, agent_event("other-thread", "turn-1", "wrong thread"));
    send(&tx, agent_event("thread-1", "turn-1", RIGHT));
    send(&tx, completed_event("thread-1", "turn-1", "completed"));

    let first = session_plan(&session, "prompt-1", "A", "B", &AtomicBool::new(false));
    assert_eq!(first, Ok((Side::Right, true)));
    assert_eq!(lock(&session.state).turns, 1);
    assert!(!rt.cleaned.load(Ordering::Acquire));

    send(&tx, agent_event("thread-1", "turn-1", "late duplicate"));
    send(&tx, completed_event("thread-1", "turn-1", "completed"));
    send(&tx, turn_ack(2, "turn-2"));
    send(&tx, agent_event("thread-1", "turn-2", LEFT));
    send(&tx, completed_event("thread-1", "turn-2", "completed"));

    let second = session_plan(&session, "prompt-2", "A", "B", &AtomicBool::new(false));
    assert_eq!(second, Ok((Side::Left, true)));
    assert_eq!(lock(&session.state).turns, 2);

    let sent = sent_messages(&sink);
    let starts: Vec<&Value> = sent
        .iter()
        .filter(|v| v["method"] == "turn/start")
        .collect();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0]["params"]["model"], flash::MODEL);
    assert_eq!(starts[0]["params"]["effort"], "low");
    assert_eq!(starts[0]["params"]["threadId"], "thread-1");
    assert_eq!(starts[0]["params"]["input"][0]["text"], "prompt-1");
    assert_eq!(starts[1]["params"]["input"][0]["text"], "prompt-2");
    assert!(!sent
        .iter()
        .any(|v| v["method"] == "turn/steer" || v["method"] == "thread/start"));
}

#[test]
fn duplicate_answers_fail_and_clean_for_reconnect() {
    let (rt, tx, sink) = test_runtime();
    let session = session_with(Arc::clone(&rt), "thread-1", 3);
    send(&tx, turn_ack(1, "turn-1"));
    send(&tx, agent_event("thread-1", "turn-1", RIGHT));
    send(&tx, agent_event("thread-1", "turn-1", LEFT));
    send(&tx, completed_event("thread-1", "turn-1", "completed"));

    let error = session_plan(&session, "prompt", "A", "B", &AtomicBool::new(false)).unwrap_err();
    assert!(error.contains("多个"), "{error}");
    assert!(rt.cleaned.load(Ordering::Acquire));
    assert!(!session.retired.load(Ordering::Acquire));
    let state = lock(&session.state);
    assert!(state.runtime.is_none());
    assert!(state.thread_id.is_none());
    assert_eq!(state.turns, 0);
    drop(state);
    assert_eq!(
        sent_messages(&sink)
            .iter()
            .filter(|v| v["method"] == "turn/start")
            .count(),
        1
    );
}

#[test]
fn thread_start_requires_exact_flash_model() {
    assert_eq!(
        parse_thread_start_result(&json!({"model": flash::MODEL, "thread": {"id": "t1"}})),
        Ok("t1".into())
    );
    for bad in [
        json!({"model": "other", "thread": {"id": "t1"}}),
        json!({"thread": {"id": "t1"}}),
        json!({"model": flash::MODEL, "thread": {}}),
    ] {
        assert!(matches!(
            parse_thread_start_result(&bad),
            Err(Failure::Protocol(_))
        ));
    }
    assert_eq!(
        parse_turn_start_result(&json!({"turn": {"id": "u1"}}), "t1"),
        Ok("u1".into())
    );
    assert!(
        parse_turn_start_result(&json!({"model": "other", "turn": {"id": "u1"}}), "t1").is_err()
    );
    assert!(
        parse_turn_start_result(&json!({"threadId": "t2", "turn": {"id": "u1"}}), "t1").is_err()
    );
}

#[test]
fn cancel_invalidates_result_and_interrupts_in_background() {
    let (rt, tx, sink) = test_runtime();
    let session = session_with(Arc::clone(&rt), "thread-1", 0);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker = {
        let session = Arc::clone(&session);
        let cancel = Arc::clone(&cancel);
        thread::spawn(move || session_plan(&session, "prompt", "A", "B", &cancel))
    };
    assert!(wait_for(
        || sent_messages(&sink)
            .iter()
            .any(|v| v["method"] == "turn/start"),
        Duration::from_secs(1)
    ));
    send(&tx, turn_ack(1, "turn-1"));
    thread::sleep(Duration::from_millis(100));
    let started = Instant::now();
    cancel.store(true, Ordering::Release);
    let error = worker.join().unwrap().unwrap_err();
    assert!(error.contains("停止"), "{error}");
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "cancel blocked for {:?}",
        started.elapsed()
    );
    assert!(wait_for(
        || sent_messages(&sink)
            .iter()
            .any(|v| v["method"] == "turn/interrupt"),
        Duration::from_secs(1)
    ));
    let sent = sent_messages(&sink);
    let interrupt = sent
        .iter()
        .find(|v| v["method"] == "turn/interrupt")
        .unwrap();
    assert_eq!(interrupt["params"]["threadId"], "thread-1");
    assert_eq!(interrupt["params"]["turnId"], "turn-1");
    send(&tx, completed_event("thread-1", "turn-1", "interrupted"));
    assert!(wait_for(
        || rt.cleaned.load(Ordering::Acquire),
        Duration::from_secs(1)
    ));
    assert!(session.retired.load(Ordering::Acquire));
    assert!(lock(&session.state).runtime.is_none());
}

#[test]
fn reset_is_async_and_forgets_client_context() {
    let client = format!(
        "client-{}-{}",
        std::process::id(),
        TEST_CLIENT_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let (session, old) = acquire_session(&client);
    assert!(old.is_empty());
    let (rt, _tx, _sink) = test_runtime();
    {
        let mut state = lock(&session.state);
        state.runtime = Some(Arc::clone(&rt));
        state.thread_id = Some("thread-reset".into());
        state.turns = 2;
    }
    let started = Instant::now();
    reset(&client);
    assert!(
        started.elapsed() < Duration::from_millis(200),
        "reset blocked for {:?}",
        started.elapsed()
    );
    assert!(session.retired.load(Ordering::Acquire));
    assert!(wait_for(
        || rt.cleaned.load(Ordering::Acquire),
        Duration::from_secs(1)
    ));
    let (fresh, old) = acquire_session(&client);
    assert!(old.is_empty());
    assert!(!Arc::ptr_eq(&session, &fresh));
    reset(&client);
}

#[test]
fn server_error_cleans_runtime_and_does_not_resubmit() {
    let (rt, tx, sink) = test_runtime();
    let session = session_with(Arc::clone(&rt), "thread-1", 2);
    send(
        &tx,
        json!({"id": 1, "error": {"code": -32000, "message": "boom"}}),
    );
    let error = session_plan(&session, "prompt", "A", "B", &AtomicBool::new(false)).unwrap_err();
    assert!(error.contains("应用服务器"), "{error}");
    assert!(rt.cleaned.load(Ordering::Acquire));
    assert!(!session.retired.load(Ordering::Acquire));
    {
        let state = lock(&session.state);
        assert!(state.runtime.is_none());
        assert!(state.thread_id.is_none());
        assert_eq!(state.turns, 0);
    }
    assert_eq!(
        sent_messages(&sink)
            .iter()
            .filter(|v| v["method"] == "turn/start")
            .count(),
        1
    );

    let (rt, tx, sink) = test_runtime();
    let session = session_with(Arc::clone(&rt), "thread-1", 0);
    drop(tx);
    let error = session_plan(&session, "prompt", "A", "B", &AtomicBool::new(false)).unwrap_err();
    assert!(error.contains("连接"), "{error}");
    assert!(rt.cleaned.load(Ordering::Acquire));
    assert_eq!(
        sent_messages(&sink)
            .iter()
            .filter(|v| v["method"] == "turn/start")
            .count(),
        1
    );
}

#[test]
fn reuse_policy_enforces_turn_cap_idle_timeout_and_overflow() {
    let (rt, _tx, _sink) = test_runtime();
    let session = session_with(Arc::clone(&rt), "thread-1", MAX_TURNS - 1);
    let now = Instant::now();
    assert!(session.can_reuse_thread(now));
    lock(&session.state).turns = MAX_TURNS;
    assert!(!session.can_reuse_thread(now));
    {
        let mut state = lock(&session.state);
        state.turns = 0;
        state.last_activity = now - IDLE_TIMEOUT - Duration::from_secs(1);
    }
    assert!(!session.can_reuse_thread(now));
    lock(&session.state).last_activity = now;
    rt.overflow.store(true, Ordering::Release);
    assert!(!session.can_reuse_thread(now));
}

#[test]
fn tools_errors_and_server_requests_are_rejected() {
    let cancel = AtomicBool::new(false);
    let retired = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(1);

    let (rt, tx, _sink) = test_runtime();
    send(
        &tx,
        json!({"method": "item/started", "params": {"threadId": "t1", "turnId": "turn-1", "item": {"type": "commandExecution", "command": "dir"}}}),
    );
    let error =
        wait_for_turn(&rt, "t1", "turn-1", deadline, &cancel, &retired, Vec::new()).unwrap_err();
    assert!(matches!(error, Failure::Protocol(_)));

    let (rt, tx, sink) = test_runtime();
    send(
        &tx,
        json!({"id": 77, "method": "item/tool/requestApproval", "params": {}}),
    );
    let error =
        wait_for_turn(&rt, "t1", "turn-1", deadline, &cancel, &retired, Vec::new()).unwrap_err();
    assert!(matches!(error, Failure::Protocol(_)));
    let sent = sent_messages(&sink);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["id"], 77);
    assert_eq!(sent[0]["error"]["code"], -32601);

    let (rt, tx, _sink) = test_runtime();
    send(
        &tx,
        json!({"method": "error", "params": {"threadId": "t1", "turnId": "turn-1"}}),
    );
    assert_eq!(
        wait_for_turn(&rt, "t1", "turn-1", deadline, &cancel, &retired, Vec::new()),
        Err(Failure::Server)
    );

    let (rt, tx, _sink) = test_runtime();
    send(
        &tx,
        json!({"method": "error", "params": {"threadId": "t1", "turnId": "old"}}),
    );
    send(&tx, agent_event("t1", "old", "stale"));
    send(&tx, completed_event("t1", "old", "interrupted"));
    send(&tx, agent_event("t1", "turn-1", "current"));
    send(&tx, completed_event("t1", "turn-1", "completed"));
    assert_eq!(
        wait_for_turn(&rt, "t1", "turn-1", deadline, &cancel, &retired, Vec::new()),
        Ok("current".into())
    );
}

#[test]
fn bounded_output_and_overall_deadline_fail_closed() {
    let (rt, tx, _sink) = test_runtime();
    let timeout = wait_for_turn(
        &rt,
        "t1",
        "turn-1",
        Instant::now() + Duration::from_millis(40),
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        Vec::new(),
    )
    .unwrap_err();
    assert_eq!(timeout, Failure::Timeout);
    for _ in 0..256 {
        let _ = tx.try_send(Inbound::Value(json!({"method": "noise"})));
    }
    rt.overflow.store(true, Ordering::Release);
    let error = wait_for_turn(
        &rt,
        "t1",
        "turn-1",
        Instant::now() + Duration::from_secs(1),
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        Vec::new(),
    )
    .unwrap_err();
    assert!(matches!(error, Failure::Protocol(_)));
}

#[test]
fn queued_waiter_moves_to_fresh_session_without_dispatch() {
    let client = format!(
        "queued-{}-{}",
        std::process::id(),
        TEST_CLIENT_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let (_old_rt, _old_tx, old_sink) = test_runtime();
    let old = session_with(Arc::clone(&_old_rt), "old-thread", 0);
    let (fresh_rt, fresh_tx, fresh_sink) = test_runtime();
    let fresh = session_with(Arc::clone(&fresh_rt), "fresh-thread", 0);
    send(&fresh_tx, turn_ack(1, "fresh-turn"));
    send(&fresh_tx, agent_event("fresh-thread", "fresh-turn", RIGHT));
    send(
        &fresh_tx,
        completed_event("fresh-thread", "fresh-turn", "completed"),
    );

    let lock_guard = old.hold_request_lock();
    let used_old = Arc::new(AtomicBool::new(false));
    let worker = {
        let old = Arc::clone(&old);
        let fresh = Arc::clone(&fresh);
        let used_old = Arc::clone(&used_old);
        let client = client.clone();
        thread::spawn(move || {
            plan_with(
                &client,
                "prompt",
                "A",
                "B",
                &AtomicBool::new(false),
                move || {
                    if used_old.swap(true, Ordering::AcqRel) {
                        (Arc::clone(&fresh), Vec::new())
                    } else {
                        (Arc::clone(&old), Vec::new())
                    }
                },
            )
        })
    };
    thread::sleep(Duration::from_millis(40));
    old.retired.store(true, Ordering::Release);
    drop(lock_guard);

    assert_eq!(worker.join().unwrap(), Ok((Side::Right, true)));
    assert!(used_old.load(Ordering::Acquire));
    assert!(
        sent_messages(&old_sink).is_empty(),
        "waiter must not dispatch to retired session"
    );
    let fresh_sent = sent_messages(&fresh_sink);
    assert_eq!(
        fresh_sent
            .iter()
            .filter(|v| v["method"] == "turn/start")
            .count(),
        1
    );
    assert_eq!(fresh_sent[0]["params"]["threadId"], "fresh-thread");
}

#[test]
fn dispatched_failure_never_retries_or_resubmits() {
    let client = format!(
        "nosubmit-{}-{}",
        std::process::id(),
        TEST_CLIENT_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let (rt, tx, sink) = test_runtime();
    let session = session_with(Arc::clone(&rt), "thread-1", 0);
    send(
        &tx,
        json!({"id": 1, "error": {"code": -32000, "message": "boom"}}),
    );
    let calls = Arc::new(AtomicU64::new(0));
    let result = {
        let session = Arc::clone(&session);
        let calls = Arc::clone(&calls);
        plan_with(
            &client,
            "prompt",
            "A",
            "B",
            &AtomicBool::new(false),
            move || {
                calls.fetch_add(1, Ordering::Relaxed);
                (Arc::clone(&session), Vec::new())
            },
        )
    };
    assert!(result.is_err());
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        sent_messages(&sink)
            .iter()
            .filter(|v| v["method"] == "turn/start")
            .count(),
        1
    );
    assert!(rt.cleaned.load(Ordering::Acquire));
}

#[test]
fn a_progress_message_does_not_authorize_a_move() {
    for with_final in [false, true] {
        let (rt, tx, _) = test_runtime();
        let session = session_with(Arc::clone(&rt), "thread-1", 0);
        send(&tx, turn_ack(1, "turn-1"));
        let mut note = agent_event("thread-1", "turn-1", RIGHT);
        note["params"]["item"]["phase"] = json!("commentary");
        send(&tx, note);
        if with_final {
            let mut answer = agent_event("thread-1", "turn-1", LEFT);
            answer["params"]["item"]["phase"] = json!("final_answer");
            send(&tx, answer);
        }
        send(&tx, completed_event("thread-1", "turn-1", "completed"));
        let output = session_plan(&session, "prompt", "A", "B", &AtomicBool::new(false));
        if with_final {
            assert_eq!(output, Ok((Side::Left, true)));
        } else {
            assert!(output.is_err());
        }
    }
}
