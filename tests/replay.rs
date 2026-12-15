use std::fs;
use std::path::PathBuf;

use serde::Deserialize;
use skyrise::engine::{bind, replay, Event, Mention, Plan, Side};

const FIXTURE_RELATIVE: &str = "../fixtures/point-and-correct.json";

#[derive(Debug, Deserialize)]
struct Fixture {
    cases: Vec<FixtureCase>,
}

#[derive(Debug, Deserialize)]
struct FixtureCase {
    id: String,
    events: Vec<Event>,
    expect: Expectation,
}

#[derive(Debug, Deserialize)]
struct Expectation {
    commits: Vec<Plan>,
    outcome: String,
}

fn load_fixture() -> Fixture {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(FIXTURE_RELATIVE);
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
    serde_json::from_str(&raw).expect("fixture JSON must deserialize")
}

fn mention(word: &str, start: u64, end: u64) -> Mention {
    Mention {
        word: word.to_string(),
        start,
        end,
    }
}

fn point_event(t: u64, target: Option<&str>) -> Event {
    Event::Point {
        t,
        target: target.map(str::to_string),
    }
}

fn partial_event(t: u64, text: &str) -> Event {
    Event::Partial {
        t,
        text: text.to_string(),
    }
}

fn final_event(t: u64, text: &str, mentions: Vec<Mention>) -> Event {
    Event::Final {
        t,
        text: text.to_string(),
        mentions,
    }
}

fn plan_event(t: u64, rev: u32, source: &str, anchor: &str, side: Side) -> Event {
    Event::Plan {
        t,
        rev,
        source: source.to_string(),
        anchor: anchor.to_string(),
        side,
    }
}

fn confirm_event(t: u64, rev: u32) -> Event {
    Event::Confirm { t, rev }
}

fn correct_event(t: u64, rev: u32, text: &str) -> Event {
    Event::Correct {
        t,
        rev,
        text: text.to_string(),
    }
}

fn changed_event(t: u64, target: &str) -> Event {
    Event::Changed {
        t,
        target: target.to_string(),
    }
}

fn plan(rev: u32, source: &str, anchor: &str, side: Side) -> Plan {
    Plan {
        rev,
        source: source.to_string(),
        anchor: anchor.to_string(),
        side,
    }
}

#[test]
fn fixture_cases_validate_all_nine_scenarios() {
    let fixture = load_fixture();
    assert_eq!(fixture.cases.len(), 9);

    let mut ids = Vec::new();
    for case in fixture.cases {
        ids.push(case.id.clone());
        let report = replay(&case.events);
        assert_eq!(
            report.commits, case.expect.commits,
            "commits mismatch in fixture case {}",
            case.id
        );
        assert_eq!(
            report.outcome, case.expect.outcome,
            "outcome mismatch in fixture case {}",
            case.id
        );
    }

    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 9, "fixture case ids must be unique");
}

#[test]
fn binding_threshold_blank_time_and_clock_errors() {
    let target = mention("这个", 0, 1000);
    let a_at_zero = (0, Some("A".to_string()));

    assert_eq!(
        bind(&[a_at_zero.clone(), (700, None)], &target),
        Some("A".to_string())
    );
    assert_eq!(bind(&[a_at_zero.clone(), (699, None)], &target), None);
    assert_eq!(
        bind(
            &[a_at_zero.clone(), (300, None), (600, Some("A".to_string()))],
            &target
        ),
        Some("A".to_string())
    );
    assert_eq!(
        bind(
            &[a_at_zero.clone(), (300, None), (700, Some("A".to_string()))],
            &target
        ),
        None
    );
    assert_eq!(
        bind(&[a_at_zero.clone(), (500, Some("C".to_string()))], &target),
        None
    );
    assert_eq!(
        bind(
            &[
                a_at_zero.clone(),
                (500, Some("B".to_string())),
                (400, Some("C".to_string()))
            ],
            &target
        ),
        None
    );
    assert_eq!(bind(&[a_at_zero], &mention("这个", 500, 500)), None);
}

