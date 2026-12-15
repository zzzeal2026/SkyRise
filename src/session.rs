//! One monotonic sequence per page. Never hold a session mutex during inference.
use crate::{
    engine::{self, Event, Mention, Plan},
    planner::{self, Backend},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

#[derive(Clone, Deserialize, Debug)]
pub struct Hit {
    pub t: u64,
    pub target: Option<String>,
}
#[derive(Deserialize, Debug)]
pub struct Input {
    pub client: String,
    pub seq: u64,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub anchor: String,
    #[serde(default)]
    pub hits: Vec<Hit>,
    #[serde(default)]
    pub mentions: Vec<Mention>,
    #[serde(default)]
    pub elapsed: u64,
    #[serde(default)]
    pub backend: Option<Backend>,
    #[serde(default)]
    pub ticket: String,
    #[serde(default)]
    pub version: u64,
}

pub type Reply = Result<Value, String>;
pub type Flag = Arc<AtomicBool>;
struct Pending {
    ticket: String,
    version: u64,
    events: Vec<Event>,
    plan: Plan,
}
struct Round {
    seq: u64,
    stamp: Instant,
    cancel: Flag,
    pending: Option<Pending>,
    voice: Option<(Instant, Value)>,
}
impl Drop for Round {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release)
    }
}
#[derive(Default)]
pub struct Sessions(Mutex<HashMap<String, Round>>);
fn stale() -> String {
    "这条指令已失效，请重新预览。".into()
}
fn random_ticket() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "无法生成操作编号。")?;
    let n = u128::from_le_bytes(bytes);
    Ok(format!("{n:032x}"))
}
impl Sessions {
    pub fn begin(&self, i: &Input) -> Result<Flag, String> {
        if !(8..=64).contains(&i.client.len())
            || !i
                .client
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || i.seq == 0
        {
            return Err(stale());
        }
        let mut map = self.0.lock().map_err(|_| stale())?;
        map.retain(|_, v| v.stamp.elapsed().as_secs() < 1800);
        if map.get(&i.client).is_some_and(|s| s.seq >= i.seq)
            || (!map.contains_key(&i.client) && map.len() >= 64)
        {
            return Err(stale());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        map.insert(
            i.client.clone(),
            Round {
                seq: i.seq,
                stamp: Instant::now(),
                cancel: cancel.clone(),
                pending: None,
                voice: None,
            },
        );
        Ok(cancel)
    }
    fn current(&self, i: &Input, f: impl FnOnce(&mut Round) -> Reply) -> Reply {
        let mut map = self.0.lock().map_err(|_| stale())?;
        let r = map
            .get_mut(&i.client)
            .filter(|r| {
                r.seq == i.seq
                    && r.stamp.elapsed().as_secs() < 600
                    && !r.cancel.load(Ordering::Acquire)
            })
            .ok_or_else(stale)?;
        f(r)
    }
    /// Short, local admission check only. Child I/O runs outside the session mutex.
    pub fn check_current(&self, i: &Input) -> Result<(), String> {
        self.current(i, |_| Ok(Value::Null)).map(|_| ())
    }

    /// A stop may race ahead of /watch/start. Reserve that sequence even if no
    /// observation has started yet; delayed HTTP requests must never reopen it.
    pub fn stop_watch(&self, i: &Input) -> Result<(), String> {
        let _ = self.begin(i);
        let mut map = self.0.lock().map_err(|_| stale())?;
        let r = map
            .get_mut(&i.client)
            .filter(|r| r.seq == i.seq)
            .ok_or_else(stale)?;
        r.cancel.store(true, Ordering::Release);
        r.pending = None;
        Ok(())
    }

    pub fn voice_set(&self, i: &Input, value: Value) -> Reply {
        self.current(i, |r| {
            let start = r
                .voice
                .as_ref()
                .map(|(instant, _)| *instant)
                .unwrap_or_else(Instant::now);
            r.voice = Some((start, value));
            Ok(json!({}))
        })
    }
    pub fn voice_get(&self, i: &Input) -> Reply {
        self.current(i, |r| {
            Ok(match &r.voice {
                Some((start, v)) => json!({"event":v,"elapsed":start.elapsed().as_millis() as u64}),
                None => json!({"event":{"type":"starting"}}),
            })
        })
    }
    pub fn plan(&self, i: &Input) -> Reply {
        let flag = self.begin(i)?;
        let start = Instant::now();
        let (source, anchor, mut events) = bindings(i)?;
        let backend = i.backend.unwrap_or(Backend::Local);
        let (side, reused) =
            planner::decide_for(&i.client, backend, &i.text, &source, &anchor, &flag)?;
        let plan = Plan {
            rev: 1,
            source: source.clone(),
            anchor: anchor.clone(),
            side,
        };
        events.push(Event::Plan {
            t: i.elapsed + 1,
            rev: 1,
            source,
            anchor,
            side,
        });
        if engine::replay(&events).outcome != "preview" {
            return Err("未能可靠绑定指向，请重新指选。".into());
        }
        let ticket = random_ticket()?;
        self.current(i, |r| {
            let result = json!({
                "plan": &plan, "ticket": &ticket, "backend": backend, "reused": reused,
                "ms":start.elapsed().as_millis() as u64
            });
            r.stamp = Instant::now(); // The confirmation window starts when the preview is issued.
            r.pending = Some(Pending {
                ticket,
                version: i.version,
                events,
                plan,
            });
            Ok(result)
        })
    }
    pub fn confirm(&self, i: &Input) -> Reply {
        self.current(i, |r| {
            let mut p = r.pending.take().ok_or_else(stale)?;
            if p.version != i.version || p.ticket != i.ticket || r.stamp.elapsed().as_secs() >= 120
            {
                return Err(stale());
            }
            p.events.push(Event::Confirm {
                t: u64::MAX,
                rev: p.plan.rev,
            });
            let mut report = engine::replay(&p.events);
            if report.commits.len() != 1 || report.commits[0] != p.plan {
                return Err(stale());
            }
            Ok(json!({"commit":report.commits.pop()}))
        })
    }
}

fn bindings(i: &Input) -> Result<(String, String, Vec<Event>), String> {
    let missing = || "无法确定你指的两个节点，请在说“这个”和“那个”时分别指向它们。".to_owned();
    if i.hits.len() > 512
        || i.elapsed > 60_000
        || i.mentions.len() > 2
        || i.hits.iter().any(|p| {
            p.t > i.elapsed
                || p.target
                    .as_deref()
                    .is_some_and(|s| !matches!(s, "A" | "B" | "C"))
        })
    {
        return Err(missing());
    }
    let pts: Vec<_> = i.hits.iter().map(|h| (h.t, h.target.clone())).collect();
    let (source, anchor) = match i.mentions.as_slice() {
        [] if pts.is_empty() => (i.source.clone(), i.anchor.clone()),
        [a, b]
            if a.end <= b.start && b.end <= i.elapsed && a.word == "这个" && b.word == "那个" =>
        {
            (
                engine::bind(&pts, a).ok_or_else(missing)?,
                engine::bind(&pts, b).ok_or_else(missing)?,
            )
        }
        _ => return Err(missing()),
    };
    let mut events: Vec<_> = pts
        .into_iter()
        .map(|(t, target)| Event::Point { t, target })
        .collect();
    events.push(Event::Final {
        t: i.elapsed,
        text: i.text.clone(),
        mentions: i.mentions.clone(),
    });
    Ok((source, anchor, events))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(seq: u64) -> Input {
        serde_json::from_value(json!({"client":"test-session","seq":seq,"text":"把这个放到那个右边","source":"A","anchor":"B","version":3})).unwrap()
    }
    #[test]
    fn early_stop_fences_late_starts_and_stale_stops_cannot_cancel_new_work() {
        let s = Sessions::default();
        let first = sample(5);
        s.stop_watch(&first).unwrap();
        assert!(s.begin(&first).is_err());
        let second = sample(6);
        let flag = s.begin(&second).unwrap();
        assert!(s.stop_watch(&first).is_err());
        assert!(!flag.load(Ordering::Acquire));
        s.stop_watch(&second).unwrap();
        assert!(flag.load(Ordering::Acquire));
        assert!(s.check_current(&second).is_err());
    }
    #[test]
    fn local_replacement_invalidates_old_ticket_even_if_side_matches() {
        let s = Sessions::default();
        let mut a = sample(1);
        let mut b = sample(2);
        a.ticket = s.plan(&a).unwrap()["ticket"].as_str().unwrap().into();
        let r = s.plan(&b).unwrap();
        assert_eq!(r["reused"], false);
        assert!(s.confirm(&a).is_err());
        b.ticket = r["ticket"].as_str().unwrap().into();
        assert!(s.confirm(&b).is_ok());
    }
    #[test]
    fn confirmation_is_one_shot() {
        let s = Sessions::default();
        let mut i = sample(1);
        let p = s.plan(&i).unwrap();
        i.ticket = p["ticket"].as_str().unwrap().into();
        assert_eq!(s.confirm(&i).unwrap()["commit"], p["plan"]);
        assert!(s.confirm(&i).is_err());
    }
    #[test]
    fn replaced_round_cancels_pending_and_late_requests() {
        let s = Sessions::default();
        let i = sample(3);
        let flag = s.begin(&i).unwrap();
        s.begin(&sample(4)).unwrap();
        assert!(flag.load(Ordering::Acquire));
        assert!(s.plan(&i).is_err());
        assert!(s.voice_set(&i, json!({})).is_err())
    }
    #[test]
    fn version_and_ticket_bound() {
        let s = Sessions::default();
        for n in 1..=2 {
            let mut i = sample(n);
            let p = s.plan(&i).unwrap();
            if n == 1 {
                i.ticket = p["ticket"].as_str().unwrap().into();
                i.version += 1
            }
            assert!(s.confirm(&i).is_err());
        }
    }
    #[test]
    fn late_transcript_ignores_current_selection() {
        let mut i = sample(3);
        i.source = "C".into();
        i.hits = serde_json::from_value(
            json!([{"t":0,"target":"A"},{"t":200,"target":"B"},{"t":520,"target":"C"}]),
        )
        .unwrap();
        i.mentions = serde_json::from_value(
            json!([{"word":"这个","start":20,"end":180},{"word":"那个","start":220,"end":490}]),
        )
        .unwrap();
        i.elapsed = 800;
        let p = Sessions::default().plan(&i).unwrap();
        assert_eq!(p["plan"]["source"], "A");
        assert_eq!(p["plan"]["anchor"], "B");
        i.mentions[0].end = 380;
        assert!(Sessions::default().plan(&i).is_err());
    }
}
