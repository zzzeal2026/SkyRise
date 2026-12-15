//! Explicitly opt in; never contact a model during normal cargo test.
use serde::Deserialize;
use skyrise::planner::{decide, Backend};
use std::{sync::atomic::AtomicBool, time::Instant};

#[derive(Deserialize)]
struct Case {
    id: String,
    source: String,
    anchor: String,
    text: String,
    expected: String,
}

#[test]
#[ignore = "requires an authenticated CLI with deepseek-flash, or DEEPSEEK_API_KEY for api"]
fn flash_eval() {
    let backend = match std::env::var("SKYRISE_EVAL_BACKEND").as_deref() {
        Ok("api") => Backend::Api,
        Ok("server") => Backend::Server,
        Ok("cli") | Err(_) => Backend::Cli,
        _ => panic!("choose server, cli or api"),
    };
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../fixtures/flash-eval.json")).unwrap();
    let mut passed = 0;
    println!("model={} channel={backend:?}", skyrise::flash::MODEL);
    let mut timings = Vec::new();
    for c in &cases {
        let now = Instant::now();
        let got = match decide(
            backend,
            &c.text,
            &c.source,
            &c.anchor,
            &AtomicBool::new(false),
        ) {
            Ok(side) => format!("{side:?}").to_lowercase(),
            Err(s) if s == skyrise::flash::CLARIFY => "clarify".to_owned(),
            Err(s) => format!("ERROR: {s}"),
        };
        let elapsed = now.elapsed().as_millis();
        timings.push(elapsed);
        let ok = got == c.expected;
        println!(
            "{}\t{}\t{}\t{}\t{} ms",
            c.id,
            c.expected,
            got,
            if ok { "PASS" } else { "FAIL" },
            elapsed
        );
        passed += usize::from(ok);
    }
    if matches!(backend, Backend::Server) {
        skyrise::app_server::reset("standalone");
        let (cold, warm) = timings.split_first_mut().unwrap();
        warm.sort_unstable();
        if !warm.is_empty() {
            let mid = (warm[(warm.len() - 1) / 2] + warm[warm.len() / 2]) as f64 / 2.0;
            println!(
                "first request {cold} ms; subsequent median {mid} ms (n={})",
                warm.len()
            );
        }
    }
    println!("score {passed}/{}", cases.len());
    assert_eq!(passed, cases.len());
}
