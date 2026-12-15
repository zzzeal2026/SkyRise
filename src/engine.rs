//! Reusable event-time state machine for pointing, corrections, and confirmations.
//!
//! A replay slice represents one interaction round. Terminal states are strict:
//! once a round is clarified, invalidated, committed, or stopped, later events
//! cannot revive it or produce another write in the same round.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A timestamped input event. `t` is the arrival time on the shared monotonic
/// clock; mention `start`/`end` values are audio time on the same clock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Point {
        t: u64,
        target: Option<String>,
    },
    Partial {
        t: u64,
        text: String,
    },
    Final {
        t: u64,
        text: String,
        mentions: Vec<Mention>,
    },
    Plan {
        t: u64,
        rev: u32,
        source: String,
        anchor: String,
        side: Side,
    },
    Correct {
        t: u64,
        rev: u32,
        text: String,
    },
    Confirm {
        t: u64,
        rev: u32,
    },
    Stop {
        t: u64,
    },
    SwitchWindow {
        t: u64,
    },
    Changed {
        t: u64,
        target: String,
    },
}

/// A spoken reference with a half-open audio interval `[start, end)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mention {
    pub word: String,
    pub start: u64,
    pub end: u64,
}

/// Relative placement side for a proposed move.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Right,
    Below,
    Left,
    Above,
}

/// A model-proposed action awaiting validation and local confirmation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub rev: u32,
    pub source: String,
    pub anchor: String,
    pub side: Side,
}

/// Output of replaying one round.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub commits: Vec<Plan>,
    pub outcome: String,
}

const OUTCOME_COMMITTED: &str = "committed";
const OUTCOME_CLARIFY: &str = "clarify";
const OUTCOME_STOPPED: &str = "stopped";
const OUTCOME_INVALIDATED: &str = "invalidated";
const OUTCOME_PREVIEW: &str = "preview";

/// Binds one spoken mention to the object under the pointer.
///
/// Pointer hits persist until the next `point` event. Coverage is accumulated
/// per object over the half-open `[mention.start, mention.end)` interval.
/// Uncovered time, including intervals where `target` is `None`, always counts
/// in the denominator. A unique winner must cover at least 70% of the mention.
/// Invalid intervals (`end <= start`) and non-monotonic point clocks do not bind.
pub fn bind(points: &[(u64, Option<String>)], mention: &Mention) -> Option<String> {
    if mention.end <= mention.start {
        return None;
    }
    if points.windows(2).any(|pair| pair[1].0 < pair[0].0) {
        return None;
    }

    let total = u128::from(mention.end - mention.start);
    let mut coverage: BTreeMap<&str, u128> = BTreeMap::new();

    for (index, (point_t, target)) in points.iter().enumerate() {
        let Some(object) = target.as_deref().filter(|value| !value.is_empty()) else {
            continue;
        };
        let hold_start = *point_t;
        let hold_end = points.get(index + 1).map_or(u64::MAX, |next| next.0);
        let overlap_start = hold_start.max(mention.start);
        let overlap_end = hold_end.min(mention.end);
        if overlap_end > overlap_start {
            *coverage.entry(object).or_insert(0) += u128::from(overlap_end - overlap_start);
        }
    }

    let mut best: Option<(&str, u128)> = None;
    let mut tied = false;
    for (object, covered) in coverage {
        match best {
            None => best = Some((object, covered)),
            Some((_, best_cov)) if covered > best_cov => {
                best = Some((object, covered));
                tied = false;
            }
            Some((_, best_cov)) if covered == best_cov => {
                tied = true;
            }
            _ => {}
        }
    }

    let (object, covered) = best?;
    if tied || covered * 10 < total * 7 {
        return None;
    }
    Some(object.to_string())
}