#[test]
fn timing_partial_freezes_confirm_and_final_requires_fresh_plan() {
    let mentions = vec![mention("这个", 100, 200), mention("那个", 200, 300)];
    let mut events = vec![
        point_event(100, Some("A")),
        point_event(200, Some("B")),
        final_event(300, "把这个放到那个右边", mentions.clone()),
        plan_event(400, 1, "A", "B", Side::Right),
        partial_event(450, "等等，放到下面"),
        confirm_event(500, 1),
    ];

    let frozen = replay(&events);
    assert!(frozen.commits.is_empty());
    assert_eq!(frozen.outcome, "preview");

    events.push(final_event(600, "把这个放到那个右边", mentions));
    events.push(confirm_event(700, 1));
    let after_final = replay(&events);
    assert!(after_final.commits.is_empty());
    assert_eq!(after_final.outcome, "preview");

    events.push(plan_event(800, 1, "A", "B", Side::Right));
    events.push(confirm_event(900, 1));
    let committed = replay(&events);
    assert_eq!(committed.commits, vec![plan(1, "A", "B", Side::Right)]);
    assert_eq!(committed.outcome, "committed");
}

#[test]
fn confirm_before_final_never_commits_even_with_pre_final_plan() {
    let mut events = vec![
        point_event(100, Some("A")),
        point_event(200, Some("B")),
        plan_event(300, 1, "A", "B", Side::Right),
        confirm_event(400, 1),
    ];

    let premature = replay(&events);
    assert!(premature.commits.is_empty());
    assert_eq!(premature.outcome, "preview");

    events.push(final_event(500, "把 A 放到 B 右边", vec![]));
    events.push(confirm_event(600, 1));
    let pre_final_plan_not_authorized = replay(&events);
    assert!(pre_final_plan_not_authorized.commits.is_empty());
    assert_eq!(pre_final_plan_not_authorized.outcome, "preview");

    events.push(plan_event(700, 1, "A", "B", Side::Right));
    events.push(confirm_event(800, 1));
    let committed = replay(&events);
    assert_eq!(committed.commits, vec![plan(1, "A", "B", Side::Right)]);
    assert_eq!(committed.outcome, "committed");
}

#[test]
fn object_change_invalidates_plan_and_unrelated_change_does_not() {
    let mentions = vec![mention("这个", 100, 200), mention("那个", 300, 380)];

    let invalidated = replay(&[
        point_event(100, Some("A")),
        point_event(300, Some("B")),
        final_event(400, "把这个放到那个右边", mentions.clone()),
        plan_event(500, 1, "A", "B", Side::Right),
        changed_event(600, "B"),
        confirm_event(700, 1),
    ]);
    assert!(invalidated.commits.is_empty());
    assert_eq!(invalidated.outcome, "invalidated");

    let unrelated = replay(&[
        point_event(100, Some("A")),
        point_event(300, Some("B")),
        final_event(400, "把这个放到那个右边", mentions),
        plan_event(500, 1, "A", "B", Side::Right),
        changed_event(600, "C"),
        confirm_event(700, 1),
    ]);
    assert_eq!(unrelated.commits, vec![plan(1, "A", "B", Side::Right)]);
    assert_eq!(unrelated.outcome, "committed");
}

#[test]
fn invalidated_state_cannot_revive_in_same_round() {
    let report = replay(&[
        point_event(100, Some("A")),
        point_event(300, Some("B")),
        final_event(
            400,
            "把这个放到那个右边",
            vec![mention("这个", 100, 200), mention("那个", 300, 380)],
        ),
        plan_event(500, 1, "A", "B", Side::Right),
        changed_event(600, "B"),
        point_event(700, Some("B")),
        final_event(
            800,
            "把这个放到那个下面",
            vec![mention("这个", 100, 200), mention("那个", 700, 800)],
        ),
        plan_event(900, 1, "A", "B", Side::Below),
        confirm_event(1000, 1),
    ]);
    assert!(report.commits.is_empty());
    assert_eq!(report.outcome, "invalidated");
}

#[test]
fn expired_plan_and_confirm_after_correction_are_ignored() {
    let mentions = vec![mention("这个", 1100, 1400), mention("那个", 1650, 1950)];
    let events = vec![
        point_event(1000, Some("A")),
        point_event(1600, Some("B")),
        final_event(2000, "把这个放到那个右边", mentions),
        correct_event(2200, 1, "改到下方"),
        plan_event(2400, 1, "A", "B", Side::Right),
        confirm_event(2600, 1),
        plan_event(2800, 2, "A", "B", Side::Below),
        correct_event(2900, 1, "重复的旧改口"),
        confirm_event(3000, 2),
    ];

    let report = replay(&events);
    assert_eq!(report.commits, vec![plan(2, "A", "B", Side::Below)]);
    assert_eq!(report.outcome, "committed");
}

