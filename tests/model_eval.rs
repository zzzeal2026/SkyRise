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
        Ok("cli") | Err(_) => Backend::Cli,
        _ => panic!("choose cli or api"),
    };
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../fixtures/flash-eval.json")).unwrap();
    let mut passed = 0;
    println!("model={} channel={backend:?}", skyrise::flash::MODEL);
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
        let ok = got == c.expected;
        println!(
            "{}\t{}\t{}\t{}\t{} ms",
            c.id,
            c.expected,
            got,
            if ok { "PASS" } else { "FAIL" },
            now.elapsed().as_millis()
        );
        passed += usize::from(ok);
    }
    println!("score {passed}/{}", cases.len());
    assert_eq!(passed, cases.len());
}