/// Replays one round of events and returns dispatched commits and the terminal
/// outcome (`committed`, `clarify`, `stopped`, `invalidated`, or `preview`).
///
/// Rules enforced by the machine:
/// - A confirmation can commit only after a meaningful final and a matching
///   plan that was proposed after that final; there is no confirmation queue.
/// - With two mentions, the first binds `source` and the second binds `anchor`.
///   More than two mentions, reversed or overlapping mentions, intervals ending
///   after the final's arrival time, or ambiguous pointer coverage require
///   clarification. A final without mentions may authorize a legal plan.
/// - Empty or whitespace-only final text is rejected. Empty source/anchor,
///   identical source/anchor, and conflicting plans for one revision also
///   require clarification and block confirmation for the round.
/// - A partial freezes confirmation until a final completes; a final supersedes
///   any earlier preview, including a duplicate final.
/// - Corrections bump the revision and invalidate earlier plans. Object changes
///   invalidate rounds whose final bindings or pending plan use that object.
/// - Clarified, invalidated, committed, and stopped states are terminal for the
///   replay slice; re-initiation is a new replay call.
pub fn replay(events: &[Event]) -> Report {
    let mut machine = Machine::new();
    for event in events {
        machine.apply(event);
    }
    Report {
        commits: machine.commits,
        outcome: machine.status.outcome().to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Preview,
    Clarify,
    Invalidated,
    Committed,
    Stopped,
}

impl Status {
    fn outcome(self) -> &'static str {
        match self {
            Status::Preview => OUTCOME_PREVIEW,
            Status::Clarify => OUTCOME_CLARIFY,
            Status::Invalidated => OUTCOME_INVALIDATED,
            Status::Committed => OUTCOME_COMMITTED,
            Status::Stopped => OUTCOME_STOPPED,
        }
    }

    fn is_terminal(self) -> bool {
        self != Status::Preview
    }
}

struct FinalState {
    /// Bound object IDs in mention order. Empty when the final had no mentions.
    bound: Vec<String>,
}

struct Machine {
    points: Vec<(u64, Option<String>)>,
    rev: u32,
    speech_open: bool,
    final_state: Option<FinalState>,
    /// The single accepted plan for the current revision, proposed after the
    /// latest final. A different plan for the same revision is a conflict.
    pending_plan: Option<Plan>,
    commits: Vec<Plan>,
    status: Status,
}

impl Machine {
    fn new() -> Self {
        Self {
            points: Vec::new(),
            rev: 1,
            speech_open: false,
            final_state: None,
            pending_plan: None,
            commits: Vec::new(),
            status: Status::Preview,
        }
    }

    fn apply(&mut self, event: &Event) {
        if self.status.is_terminal() {
            return;
        }
        match event {
            Event::Point { t, target } => {
                self.points.push((*t, target.clone()));
            }
            Event::Partial { text, .. } => {
                if !text.trim().is_empty() {
                    self.speech_open = true;
                }
            }
            Event::Final { t, text, mentions } => {
                self.apply_final(*t, text, mentions);
            }
            Event::Plan {
                rev,
                source,
                anchor,
                side,
                ..
            } => {
                self.apply_plan(*rev, source, anchor, *side);
            }
            Event::Correct { rev, text, .. } => {
                self.apply_correct(*rev, text);
            }
            Event::Confirm { rev, .. } => {
                self.apply_confirm(*rev);
            }
            Event::Stop { .. } | Event::SwitchWindow { .. } => {
                self.pending_plan = None;
                self.speech_open = false;
                self.status = Status::Stopped;
            }
            Event::Changed { target, .. } => {
                self.apply_changed(target);
            }
        }
    }

    fn apply_final(&mut self, final_t: u64, text: &str, mentions: &[Mention]) {
        // Any final closes speech and supersedes an earlier preview, including
        // an identical duplicate final.
        self.speech_open = false;
        self.pending_plan = None;
        self.final_state = None;

        if text.trim().is_empty() || !mention_sequence_is_valid(final_t, mentions) {
            self.status = Status::Clarify;
            return;
        }

        let Some(bound) = mentions
            .iter()
            .map(|mention| bind(&self.points, mention))
            .collect::<Option<Vec<_>>>()
        else {
            self.status = Status::Clarify;
            return;
        };

        self.final_state = Some(FinalState { bound });
    }