#[test]
fn repeated_final_supersedes_old_plan_and_requires_fresh_plan() {
    let mentions = vec![mention("这个", 100, 200), mention("那个", 300, 380)];
    let duplicate = replay(&[
        point_event(100, Some("A")),
        point_event(300, Some("B")),
        final_event(400, "把这个放到那个右边", mentions.clone()),
        plan_event(500, 1, "A", "B", Side::Right),
        final_event(600, "把这个放到那个右边", mentions.clone()),
        confirm_event(700, 1),
    ]);
    assert!(duplicate.commits.is_empty());
    assert_eq!(duplicate.outcome, "preview");

    let duplicate_then_fresh_plan = replay(&[
        point_event(100, Some("A")),
        point_event(300, Some("B")),
        final_event(400, "把这个放到那个右边", mentions.clone()),
        plan_event(500, 1, "A", "B", Side::Right),
        final_event(600, "把这个放到那个右边", mentions.clone()),
        confirm_event(700, 1),
        plan_event(800, 1, "A", "B", Side::Right),
        confirm_event(900, 1),
    ]);
    assert_eq!(
        duplicate_then_fresh_plan.commits,
        vec![plan(1, "A", "B", Side::Right)]
    );
    assert_eq!(duplicate_then_fresh_plan.outcome, "committed");

    let changed_final = replay(&[
        point_event(100, Some("A")),
        point_event(300, Some("B")),
        final_event(400, "把这个放到那个右边", mentions.clone()),
        plan_event(500, 1, "A", "B", Side::Right),
        final_event(600, "把这个放到那个下面", mentions),
        confirm_event(700, 1),
        plan_event(800, 1, "A", "B", Side::Below),
        confirm_event(900, 1),
    ]);
    assert_eq!(changed_final.commits, vec![plan(1, "A", "B", Side::Below)]);
    assert_eq!(changed_final.outcome, "committed");
}

#[test]
fn conflicting_plans_for_same_revision_require_clarification() {
    let setup = [
        point_event(0, Some("A")),
        point_event(100, Some("B")),
        final_event(
            300,
            "把这个放到那个右边",
            vec![mention("这个", 0, 100), mention("那个", 100, 200)],
        ),
    ];

    let mut conflict = setup.to_vec();
    conflict.push(plan_event(400, 1, "A", "B", Side::Right));
    conflict.push(plan_event(500, 1, "A", "B", Side::Below));
    conflict.push(confirm_event(600, 1));
    let report = replay(&conflict);
    assert!(report.commits.is_empty());
    assert_eq!(report.outcome, "clarify");

    let mut conflict_then_retry = conflict;
    conflict_then_retry.push(plan_event(700, 1, "A", "B", Side::Right));
    conflict_then_retry.push(confirm_event(800, 1));
    let report = replay(&conflict_then_retry);
    assert!(report.commits.is_empty());
    assert_eq!(report.outcome, "clarify");

    let mut duplicate_plan = setup.to_vec();
    duplicate_plan.push(plan_event(400, 1, "A", "B", Side::Right));
    duplicate_plan.push(plan_event(500, 1, "A", "B", Side::Right));
    duplicate_plan.push(confirm_event(600, 1));
    let report = replay(&duplicate_plan);
    assert_eq!(report.commits, vec![plan(1, "A", "B", Side::Right)]);
    assert_eq!(report.outcome, "committed");
}

#[test]
fn invalid_plan_ids_mention_shapes_and_empty_text_require_clarification() {
    let base = [
        point_event(0, Some("A")),
        point_event(100, Some("B")),
        final_event(
            300,
            "把这个放到那个右边",
            vec![mention("这个", 0, 100), mention("那个", 100, 200)],
        ),
    ];

    for (source, anchor) in [("", "B"), ("A", "   "), ("A", "A")] {
        let mut events = base.to_vec();
        events.push(plan_event(400, 1, source, anchor, Side::Right));
        events.push(confirm_event(500, 1));
        let report = replay(&events);
        assert!(report.commits.is_empty(), "plan {source:?}/{anchor:?}");
        assert_eq!(report.outcome, "clarify");
    }

    let too_many_mentions = replay(&[
        point_event(0, Some("A")),
        point_event(100, Some("B")),
        point_event(200, Some("C")),
        final_event(
            400,
            "把这个放到那个右边",
            vec![
                mention("这个", 0, 100),
                mention("那个", 100, 200),
                mention("它", 200, 300),
            ],
        ),
        plan_event(500, 1, "A", "B", Side::Right),
        confirm_event(600, 1),
    ]);
    assert!(too_many_mentions.commits.is_empty());
    assert_eq!(too_many_mentions.outcome, "clarify");

    let reversed_mentions = replay(&[
        point_event(0, Some("A")),
        point_event(100, Some("B")),
        final_event(
            300,
            "把这个放到那个右边",
            vec![mention("那个", 100, 200), mention("这个", 0, 100)],
        ),
        plan_event(400, 1, "A", "B", Side::Right),
        confirm_event(500, 1),
    ]);
    assert!(reversed_mentions.commits.is_empty());
    assert_eq!(reversed_mentions.outcome, "clarify");

    let overlapping_mentions = replay(&[
        point_event(0, Some("A")),
        point_event(900, Some("B")),
        final_event(
            1200,
            "把这个放到那个右边",
            vec![mention("这个", 0, 1000), mention("那个", 900, 1100)],
        ),
        plan_event(1300, 1, "A", "B", Side::Right),
        confirm_event(1400, 1),
    ]);
    assert!(overlapping_mentions.commits.is_empty());
    assert_eq!(overlapping_mentions.outcome, "clarify");

    let end_after_final = replay(&[
        point_event(0, Some("A")),
        point_event(100, Some("B")),
        final_event(
            150,
            "把这个放到那个右边",
            vec![mention("这个", 0, 100), mention("那个", 100, 200)],
        ),
        plan_event(200, 1, "A", "B", Side::Right),
        confirm_event(300, 1),
    ]);
    assert!(end_after_final.commits.is_empty());
    assert_eq!(end_after_final.outcome, "clarify");

    let empty_text = replay(&[
        point_event(0, Some("A")),
        point_event(100, Some("B")),
        final_event(300, "   ", vec![]),
        plan_event(400, 1, "A", "B", Side::Right),
        confirm_event(500, 1),
    ]);
    assert!(empty_text.commits.is_empty());
    assert_eq!(empty_text.outcome, "clarify");
}

#[test]
fn mismatched_or_ambiguous_mentions_require_clarification() {
    let mismatched = replay(&[
        point_event(1000, Some("A")),
        point_event(1600, Some("B")),
        point_event(2200, Some("C")),
        final_event(
            3200,
            "把这个放到那个右边",
            vec![mention("这个", 1100, 1500), mention("那个", 1700, 2100)],
        ),
        plan_event(3300, 1, "A", "C", Side::Right),
        confirm_event(3500, 1),
    ]);
    assert!(mismatched.commits.is_empty());
    assert_eq!(mismatched.outcome, "clarify");

    let ambiguous = replay(&[
        point_event(300, Some("A")),
        point_event(500, Some("C")),
        final_event(900, "把这个放到B右边", vec![mention("这个", 300, 700)]),
        plan_event(1000, 1, "A", "B", Side::Right),
        confirm_event(1100, 1),
    ]);
    assert!(ambiguous.commits.is_empty());
    assert_eq!(ambiguous.outcome, "clarify");
}

#[test]
fn explicit_first_second_mapping_and_no_mentions_final_commit() {
    let mapped = replay(&[
        point_event(0, Some("A")),
        point_event(100, Some("B")),
        final_event(
            300,
            "把这个放到那个右边",
            vec![mention("这个", 0, 100), mention("那个", 100, 200)],
        ),
        plan_event(400, 1, "A", "B", Side::Right),
        confirm_event(500, 1),
    ]);
    assert_eq!(mapped.commits, vec![plan(1, "A", "B", Side::Right)]);
    assert_eq!(mapped.outcome, "committed");

    let no_mentions = replay(&[
        point_event(0, Some("A")),
        point_event(100, Some("B")),
        final_event(300, "把 A 放到 B 右边", vec![]),
        plan_event(400, 1, "A", "B", Side::Right),
        confirm_event(500, 1),
    ]);
    assert_eq!(no_mentions.commits, vec![plan(1, "A", "B", Side::Right)]);
    assert_eq!(no_mentions.outcome, "committed");

    let single_mention_explicit_anchor = replay(&[
        point_event(100, Some("A")),
        final_event(200, "把这个放到 B 右边", vec![mention("这个", 100, 200)]),
        plan_event(300, 1, "A", "B", Side::Right),
        confirm_event(400, 1),
    ]);
    assert_eq!(
        single_mention_explicit_anchor.commits,
        vec![plan(1, "A", "B", Side::Right)]
    );
    assert_eq!(single_mention_explicit_anchor.outcome, "committed");
}