    fn apply_plan(&mut self, rev: u32, source: &str, anchor: &str, side: Side) {
        if rev != self.rev {
            return;
        }

        let source_trimmed = source.trim();
        let anchor_trimmed = anchor.trim();
        if source_trimmed.is_empty()
            || anchor_trimmed.is_empty()
            || source_trimmed == anchor_trimmed
        {
            self.pending_plan = None;
            self.status = Status::Clarify;
            return;
        }

        // A plan proposed before a meaningful final, or while a new utterance
        // is still open, is ignored so a later final cannot authorize it.
        if self.speech_open {
            return;
        }
        let Some(final_state) = self.final_state.as_ref() else {
            return;
        };

        let candidate = Plan {
            rev,
            source: source.to_string(),
            anchor: anchor.to_string(),
            side,
        };

        if let Some(previous) = &self.pending_plan {
            if previous != &candidate {
                self.status = Status::Clarify;
            }
            return;
        }

        if let Some(expected_source) = final_state.bound.first() {
            if expected_source != &candidate.source {
                self.status = Status::Clarify;
                return;
            }
        }
        if let Some(expected_anchor) = final_state.bound.get(1) {
            if expected_anchor != &candidate.anchor {
                self.status = Status::Clarify;
                return;
            }
        }

        self.pending_plan = Some(candidate);
    }

    fn apply_correct(&mut self, rev: u32, text: &str) {
        if rev != self.rev || text.trim().is_empty() {
            return;
        }
        self.rev = self.rev.saturating_add(1);
        self.pending_plan = None;
    }

    fn apply_confirm(&mut self, rev: u32) {
        if rev != self.rev || self.speech_open || self.final_state.is_none() {
            return;
        }
        let Some(plan) = self.pending_plan.take() else {
            return;
        };
        self.commits.push(plan);
        self.status = Status::Committed;
    }

    fn apply_changed(&mut self, target: &str) {
        let plan_affected = self
            .pending_plan
            .as_ref()
            .is_some_and(|plan| plan.source == target || plan.anchor == target);
        let final_affected = self
            .final_state
            .as_ref()
            .is_some_and(|final_state| final_state.bound.iter().any(|bound| bound == target));
        if plan_affected || final_affected {
            self.pending_plan = None;
            self.status = Status::Invalidated;
        }
    }
}

/// Validates mention ordering and limits before binding.
///
/// At most two mentions are allowed. The second mention must start after the
/// first, the intervals must not overlap (adjacency is allowed), and no mention
/// may finish after the final event's arrival time.
fn mention_sequence_is_valid(final_t: u64, mentions: &[Mention]) -> bool {
    if mentions.len() > 2 {
        return false;
    }
    for mention in mentions {
        if mention.end <= mention.start || mention.end > final_t {
            return false;
        }
    }
    if mentions.len() == 2 {
        let first = &mentions[0];
        let second = &mentions[1];
        if first.start >= second.start || first.end > second.start {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mention(word: &str, start: u64, end: u64) -> Mention {
        Mention {
            word: word.to_string(),
            start,
            end,
        }
    }

    fn point(t: u64, target: Option<&str>) -> (u64, Option<String>) {
        (t, target.map(str::to_string))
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

    fn correct_event(t: u64, rev: u32, text: &str) -> Event {
        Event::Correct {
            t,
            rev,
            text: text.to_string(),
        }
    }

    fn confirm_event(t: u64, rev: u32) -> Event {
        Event::Confirm { t, rev }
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
    fn bind_requires_at_least_seventy_percent_and_counts_blanks() {
        let target = mention("这个", 0, 1000);

        assert_eq!(
            bind(&[point(0, Some("A")), point(700, None)], &target),
            Some("A".to_string())
        );
        assert_eq!(
            bind(&[point(0, Some("A")), point(699, None)], &target),
            None
        );
        assert_eq!(
            bind(
                &[point(0, Some("A")), point(300, None), point(600, Some("A")),],
                &target
            ),
            Some("A".to_string())
        );
        assert_eq!(
            bind(
                &[point(0, Some("A")), point(300, None), point(700, Some("A")),],
                &target
            ),
            None
        );
    }

    #[test]
    fn bind_handles_small_exact_boundaries_without_float_error() {
        let target = mention("这个", 0, 10);
        assert_eq!(
            bind(&[point(0, Some("A")), point(7, None)], &target),
            Some("A".to_string())
        );
        assert_eq!(bind(&[point(0, Some("A")), point(6, None)], &target), None);

        let uneven = mention("这个", 0, 7);
        assert_eq!(
            bind(&[point(0, Some("A")), point(5, None)], &uneven),
            Some("A".to_string())
        );
        assert_eq!(bind(&[point(0, Some("A")), point(4, None)], &uneven), None);
    }

    #[test]
    fn bind_sums_non_contiguous_holds_for_the_same_object() {
        let target = mention("这个", 0, 1000);
        let points = [
            point(0, Some("A")),
            point(200, None),
            point(300, Some("A")),
            point(500, None),
            point(600, Some("A")),
        ];
        assert_eq!(bind(&points, &target), Some("A".to_string()));
    }

    #[test]
    fn bind_rejects_ties_short_coverage_and_clock_errors() {
        let equal = mention("这个", 0, 1000);
        assert_eq!(
            bind(&[point(0, Some("A")), point(500, Some("C"))], &equal),
            None
        );
        assert_eq!(
            bind(
                &[point(0, Some("A")), point(350, Some("B")), point(700, None)],
                &equal
            ),
            None
        );
        assert_eq!(
            bind(
                &[
                    point(0, Some("A")),
                    point(500, Some("B")),
                    point(400, Some("C"))
                ],
                &equal
            ),
            None
        );
        assert_eq!(
            bind(&[point(1000, Some("A"))], &mention("这个", 100, 100)),
            None
        );
        assert_eq!(
            bind(&[point(1000, Some("A"))], &mention("这个", 200, 100)),
            None
        );
        assert_eq!(
            bind(&[point(1000, Some("A"))], &mention("这个", 0, 1000)),
            None
        );
        assert_eq!(bind(&[], &equal), None);
    }

    #[test]
    fn bind_uses_audio_intervals_not_pointer_position_at_arrival() {
        let points = [
            point(1000, Some("A")),
            point(1600, Some("B")),
            point(2200, Some("C")),
        ];
        assert_eq!(
            bind(&points, &mention("这个", 1100, 1500)),
            Some("A".to_string())
        );
        assert_eq!(
            bind(&points, &mention("那个", 1700, 2100)),
            Some("B".to_string())
        );
        assert_eq!(
            bind(&points, &mention("这个", 2500, 3000)),
            Some("C".to_string())
        );
    }

    #[test]
    fn serde_contract_matches_event_tag_and_side_names() {
        let point_event: Event =
            serde_json::from_str(r#"{"t":1000,"type":"point","target":"A"}"#).unwrap();
        assert_eq!(
            point_event,
            Event::Point {
                t: 1000,
                target: Some("A".to_string())
            }
        );

        let final_event: Event = serde_json::from_str(
            r#"{"t":3200,"type":"final","text":"把这个放到那个右边","mentions":[{"word":"这个","start":1100,"end":1500},{"word":"那个","start":1700,"end":2100}]}"#,
        )
        .unwrap();
        assert_eq!(
            final_event,
            Event::Final {
                t: 3200,
                text: "把这个放到那个右边".to_string(),
                mentions: vec![mention("这个", 1100, 1500), mention("那个", 1700, 2100)],
            }
        );

        let plan_event: Event = serde_json::from_str(
            r#"{"t":3300,"type":"plan","rev":1,"source":"A","anchor":"B","side":"below"}"#,
        )
        .unwrap();
        assert_eq!(
            plan_event,
            Event::Plan {
                t: 3300,
                rev: 1,
                source: "A".to_string(),
                anchor: "B".to_string(),
                side: Side::Below,
            }
        );

        let serialized = serde_json::to_value(Event::SwitchWindow { t: 10 }).unwrap();
        assert_eq!(serialized["type"], "switch_window");

        for (side, expected) in [
            (Side::Right, "right"),
            (Side::Below, "below"),
            (Side::Left, "left"),
            (Side::Above, "above"),
        ] {
            assert_eq!(
                serde_json::to_string(&side).unwrap(),
                format!("\"{expected}\"")
            );
            assert_eq!(
                serde_json::from_str::<Side>(&format!("\"{expected}\"")).unwrap(),
                side
            );
        }

        let report = Report {
            commits: vec![plan(2, "A", "B", Side::Below)],
            outcome: OUTCOME_COMMITTED.to_string(),
        };
        let round_trip: Report =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(round_trip, report);
    }

    #[test]
    fn replay_never_confirms_before_final_or_from_pre_final_plan() {
        let no_final = replay(&[
            point_event(100, Some("A")),
            point_event(200, Some("B")),
            plan_event(300, 1, "A", "B", Side::Right),
            confirm_event(400, 1),
        ]);
        assert!(no_final.commits.is_empty());
        assert_eq!(no_final.outcome, OUTCOME_PREVIEW);

        let pre_final_plan = replay(&[
            point_event(100, Some("A")),
            point_event(200, Some("B")),
            plan_event(300, 1, "A", "B", Side::Right),
            final_event(400, "把 A 放到 B 右边", vec![]),
            confirm_event(500, 1),
        ]);
        assert!(pre_final_plan.commits.is_empty());
        assert_eq!(pre_final_plan.outcome, OUTCOME_PREVIEW);

        let post_final_plan = replay(&[
            point_event(100, Some("A")),
            point_event(200, Some("B")),
            final_event(300, "把 A 放到 B 右边", vec![]),
            plan_event(400, 1, "A", "B", Side::Right),
            confirm_event(500, 1),
        ]);
        assert_eq!(
            post_final_plan.commits,
            vec![plan(1, "A", "B", Side::Right)]
        );
        assert_eq!(post_final_plan.outcome, OUTCOME_COMMITTED);
    }

    #[test]
    fn partial_freezes_confirmation_and_final_requires_new_plan() {
        let mentions = vec![mention("这个", 100, 200), mention("那个", 200, 300)];
        let mut events = vec![
            point_event(100, Some("A")),
            point_event(200, Some("B")),
            final_event(300, "把这个放到那个右边", mentions.clone()),
            plan_event(400, 1, "A", "B", Side::Right),
            partial_event(450, "等等"),
            confirm_event(500, 1),
        ];

        let frozen = replay(&events);
        assert!(frozen.commits.is_empty());
        assert_eq!(frozen.outcome, OUTCOME_PREVIEW);

        events.push(final_event(600, "把这个放到那个右边", mentions));
        events.push(confirm_event(700, 1));
        let after_final = replay(&events);
        assert!(after_final.commits.is_empty());
        assert_eq!(after_final.outcome, OUTCOME_PREVIEW);

        events.push(plan_event(800, 1, "A", "B", Side::Right));
        events.push(confirm_event(900, 1));
        let committed = replay(&events);
        assert_eq!(committed.commits, vec![plan(1, "A", "B", Side::Right)]);
        assert_eq!(committed.outcome, OUTCOME_COMMITTED);
    }

    #[test]
    fn correction_invalidates_old_plan_and_ignores_stale_revisions() {
        let mentions = vec![mention("这个", 1100, 1400), mention("那个", 1650, 1950)];
        let events = vec![
            point_event(1000, Some("A")),
            point_event(1600, Some("B")),
            final_event(2000, "把这个放到那个右边", mentions.clone()),
            correct_event(2200, 1, "改到下方"),
            plan_event(2400, 1, "A", "B", Side::Right),
            confirm_event(2600, 1),
        ];
        let stale = replay(&events);
        assert!(stale.commits.is_empty());
        assert_eq!(stale.outcome, OUTCOME_PREVIEW);

        let mut current = events;
        current.push(plan_event(2800, 2, "A", "B", Side::Below));
        current.push(correct_event(2900, 1, "迟到的旧改口"));
        current.push(confirm_event(3000, 2));
        let report = replay(&current);
        assert_eq!(report.commits, vec![plan(2, "A", "B", Side::Below)]);
        assert_eq!(report.outcome, OUTCOME_COMMITTED);
    }

    #[test]
    fn changed_object_invalidates_dependent_plan_and_unrelated_change_does_not() {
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
        assert_eq!(invalidated.outcome, OUTCOME_INVALIDATED);

        let unrelated = replay(&[
            point_event(100, Some("A")),
            point_event(300, Some("B")),
            final_event(400, "把这个放到那个右边", mentions.clone()),
            plan_event(500, 1, "A", "B", Side::Right),
            changed_event(600, "C"),
            confirm_event(700, 1),
        ]);
        assert_eq!(unrelated.commits, vec![plan(1, "A", "B", Side::Right)]);
        assert_eq!(unrelated.outcome, OUTCOME_COMMITTED);

        let change_before_plan = replay(&[
            point_event(100, Some("A")),
            point_event(300, Some("B")),
            final_event(400, "把这个放到那个右边", mentions),
            changed_event(600, "B"),
            plan_event(700, 1, "A", "B", Side::Right),
            confirm_event(800, 1),
        ]);
        assert!(change_before_plan.commits.is_empty());
        assert_eq!(change_before_plan.outcome, OUTCOME_INVALIDATED);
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
        assert_eq!(report.outcome, OUTCOME_INVALIDATED);
    }

    #[test]
    fn ambiguous_or_inconsistent_bindings_require_clarification() {
        let ambiguous = replay(&[
            point_event(300, Some("A")),
            point_event(500, Some("C")),
            final_event(900, "把这个放到B右边", vec![mention("这个", 300, 700)]),
            plan_event(1000, 1, "A", "B", Side::Right),
            confirm_event(1100, 1),
        ]);
        assert!(ambiguous.commits.is_empty());
        assert_eq!(ambiguous.outcome, OUTCOME_CLARIFY);

        let swapped = replay(&[
            point_event(1000, Some("A")),
            point_event(1600, Some("B")),
            point_event(2200, Some("C")),
            final_event(
                3200,
                "把这个放到那个右边",
                vec![mention("这个", 1100, 1500), mention("那个", 1700, 2100)],
            ),
            plan_event(3300, 1, "B", "A", Side::Right),
            confirm_event(3500, 1),
        ]);
        assert!(swapped.commits.is_empty());
        assert_eq!(swapped.outcome, OUTCOME_CLARIFY);

        let same_bound_object = replay(&[
            point_event(0, Some("A")),
            final_event(
                300,
                "把这个放到那个右边",
                vec![mention("这个", 0, 100), mention("那个", 100, 200)],
            ),
            plan_event(400, 1, "A", "B", Side::Right),
            confirm_event(500, 1),
        ]);
        assert!(same_bound_object.commits.is_empty());
        assert_eq!(same_bound_object.outcome, OUTCOME_CLARIFY);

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
        assert_eq!(single_mention_explicit_anchor.outcome, OUTCOME_COMMITTED);
    }

    #[test]
    fn invalid_plan_source_anchor_are_rejected() {
        let base = [
            point_event(0, Some("A")),
            point_event(100, Some("B")),
            final_event(
                300,
                "把这个放到那个右边",
                vec![mention("这个", 0, 100), mention("那个", 100, 200)],
            ),
        ];

        for (source, anchor) in [("", "B"), ("A", "   "), ("A", "A"), ("A", " A ")] {
            let mut events = base.to_vec();
            events.push(plan_event(400, 1, source, anchor, Side::Right));
            events.push(confirm_event(500, 1));
            let report = replay(&events);
            assert!(report.commits.is_empty(), "plan {source:?}/{anchor:?}");
            assert_eq!(report.outcome, OUTCOME_CLARIFY);
        }
    }

    #[test]
    fn conflicting_plans_for_same_revision_block_confirm() {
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
        assert_eq!(report.outcome, OUTCOME_CLARIFY);

        let mut conflict_then_retry = conflict;
        conflict_then_retry.push(plan_event(700, 1, "A", "B", Side::Right));
        conflict_then_retry.push(confirm_event(800, 1));
        let report = replay(&conflict_then_retry);
        assert!(report.commits.is_empty());
        assert_eq!(report.outcome, OUTCOME_CLARIFY);

        let mut duplicate_plan = setup.to_vec();
        duplicate_plan.push(plan_event(400, 1, "A", "B", Side::Right));
        duplicate_plan.push(plan_event(500, 1, "A", "B", Side::Right));
        duplicate_plan.push(confirm_event(600, 1));
        let report = replay(&duplicate_plan);
        assert_eq!(report.commits, vec![plan(1, "A", "B", Side::Right)]);
        assert_eq!(report.outcome, OUTCOME_COMMITTED);
    }

    #[test]
    fn mention_sequence_validation_rejects_extra_reversed_overlapping_and_late_mentions() {
        let extra = replay(&[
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
        assert!(extra.commits.is_empty());
        assert_eq!(extra.outcome, OUTCOME_CLARIFY);

        let reversed = replay(&[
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
        assert!(reversed.commits.is_empty());
        assert_eq!(reversed.outcome, OUTCOME_CLARIFY);

        let overlapping = replay(&[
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
        assert!(overlapping.commits.is_empty());
        assert_eq!(overlapping.outcome, OUTCOME_CLARIFY);

        let late_end = replay(&[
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
        assert!(late_end.commits.is_empty());
        assert_eq!(late_end.outcome, OUTCOME_CLARIFY);

        let single_late_end = replay(&[
            point_event(0, Some("A")),
            final_event(100, "把这个放到 B 右边", vec![mention("这个", 0, 150)]),
            plan_event(200, 1, "A", "B", Side::Right),
            confirm_event(300, 1),
        ]);
        assert!(single_late_end.commits.is_empty());
        assert_eq!(single_late_end.outcome, OUTCOME_CLARIFY);

        let adjacent = replay(&[
            point_event(0, Some("A")),
            point_event(100, Some("B")),
            final_event(
                200,
                "把这个放到那个右边",
                vec![mention("这个", 0, 100), mention("那个", 100, 200)],
            ),
            plan_event(300, 1, "A", "B", Side::Right),
            confirm_event(400, 1),
        ]);
        assert_eq!(adjacent.commits, vec![plan(1, "A", "B", Side::Right)]);
        assert_eq!(adjacent.outcome, OUTCOME_COMMITTED);
    }

    #[test]
    fn empty_text_is_rejected_or_ignored() {
        let empty_final = replay(&[
            point_event(0, Some("A")),
            point_event(100, Some("B")),
            final_event(300, "", vec![]),
            plan_event(400, 1, "A", "B", Side::Right),
            confirm_event(500, 1),
        ]);
        assert!(empty_final.commits.is_empty());
        assert_eq!(empty_final.outcome, OUTCOME_CLARIFY);

        let whitespace_final = replay(&[
            point_event(0, Some("A")),
            point_event(100, Some("B")),
            final_event(
                300,
                "   ",
                vec![mention("这个", 0, 100), mention("那个", 100, 200)],
            ),
            plan_event(400, 1, "A", "B", Side::Right),
            confirm_event(500, 1),
        ]);
        assert!(whitespace_final.commits.is_empty());
        assert_eq!(whitespace_final.outcome, OUTCOME_CLARIFY);

        let empty_partial_ignored = replay(&[
            point_event(0, Some("A")),
            point_event(100, Some("B")),
            final_event(200, "把 A 放到 B 右边", vec![]),
            plan_event(300, 1, "A", "B", Side::Right),
            partial_event(350, "   "),
            confirm_event(400, 1),
        ]);
        assert_eq!(
            empty_partial_ignored.commits,
            vec![plan(1, "A", "B", Side::Right)]
        );
        assert_eq!(empty_partial_ignored.outcome, OUTCOME_COMMITTED);

        let empty_correct_ignored = replay(&[
            point_event(0, Some("A")),
            point_event(100, Some("B")),
            final_event(200, "把 A 放到 B 右边", vec![]),
            plan_event(300, 1, "A", "B", Side::Right),
            correct_event(350, 1, "  "),
            confirm_event(400, 1),
        ]);
        assert_eq!(
            empty_correct_ignored.commits,
            vec![plan(1, "A", "B", Side::Right)]
        );
        assert_eq!(empty_correct_ignored.outcome, OUTCOME_COMMITTED);
    }

    #[test]
    fn repeated_confirmation_is_idempotent_and_commit_is_terminal() {
        let events = vec![
            point_event(100, Some("A")),
            point_event(200, Some("B")),
            final_event(
                300,
                "把这个放到那个右边",
                vec![mention("这个", 100, 150), mention("那个", 200, 250)],
            ),
            plan_event(400, 1, "A", "B", Side::Right),
            confirm_event(500, 1),
            confirm_event(600, 1),
            confirm_event(700, 1),
            plan_event(800, 2, "A", "B", Side::Below),
            confirm_event(900, 2),
            Event::Stop { t: 1000 },
        ];
        let report = replay(&events);
        assert_eq!(report.commits, vec![plan(1, "A", "B", Side::Right)]);
        assert_eq!(report.outcome, OUTCOME_COMMITTED);
    }

    #[test]
    fn stop_and_switch_window_are_absorbing_terminal_states() {
        let mentions = vec![mention("这个", 100, 150), mention("那个", 200, 250)];
        let stopped = replay(&[
            point_event(100, Some("A")),
            point_event(200, Some("B")),
            partial_event(300, "等等"),
            Event::Stop { t: 350 },
            final_event(450, "把这个放到那个右边", mentions.clone()),
            plan_event(550, 1, "A", "B", Side::Right),
            confirm_event(650, 1),
        ]);
        assert!(stopped.commits.is_empty());
        assert_eq!(stopped.outcome, OUTCOME_STOPPED);

        let switched = replay(&[
            point_event(100, Some("A")),
            point_event(200, Some("B")),
            final_event(300, "把这个放到那个右边", mentions),
            plan_event(400, 1, "A", "B", Side::Right),
            Event::SwitchWindow { t: 500 },
            confirm_event(600, 1),
        ]);
        assert!(switched.commits.is_empty());
        assert_eq!(switched.outcome, OUTCOME_STOPPED);
    }

    #[test]
    fn final_supersedes_pending_plan_and_duplicate_final_requires_new_plan() {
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
        assert_eq!(duplicate.outcome, OUTCOME_PREVIEW);

        let duplicate_then_new_plan = replay(&[
            point_event(100, Some("A")),
            point_event(300, Some("B")),
            final_event(400, "把这个放到那个右边", mentions.clone()),
            plan_event(500, 1, "A", "B", Side::Right),
            final_event(600, "把这个放到那个右边", mentions.clone()),
            plan_event(700, 1, "A", "B", Side::Right),
            confirm_event(800, 1),
        ]);
        assert_eq!(
            duplicate_then_new_plan.commits,
            vec![plan(1, "A", "B", Side::Right)]
        );
        assert_eq!(duplicate_then_new_plan.outcome, OUTCOME_COMMITTED);

        let changed_final = replay(&[
            point_event(100, Some("A")),
            point_event(300, Some("B")),
            final_event(400, "把这个放到那个右边", mentions.clone()),
            plan_event(500, 1, "A", "B", Side::Right),
            final_event(600, "把这个放到那个下面", mentions.clone()),
            confirm_event(700, 1),
        ]);
        assert!(changed_final.commits.is_empty());
        assert_eq!(changed_final.outcome, OUTCOME_PREVIEW);

        let pre_final_plan_then_fresh_plan = replay(&[
            point_event(100, Some("A")),
            point_event(300, Some("B")),
            plan_event(350, 1, "A", "B", Side::Right),
            final_event(400, "把这个放到那个右边", mentions),
            confirm_event(500, 1),
            plan_event(600, 1, "A", "B", Side::Below),
            confirm_event(700, 1),
        ]);
        assert_eq!(
            pre_final_plan_then_fresh_plan.commits,
            vec![plan(1, "A", "B", Side::Below)]
        );
        assert_eq!(pre_final_plan_then_fresh_plan.outcome, OUTCOME_COMMITTED);
    }
}
