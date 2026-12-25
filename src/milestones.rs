//! Boot milestone contracts over an observed event sequence.
//!
//! A milestone is `Reached` only from execution evidence (observed
//! events), never from a log line asserting success. Precedence:
//! forbidden-event violation > ordering violation > not reached.
//! Platform adapters own concrete milestone ids (e.g. a 3DO adapter
//! supplies `reset_entry -> dram_init -> os_handoff`); this module is
//! the platform-neutral evaluator.
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneDef {
    pub id: String,
    /// Event kinds that must all hold on the single witness event
    /// for the milestone to be reached (CR2-MILE-03).
    pub requires: Vec<String>,
    /// None may be observed.
    pub forbids: Vec<String>,
    /// Milestone ids that must be Reached first.
    pub after: Vec<String>,
    /// Typed predicates (in addition to `requires` event kinds).
    pub predicates: Vec<Predicate>,
    /// Explicitly allow sharing a witness event with other milestones.
    /// Default false: one event witnesses at most one milestone.
    pub allow_event_reuse: bool,
}

impl MilestoneDef {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            requires: Vec::new(),
            forbids: Vec::new(),
            after: Vec::new(),
            predicates: Vec::new(),
            allow_event_reuse: false,
        }
    }
    pub fn requires(mut self, events: &[&str]) -> Self {
        self.requires = events.iter().map(|s| s.to_string()).collect();
        self
    }
    pub fn forbids(mut self, events: &[&str]) -> Self {
        self.forbids = events.iter().map(|s| s.to_string()).collect();
        self
    }
    pub fn after(mut self, preds: &[&str]) -> Self {
        self.after = preds.iter().map(|s| s.to_string()).collect();
        self
    }
    pub fn predicates(mut self, preds: Vec<Predicate>) -> Self {
        self.predicates = preds;
        self
    }
    pub fn allow_event_reuse(mut self, allow: bool) -> Self {
        self.allow_event_reuse = allow;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MilestoneStatus {
    Reached,
    NotReached,
    Violated,
}

impl MilestoneStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            MilestoneStatus::Reached => "REACHED",
            MilestoneStatus::NotReached => "NOT_REACHED",
            MilestoneStatus::Violated => "VIOLATED",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneResult {
    pub witness: Option<usize>,
    pub id: String,
    pub status: MilestoneStatus,
    pub observed: Vec<String>,
    pub missing: Vec<String>,
    pub violated_by: Vec<String>,
    pub order_violations: Vec<String>,
    /// Single effective session `run_id` propagated through this
    /// milestone's `after` chain (None when all involved IDs are empty).
    pub session_run_id: Option<String>,
}

fn topo_order(defs: &[MilestoneDef]) -> Result<Vec<usize>, String> {
    let index: BTreeMap<&str, usize> = defs
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.as_str(), i))
        .collect();
    let mut state = vec![0u8; defs.len()]; // 0 unvisited 1 visiting 2 done
    let mut order = Vec::new();
    fn visit(
        i: usize,
        defs: &[MilestoneDef],
        index: &BTreeMap<&str, usize>,
        state: &mut [u8],
        order: &mut Vec<usize>,
    ) -> Result<(), String> {
        if state[i] == 2 {
            return Ok(());
        }
        if state[i] == 1 {
            return Err(format!("milestone cycle involving {}", defs[i].id));
        }
        state[i] = 1;
        for p in &defs[i].after {
            visit(index[p.as_str()], defs, index, state, order)?;
        }
        state[i] = 2;
        order.push(i);
        Ok(())
    }
    for i in 0..defs.len() {
        visit(i, defs, &index, &mut state, &mut order)?;
    }
    Ok(order)
}

/// Typed evidence event (CR-BDK-10). Carries session provenance:
/// run/stream/cpu/sequence plus address, registers and details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedEvent {
    pub kind: String,
    pub address: Option<String>,
    pub registers: BTreeMap<String, String>,
    pub details: serde_json::Map<String, Value>,
    pub run_id: String,
    pub stream_id: String,
    pub cpu: String,
    pub sequence: u64,
}

impl TypedEvent {
    pub fn kind_only(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            address: None,
            registers: BTreeMap::new(),
            details: serde_json::Map::new(),
            run_id: String::new(),
            stream_id: String::new(),
            cpu: String::new(),
            sequence: 0,
        }
    }
}

/// Typed predicate over a single evidence event. All predicates of a
/// milestone must hold on its witness event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Predicate {
    EventKind(String),
    Address(String),
    RegisterEquals { key: String, value: String },
    RegisterPresent(String),
    DetailPresent(String),
    DetailEqualsJson { key: String, json: String },
    RunId(String),
    StreamId(String),
    Cpu(String),
    SequenceAtLeast(u64),
    SequenceEquals(u64),
}

impl Predicate {
    pub fn matches(&self, ev: &TypedEvent) -> bool {
        match self {
            Predicate::EventKind(k) => &ev.kind == k,
            Predicate::Address(a) => ev.address.as_deref() == Some(a.as_str()),
            Predicate::RegisterEquals { key, value } => ev.registers.get(key) == Some(value),
            Predicate::RegisterPresent(k) => ev.registers.contains_key(k),
            Predicate::DetailPresent(k) => ev.details.contains_key(k),
            Predicate::DetailEqualsJson { key, json } => {
                let Some(actual) = ev.details.get(key) else {
                    return false;
                };
                match serde_json::from_str::<Value>(json) {
                    Ok(expected) => actual == &expected,
                    Err(_) => false,
                }
            }
            Predicate::RunId(r) => &ev.run_id == r,
            Predicate::StreamId(s) => &ev.stream_id == s,
            Predicate::Cpu(c) => &ev.cpu == c,
            Predicate::SequenceAtLeast(n) => ev.sequence >= *n,
            Predicate::SequenceEquals(n) => ev.sequence == *n,
        }
    }
    pub fn describe(&self) -> String {
        match self {
            Predicate::EventKind(k) => format!("kind={k}"),
            Predicate::Address(a) => format!("address={a}"),
            Predicate::RegisterEquals { key, .. } => format!("register {key}"),
            Predicate::RegisterPresent(k) => format!("register present {k}"),
            Predicate::DetailPresent(k) => format!("detail present {k}"),
            Predicate::DetailEqualsJson { key, .. } => format!("detail {key}"),
            Predicate::RunId(_) => "run_id".into(),
            Predicate::StreamId(_) => "stream_id".into(),
            Predicate::Cpu(_) => "cpu".into(),
            Predicate::SequenceAtLeast(_) => "sequence>=".into(),
            Predicate::SequenceEquals(_) => "sequence=".into(),
        }
    }
}

/// Legacy kind-only evaluation. Wraps each name in a `TypedEvent` with
/// an empty `run_id`, so session provenance is lost: evidence from
/// different runs can satisfy independent milestones here. Compatibility
/// API only; strict completion uses `evaluate_typed` together with
/// `MilestoneReport::overall_complete`.
pub fn evaluate(
    defs: &[MilestoneDef],
    observed_events: &[String],
) -> Result<Vec<MilestoneResult>, String> {
    let typed: Vec<TypedEvent> = observed_events
        .iter()
        .map(|k| TypedEvent::kind_only(k.clone()))
        .collect();
    Ok(evaluate_typed(defs, &typed)?.results)
}

/// Full evaluation report with separated completion notions (CR-BDK-12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MilestoneReport {
    pub results: Vec<MilestoneResult>,
}

impl MilestoneReport {
    pub fn terminal_reached(&self, terminal_id: &str) -> bool {
        self.results
            .iter()
            .any(|r| r.id == terminal_id && r.status == MilestoneStatus::Reached)
    }
    pub fn required_all_reached(&self) -> bool {
        !self.results.is_empty()
            && self
                .results
                .iter()
                .all(|r| r.status == MilestoneStatus::Reached)
    }
    pub fn contract_compliant(&self) -> bool {
        self.results
            .iter()
            .all(|r| r.status != MilestoneStatus::Violated)
    }
    pub fn evidence_sufficient(&self) -> bool {
        self.required_all_reached() && self.results.iter().all(|r| r.witness.is_some())
    }
    pub fn overall_complete(&self, terminal_id: &str) -> bool {
        self.terminal_reached(terminal_id)
            && self.required_all_reached()
            && self.contract_compliant()
            && self.evidence_sufficient()
            && self.single_session()
    }
    /// Strict completion requires typed session provenance on **every**
    /// required milestone: each must resolve to a non-empty effective
    /// `session_run_id`, and all must be identical. Empty legacy IDs are
    /// compatible with witness assignment, and an `after` successor may
    /// inherit a predecessor's non-empty run, but an unresolved empty
    /// provenance cannot satisfy the strict session gate on its own.
    fn single_session(&self) -> bool {
        let mut run: Option<&str> = None;
        for r in &self.results {
            let Some(id) = r.session_run_id.as_deref().filter(|s| !s.is_empty()) else {
                return false;
            };
            if run.is_some_and(|cur| cur != id) {
                return false;
            }
            run = Some(id);
        }
        run.is_some()
    }
    pub fn to_json(&self, terminal_id: &str) -> Value {
        json!({
            "schema": "biosdevkit-milestones-v2",
            "terminal_reached": self.terminal_reached(terminal_id),
            "required_all_reached": self.required_all_reached(),
            "contract_compliant": self.contract_compliant(),
            "evidence_sufficient": self.evidence_sufficient(),
            "single_session": self.single_session(),
            "overall_complete": self.overall_complete(terminal_id),
            "results": self.results.iter().map(|r| json!({
                "id": r.id, "status": r.status.as_str(), "witness": r.witness,
                "observed": r.observed, "missing": r.missing,
                "violated_by": r.violated_by, "order_violations": r.order_violations,
            })).collect::<Vec<_>>(),
        })
    }
}

pub fn evaluate_typed(
    defs: &[MilestoneDef],
    events: &[TypedEvent],
) -> Result<MilestoneReport, String> {
    if defs.is_empty() {
        return Err("empty milestone contract".into());
    }
    let mut seen_ids = BTreeSet::new();
    for d in defs {
        if d.id.trim().is_empty() {
            return Err("empty milestone id".into());
        }
        if !seen_ids.insert(d.id.clone()) {
            return Err(format!("duplicate milestone id {}", d.id));
        }
        if d.requires.is_empty() && d.predicates.is_empty() {
            return Err(format!(
                "milestone {} has empty requires; a milestone needs execution evidence",
                d.id
            ));
        }
        for p in &d.after {
            if !seen_ids.contains(p) && !defs.iter().any(|x| &x.id == p) {
                return Err(format!("milestone {} has unknown predecessor {p}", d.id));
            }
            if p == &d.id {
                return Err(format!("milestone {} depends on itself", d.id));
            }
        }
    }
    let by_id: BTreeMap<&str, &MilestoneDef> = defs.iter().map(|d| (d.id.as_str(), d)).collect();
    let _ = by_id;
    let order = topo_order(defs)?;
    let mut used: BTreeSet<usize> = BTreeSet::new();
    let mut results_map: BTreeMap<String, MilestoneResult> = BTreeMap::new();
    let mut sessions: BTreeMap<String, Option<String>> = BTreeMap::new();
    for &i in &order {
        let d = &defs[i];
        let mut preds: Vec<Predicate> = d
            .requires
            .iter()
            .map(|r| Predicate::EventKind(r.clone()))
            .collect();
        preds.extend(d.predicates.iter().cloned());
        let matches_anywhere = events.iter().any(|ev| preds.iter().all(|p| p.matches(ev)));
        let violated_by: Vec<String> = d
            .forbids
            .iter()
            .filter(|f| events.iter().any(|ev| ev.kind == **f))
            .cloned()
            .collect();
        let pred_not_reached: Vec<String> = d
            .after
            .iter()
            .filter(|p| {
                results_map
                    .get(p.as_str())
                    .map(|r| r.status != MilestoneStatus::Reached)
                    .unwrap_or(true)
            })
            .cloned()
            .collect();
        // Witness search: earliest event satisfying all predicates,
        // strictly after every predecessor witness, and unused unless
        // reuse was explicitly allowed (CR-BDK-11). Later occurrences
        // are considered, so repeated events are not falsely rejected.
        let min_idx: Option<usize> = if d.after.is_empty() {
            None
        } else {
            let mut m: Option<usize> = None;
            let mut ok = true;
            for p in &d.after {
                match results_map.get(p.as_str()).and_then(|r| r.witness) {
                    Some(w) => m = Some(m.map_or(w, |cur| cur.max(w))),
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                m
            } else {
                None
            }
        };
        // R3-10 / R4: one effective session constraint is propagated
        // along the after-chain. All predecessors must agree on at most
        // one non-empty run_id; an empty legacy witness run_id is
        // compatible but does not reset the inherited constraint, so a
        // later run cannot attach to the chain. Sequence values are
        // never compared across lanes.
        let pred_runs: BTreeSet<String> = d
            .after
            .iter()
            .filter_map(|p| sessions.get(p.as_str()).and_then(|s| s.clone()))
            .filter(|r| !r.is_empty())
            .collect();
        let session_conflict = pred_runs.len() > 1;
        let effective_run = if session_conflict {
            None
        } else {
            pred_runs.iter().next().cloned()
        };
        let witness = if session_conflict {
            None
        } else {
            events
                .iter()
                .enumerate()
                .find(|(idx, ev)| {
                    (min_idx.is_none_or(|m| {
                        if d.allow_event_reuse {
                            *idx >= m
                        } else {
                            *idx > m
                        }
                    })) && (d.allow_event_reuse || !used.contains(idx))
                        && effective_run
                            .as_ref()
                            .is_none_or(|r| ev.run_id.is_empty() || &ev.run_id == r)
                        && preds.iter().all(|p| p.matches(ev))
                })
                .map(|(idx, _)| idx)
        };
        let session_run_id = if session_conflict {
            None
        } else if effective_run.is_some() {
            effective_run.clone()
        } else {
            witness.and_then(|w| {
                let r = &events[w].run_id;
                if r.is_empty() {
                    None
                } else {
                    Some(r.clone())
                }
            })
        };
        sessions.insert(d.id.clone(), session_run_id.clone());
        let (status, order_violations) = if !violated_by.is_empty() {
            (MilestoneStatus::Violated, pred_not_reached.clone())
        } else if witness.is_some() && pred_not_reached.is_empty() {
            (MilestoneStatus::Reached, Vec::new())
        } else if matches_anywhere {
            // Evidence exists but cannot be lawfully assigned
            // (predecessor missing / out of order / already used /
            // conflicting sessions).
            let mut ov = pred_not_reached.clone();
            if ov.is_empty() {
                if session_conflict {
                    ov.push("<session-conflict>".to_string());
                } else if !d.requires.is_empty() && !d.allow_event_reuse {
                    ov.push("<evidence-reuse-or-order>".to_string());
                }
            }
            (MilestoneStatus::Violated, ov)
        } else {
            (MilestoneStatus::NotReached, pred_not_reached.clone())
        };
        if let Some(w) = witness {
            // Always record consumption; allow_event_reuse only
            // relaxes the *search* for this milestone (R2-02).
            used.insert(w);
        }
        let observed: Vec<String> = preds
            .iter()
            .filter(|p| events.iter().any(|ev| p.matches(ev)))
            .map(|p| p.describe())
            .collect();
        let missing: Vec<String> = preds
            .iter()
            .filter(|p| !events.iter().any(|ev| p.matches(ev)))
            .map(|p| p.describe())
            .collect();
        results_map.insert(
            d.id.clone(),
            MilestoneResult {
                id: d.id.clone(),
                status,
                observed,
                missing,
                violated_by,
                order_violations,
                witness,
                session_run_id,
            },
        );
    }
    Ok(MilestoneReport {
        results: defs
            .iter()
            .map(|d| results_map[d.id.as_str()].clone())
            .collect(),
    })
}

/// Parse Trace Event v1 JSONL into typed events with provenance.
pub fn parse_typed_events(jsonl: &str) -> Result<Vec<TypedEvent>, String> {
    crate::traces::validate_jsonl(jsonl).map_err(|_| "invalid trace evidence".to_string())?;
    let mut out = Vec::new();
    for line in jsonl.lines() {
        let v: Value =
            serde_json::from_str(line).map_err(|_| "invalid trace evidence".to_string())?;
        let registers: BTreeMap<String, String> = v
            .get("registers")
            .and_then(|r| r.as_object())
            .map(|o| {
                o.iter()
                    .filter_map(|(k, val)| val.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        out.push(TypedEvent {
            kind: v["event"].as_str().unwrap_or("").to_string(),
            address: v
                .get("address")
                .and_then(|a| a.as_str())
                .map(|s| s.to_string()),
            registers,
            details: v
                .get("details")
                .and_then(|d| d.as_object())
                .cloned()
                .unwrap_or_default(),
            run_id: v["run_id"].as_str().unwrap_or("").to_string(),
            stream_id: v["stream_id"].as_str().unwrap_or("").to_string(),
            cpu: v["cpu"].as_str().unwrap_or("").to_string(),
            sequence: v["sequence"].as_u64().unwrap_or(0),
        });
    }
    Ok(out)
}

/// Parse Trace Event v1 JSONL into event kind names only; `run_id` and
/// all other provenance are discarded. Compatibility API only: use
/// `parse_typed_events` when session integrity is required.
pub fn parse_trace_events(jsonl: &str) -> Result<Vec<String>, String> {
    crate::traces::validate_jsonl(jsonl).map_err(|_| "invalid trace evidence".to_string())?;
    let mut out = Vec::new();
    for line in jsonl.lines() {
        let v: Value =
            serde_json::from_str(line).map_err(|_| "invalid trace evidence".to_string())?;
        out.push(
            v["event"]
                .as_str()
                .ok_or_else(|| "trace event missing event field".to_string())?
                .to_string(),
        );
    }
    Ok(out)
}

/// Legacy compatibility check: true when the terminal milestone is
/// Reached from evidence. Log text alone can never make this true.
/// It does not enforce session integrity (legacy `evaluate` strips
/// provenance) and is not the strict completion gate; use
/// `evaluate_typed` + `MilestoneReport::overall_complete` instead.
pub fn is_complete(results: &[MilestoneResult], terminal_id: &str) -> bool {
    results
        .iter()
        .any(|r| r.id == terminal_id && r.status == MilestoneStatus::Reached)
}

pub fn summary_json(results: &[MilestoneResult]) -> Value {
    let count = |s: MilestoneStatus| results.iter().filter(|r| r.status == s).count();
    json!({
        "schema": "biosdevkit-milestones-v1",
        "reached": count(MilestoneStatus::Reached),
        "not_reached": count(MilestoneStatus::NotReached),
        "violated": count(MilestoneStatus::Violated),
        "results": results.iter().map(|r| json!({
            "id": r.id, "status": r.status.as_str(),
            "observed": r.observed, "missing": r.missing,
            "violated_by": r.violated_by, "order_violations": r.order_violations,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evts(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    fn typed(kind: &str, run_id: &str) -> TypedEvent {
        let mut e = TypedEvent::kind_only(kind);
        e.run_id = run_id.into();
        e
    }
    fn chain() -> Vec<MilestoneDef> {
        vec![
            MilestoneDef::new("reset").requires(&["reset_entry"]),
            MilestoneDef::new("dram")
                .requires(&["dram_init_done"])
                .after(&["reset"]),
            MilestoneDef::new("os")
                .requires(&["os_handoff"])
                .forbids(&["panic"])
                .after(&["dram"]),
        ]
    }

    #[test]
    fn all_reached_in_order() {
        let r = evaluate(
            &chain(),
            &evts(&["reset_entry", "dram_init_done", "os_handoff"]),
        )
        .unwrap();
        assert!(r.iter().all(|x| x.status == MilestoneStatus::Reached));
        assert!(is_complete(&r, "os"));
    }

    #[test]
    fn missing_evidence_is_not_reached_not_success() {
        let r = evaluate(&chain(), &evts(&["reset_entry", "dram_init_done"])).unwrap();
        assert_eq!(r[2].status, MilestoneStatus::NotReached);
        assert_eq!(r[2].missing, vec!["kind=os_handoff".to_string()]);
        assert!(!is_complete(&r, "os"));
    }

    #[test]
    fn forbidden_event_violates_even_with_evidence() {
        let r = evaluate(
            &chain(),
            &evts(&["reset_entry", "dram_init_done", "os_handoff", "panic"]),
        )
        .unwrap();
        assert_eq!(r[2].status, MilestoneStatus::Violated);
        assert_eq!(r[2].violated_by, vec!["panic".to_string()]);
    }

    #[test]
    fn order_violation_when_evidence_present_but_predecessor_missing() {
        let r = evaluate(&chain(), &evts(&["dram_init_done"])).unwrap();
        // dram evidence present, reset not reached: ordering violated
        assert_eq!(r[1].status, MilestoneStatus::Violated);
        assert_eq!(r[1].order_violations, vec!["reset".to_string()]);
        assert_eq!(r[0].status, MilestoneStatus::NotReached);
    }

    #[test]
    fn empty_requires_is_rejected_never_reached() {
        // R1-03: a vacuous milestone must not manufacture boot success.
        let defs = vec![MilestoneDef::new("boot")];
        assert!(evaluate(&defs, &evts(&[]))
            .unwrap_err()
            .contains("evidence"));
        let defs = vec![
            MilestoneDef::new("a").requires(&["ea"]),
            MilestoneDef::new("b").after(&["a"]),
        ];
        assert!(evaluate(&defs, &evts(&["ea"])).is_err());
    }

    #[test]
    fn reversed_event_order_is_order_violation() {
        // R1-05: temporal order is enforced, not just set membership.
        let r = evaluate(
            &chain(),
            &evts(&["os_handoff", "dram_init_done", "reset_entry"]),
        )
        .unwrap();
        assert!(!is_complete(&r, "os"));
        assert!(r.iter().any(|x| x.status == MilestoneStatus::Violated));
    }

    #[test]
    fn rejects_duplicate_unknown_and_cycle() {
        let dup = vec![
            MilestoneDef::new("x").requires(&["e"]),
            MilestoneDef::new("x").requires(&["e"]),
        ];
        assert!(evaluate(&dup, &[]).unwrap_err().contains("duplicate"));
        let unknown = vec![MilestoneDef::new("x").requires(&["e"]).after(&["nope"])];
        assert!(evaluate(&unknown, &[]).unwrap_err().contains("unknown"));
        let cyc = vec![
            MilestoneDef::new("a").requires(&["e"]).after(&["b"]),
            MilestoneDef::new("b").requires(&["e"]).after(&["a"]),
        ];
        assert!(evaluate(&cyc, &[]).unwrap_err().contains("cycle"));
    }

    #[test]
    fn parse_trace_events_uses_trace_evidence() {
        let jsonl = "{\"schema_version\":1,\"sequence\":1,\"cpu\":\"arm60\",\"event\":\"bios_call\",\"registers\":{},\"run_id\":\"r\",\"stream_id\":\"s\"}\n\
{\"schema_version\":1,\"sequence\":2,\"cpu\":\"arm60\",\"event\":\"bios_return\",\"registers\":{},\"run_id\":\"r\",\"stream_id\":\"s\"}";
        let events = parse_trace_events(jsonl).unwrap();
        assert_eq!(
            events,
            vec!["bios_call".to_string(), "bios_return".to_string()]
        );
        assert!(parse_trace_events("not json").is_err());
    }

    #[test]
    fn typed_predicates_bind_session_and_values() {
        let defs = vec![MilestoneDef::new("call").predicates(vec![
            Predicate::EventKind("bios_call".into()),
            Predicate::Cpu("arm60".into()),
            Predicate::RunId("run-1".into()),
            Predicate::RegisterEquals {
                key: "r0".into(),
                value: "0x1".into(),
            },
            Predicate::SequenceAtLeast(5),
        ])];
        let jsonl = "{\"schema_version\":1,\"sequence\":7,\"run_id\":\"run-1\",\"stream_id\":\"s\",\"cpu\":\"arm60\",\"event\":\"bios_call\",\"registers\":{\"r0\":\"0x1\"}}";
        let events = parse_typed_events(jsonl).unwrap();
        let report = evaluate_typed(&defs, &events).unwrap();
        assert!(report.overall_complete("call"));
        // wrong cpu fails
        let mut bad = events.clone();
        bad[0].cpu = "sh2".into();
        let report = evaluate_typed(&defs, &bad).unwrap();
        assert!(!report.overall_complete("call"));
        assert_eq!(report.results[0].status, MilestoneStatus::NotReached);
    }

    #[test]
    fn witness_not_reused_unless_explicitly_allowed() {
        // One event cannot witness two milestones by default (CR-BDK-11).
        let defs = vec![
            MilestoneDef::new("a").requires(&["e"]),
            MilestoneDef::new("b").requires(&["e"]).after(&["a"]),
        ];
        let r = evaluate_typed(&defs, &[TypedEvent::kind_only("e")]).unwrap();
        assert_eq!(r.results[0].status, MilestoneStatus::Reached);
        assert_eq!(r.results[1].status, MilestoneStatus::Violated);
        // With a second occurrence the chain completes (typed provenance).
        let ev = vec![typed("e", "run-1"), typed("e", "run-1")];
        let r = evaluate_typed(&defs, &ev).unwrap();
        assert!(r.overall_complete("b"));
        // Explicit reuse allows sharing the single event.
        let defs2 = vec![
            MilestoneDef::new("a").requires(&["e"]),
            MilestoneDef::new("b")
                .requires(&["e"])
                .after(&["a"])
                .allow_event_reuse(true),
        ];
        // Explicit reuse allows sharing the predecessor's witness event.
        let r = evaluate_typed(&defs2, &[TypedEvent::kind_only("e")]).unwrap();
        assert_eq!(r.results[1].status, MilestoneStatus::Reached);
    }

    #[test]
    fn repeated_event_later_occurrence_not_falsely_rejected() {
        // Predecessor evidence occurs, then own event occurs twice;
        // the later lawful witness must be usable.
        let defs = vec![
            MilestoneDef::new("a").requires(&["x"]),
            MilestoneDef::new("b").requires(&["y"]).after(&["a"]),
        ];
        let ev = evts(&["y", "x", "y"]);
        let report = evaluate(&defs, &ev).unwrap();
        assert!(report.iter().all(|r| r.status == MilestoneStatus::Reached));
    }

    #[test]
    fn witness_consumed_even_when_milestone_violated() {
        // CR2-MILE-01: a violated milestone still consumes its witness.
        let defs = vec![
            MilestoneDef::new("a").requires(&["e"]).forbids(&["f"]),
            MilestoneDef::new("t").requires(&["e"]),
        ];
        let ev = vec![TypedEvent::kind_only("e"), TypedEvent::kind_only("f")];
        let r = evaluate_typed(&defs, &ev).unwrap();
        assert_eq!(r.results[0].status, MilestoneStatus::Violated);
        assert_eq!(r.results[0].witness, Some(0));
        assert_ne!(r.results[1].witness, Some(0));
        // evidence exists but is already consumed: not lawfully assignable
        assert_eq!(r.results[1].status, MilestoneStatus::Violated);
    }

    #[test]
    fn requires_must_hold_on_single_witness_event() {
        // CR2-MILE-03 pinned semantics: distinct events do not combine.
        let defs = vec![MilestoneDef::new("m").requires(&["a", "b"])];
        let r = evaluate(&defs, &evts(&["a", "b"])).unwrap();
        assert_eq!(r[0].status, MilestoneStatus::NotReached);
    }

    #[test]
    fn cross_run_evidence_is_not_combined() {
        // R3-10: predecessor in run-1, successor only in run-2 must
        // not combine into a boot completion.
        let defs = vec![
            MilestoneDef::new("a").requires(&["e1"]),
            MilestoneDef::new("t").requires(&["e2"]).after(&["a"]),
        ];
        let mut e1 = TypedEvent::kind_only("e1");
        e1.run_id = "run-1".into();
        let mut e2 = TypedEvent::kind_only("e2");
        e2.run_id = "run-2".into();
        let r = evaluate_typed(&defs, &[e1.clone(), e2]).unwrap();
        assert!(!r.overall_complete("t"), "{r:?}");
        assert_eq!(r.results[1].status, MilestoneStatus::Violated);
        // Same run on both sides completes lawfully.
        let mut e2 = TypedEvent::kind_only("e2");
        e2.run_id = "run-1".into();
        let r = evaluate_typed(&defs, &[e1, e2]).unwrap();
        assert!(r.overall_complete("t"), "{r:?}");
    }

    #[test]
    fn definitions_may_be_listed_out_of_order() {
        // R3-11: topological order, not declaration order, governs.
        let defs = vec![
            MilestoneDef::new("t").requires(&["e2"]).after(&["a"]),
            MilestoneDef::new("a").requires(&["e1"]),
        ];
        let r = evaluate(&defs, &evts(&["e1", "e2"])).unwrap();
        assert!(r.iter().all(|x| x.status == MilestoneStatus::Reached));
    }

    #[test]
    fn empty_contract_rejected_and_terminal_alone_not_complete() {
        assert!(evaluate(&[], &[]).unwrap_err().contains("empty"));
        // terminal reached but a required milestone violated -> not overall
        let defs = vec![
            MilestoneDef::new("a").requires(&["ea"]).forbids(&["bad"]),
            MilestoneDef::new("t").requires(&["et"]).after(&["a"]),
        ];
        // a violated, t cannot be reached lawfully either
        let r = evaluate_typed(
            &defs,
            &[
                TypedEvent::kind_only("ea"),
                TypedEvent::kind_only("bad"),
                TypedEvent::kind_only("et"),
            ],
        )
        .unwrap();
        assert!(!r.overall_complete("t"));
        assert!(!r.contract_compliant());
    }

    #[test]
    fn r4_empty_legacy_run_id_propagates_session_constraint() {
        // CR-BDK-R4-01: A(run-1) -> B(empty legacy) -> C(run-2) must
        // not aggregate two sessions into one completion.
        let defs = vec![
            MilestoneDef::new("a").requires(&["ea"]),
            MilestoneDef::new("b").requires(&["eb"]).after(&["a"]),
            MilestoneDef::new("c").requires(&["ec"]).after(&["b"]),
        ];
        let r = evaluate_typed(
            &defs,
            &[typed("ea", "run-1"), typed("eb", ""), typed("ec", "run-2")],
        )
        .unwrap();
        assert!(!r.overall_complete("c"), "{r:?}");
        assert_ne!(r.results[2].status, MilestoneStatus::Reached);
        // Same effective session propagated through the empty legacy ID.
        let r = evaluate_typed(
            &defs,
            &[typed("ea", "run-1"), typed("eb", ""), typed("ec", "run-1")],
        )
        .unwrap();
        assert!(r.overall_complete("c"), "{r:?}");
        assert_eq!(r.to_json("c")["single_session"], true);
        // All-empty legacy events remain mutually compatible, but lack
        // the typed session provenance required by strict completion.
        let r =
            evaluate_typed(&defs, &[typed("ea", ""), typed("eb", ""), typed("ec", "")]).unwrap();
        assert!(r
            .results
            .iter()
            .all(|x| x.status == MilestoneStatus::Reached));
        assert!(!r.overall_complete("c"), "{r:?}");
    }

    #[test]
    fn r4_multiple_predecessors_must_agree_on_one_session() {
        // CR-BDK-R4-02: checking only the last predecessor's witness
        // lets mixed run_ids across multiple predecessors combine.
        let defs = vec![
            MilestoneDef::new("a").requires(&["ea"]),
            MilestoneDef::new("b").requires(&["eb"]),
            MilestoneDef::new("c").requires(&["ec"]).after(&["a", "b"]),
        ];
        let r = evaluate_typed(
            &defs,
            &[
                typed("ea", "run-1"),
                typed("eb", "run-2"),
                typed("ec", "run-2"),
            ],
        )
        .unwrap();
        assert!(!r.overall_complete("c"), "{r:?}");
        assert_ne!(r.results[2].status, MilestoneStatus::Reached);
        // Same run across all predecessors and successor is lawful.
        let r = evaluate_typed(
            &defs,
            &[
                typed("ea", "run-1"),
                typed("eb", "run-1"),
                typed("ec", "run-1"),
            ],
        )
        .unwrap();
        assert!(r.overall_complete("c"), "{r:?}");
    }

    #[test]
    fn r4_predecessor_reuse_does_not_bridge_distinct_runs() {
        let defs = vec![
            MilestoneDef::new("a").requires(&["ea"]),
            MilestoneDef::new("b")
                .requires(&["eb"])
                .after(&["a"])
                .allow_event_reuse(true),
        ];
        let r = evaluate_typed(&defs, &[typed("ea", "run-1"), typed("eb", "run-2")]).unwrap();
        assert!(!r.overall_complete("b"), "{r:?}");
        // Reuse still allows sharing the predecessor's witness in one run.
        let reuse = vec![
            MilestoneDef::new("a").requires(&["e"]),
            MilestoneDef::new("b")
                .requires(&["e"])
                .after(&["a"])
                .allow_event_reuse(true),
        ];
        let r = evaluate_typed(&reuse, &[typed("e", "run-1")]).unwrap();
        assert!(r.overall_complete("b"), "{r:?}");
        // Reuse plus an empty legacy witness must not lose the session
        // constraint for later milestones.
        let defs3 = [
            defs[0].clone(),
            defs[1].clone(),
            MilestoneDef::new("c").requires(&["ec"]).after(&["b"]),
        ];
        let r = evaluate_typed(
            &defs3,
            &[typed("ea", "run-1"), typed("eb", ""), typed("ec", "run-2")],
        )
        .unwrap();
        assert!(!r.overall_complete("c"), "{r:?}");
    }

    #[test]
    fn r4_overall_complete_cannot_aggregate_sessions_without_after() {
        // Independent required milestones still belong to one boot session.
        let defs = vec![
            MilestoneDef::new("a").requires(&["ea"]),
            MilestoneDef::new("t").requires(&["et"]),
        ];
        let r = evaluate_typed(&defs, &[typed("ea", "run-1"), typed("et", "run-2")]).unwrap();
        assert!(!r.overall_complete("t"), "{r:?}");
        let r = evaluate_typed(&defs, &[typed("ea", "run-1"), typed("et", "run-1")]).unwrap();
        assert!(r.overall_complete("t"), "{r:?}");
        let r = evaluate_typed(&defs, &[typed("ea", ""), typed("et", "")]).unwrap();
        assert!(r
            .results
            .iter()
            .all(|x| x.status == MilestoneStatus::Reached));
        assert!(!r.overall_complete("t"), "{r:?}");
    }

    #[test]
    fn r5_legacy_api_has_no_session_integrity_and_is_not_strict_gate() {
        // R5-01: parse_trace_events/evaluate/is_complete retain legacy
        // compatibility behavior (no session check), while the typed
        // pipeline rejects the same cross-run evidence.
        let defs = vec![
            MilestoneDef::new("a").requires(&["bios_call"]),
            MilestoneDef::new("t").requires(&["bios_return"]),
        ];
        let jsonl = "{\"schema_version\":1,\"sequence\":1,\"cpu\":\"arm60\",\"event\":\"bios_call\",\"registers\":{},\"run_id\":\"run-alpha\",\"stream_id\":\"s\"}\n\
{\"schema_version\":1,\"sequence\":2,\"cpu\":\"arm60\",\"event\":\"bios_return\",\"registers\":{},\"run_id\":\"run-beta\",\"stream_id\":\"s\"}";
        let legacy = evaluate(&defs, &parse_trace_events(jsonl).unwrap()).unwrap();
        assert!(is_complete(&legacy, "t"));
        let report = evaluate_typed(&defs, &parse_typed_events(jsonl).unwrap()).unwrap();
        assert!(!report.overall_complete("t"), "{report:?}");
        assert_eq!(report.to_json("t")["single_session"], false);
    }

    #[test]
    fn r5_strict_completion_requires_typed_provenance() {
        // R5-01: all-empty run_ids cannot satisfy the strict session gate
        // even when every milestone is Reached.
        let defs = vec![
            MilestoneDef::new("a").requires(&["ea"]),
            MilestoneDef::new("t").requires(&["et"]),
        ];
        let r = evaluate_typed(
            &defs,
            &[TypedEvent::kind_only("ea"), TypedEvent::kind_only("et")],
        )
        .unwrap();
        assert!(r.required_all_reached());
        assert!(r.terminal_reached("t"));
        assert!(!r.overall_complete("t"), "{r:?}");
        assert_eq!(r.to_json("t")["single_session"], false);
        // One consistent non-empty session satisfies the strict gate.
        let r = evaluate_typed(&defs, &[typed("ea", "s1"), typed("et", "s1")]).unwrap();
        assert!(r.overall_complete("t"), "{r:?}");
        assert_eq!(r.to_json("t")["single_session"], true);
    }

    #[test]
    fn r5_partial_provenance_fails_strict_completion() {
        // Independent milestones must all carry the same non-empty
        // effective run: a typed predecessor plus an empty legacy
        // terminal is partial provenance, not one session.
        let defs = vec![
            MilestoneDef::new("a").requires(&["ea"]),
            MilestoneDef::new("t").requires(&["et"]),
        ];
        let r = evaluate_typed(&defs, &[typed("ea", "run-1"), typed("et", "")]).unwrap();
        assert!(r.required_all_reached());
        assert!(r.terminal_reached("t"));
        assert!(r.contract_compliant());
        assert!(r.evidence_sufficient());
        assert!(!r.overall_complete("t"), "{r:?}");
        assert_eq!(r.to_json("t")["single_session"], false);
        // Same hole from the other direction.
        let r = evaluate_typed(&defs, &[typed("ea", ""), typed("et", "run-1")]).unwrap();
        assert!(r.required_all_reached());
        assert!(!r.overall_complete("t"), "{r:?}");
        assert_eq!(r.to_json("t")["single_session"], false);
        // All-empty and differing non-empty sessions also fail.
        let r = evaluate_typed(&defs, &[typed("ea", ""), typed("et", "")]).unwrap();
        assert!(!r.overall_complete("t"), "{r:?}");
        assert_eq!(r.to_json("t")["single_session"], false);
        let r = evaluate_typed(&defs, &[typed("ea", "run-1"), typed("et", "run-2")]).unwrap();
        assert!(!r.overall_complete("t"), "{r:?}");
        assert_eq!(r.to_json("t")["single_session"], false);
        // Matching non-empty sessions still pass.
        let r = evaluate_typed(&defs, &[typed("ea", "run-1"), typed("et", "run-1")]).unwrap();
        assert!(r.overall_complete("t"), "{r:?}");
        assert_eq!(r.to_json("t")["single_session"], true);
        // Legacy evaluate/is_complete behavior is unchanged.
        let legacy = evaluate(&defs, &["ea".into(), "et".into()]).unwrap();
        assert!(is_complete(&legacy, "t"));
    }

    #[test]
    fn r5_mixed_sessions_json_diagnostic_is_privacy_safe_and_additive() {
        // R5-04: independent milestones from mixed runs leave every
        // other JSON flag true; expose one boolean diagnostic without
        // leaking raw run IDs or identifiers.
        let defs = vec![
            MilestoneDef::new("a").requires(&["ea"]),
            MilestoneDef::new("t").requires(&["et"]),
        ];
        let r =
            evaluate_typed(&defs, &[typed("ea", "run-alpha"), typed("et", "run-beta")]).unwrap();
        let json = r.to_json("t");
        assert_eq!(json["terminal_reached"], true);
        assert_eq!(json["required_all_reached"], true);
        assert_eq!(json["contract_compliant"], true);
        assert_eq!(json["evidence_sufficient"], true);
        assert_eq!(json["single_session"], false);
        assert_eq!(json["overall_complete"], false);
        assert_eq!(json["results"].as_array().unwrap().len(), 2);
        assert!(json["results"][0].get("witness").is_some());
        assert!(json["results"][0].get("observed").is_some());
        assert!(json["results"][0].get("missing").is_some());
        assert!(json["results"][0].get("violated_by").is_some());
        assert!(json["results"][0].get("order_violations").is_some());
        let text = json.to_string();
        assert!(!text.contains("run-alpha") && !text.contains("run-beta"));
    }

    #[test]
    fn detail_equals_json_uses_structural_equality() {
        let mut ev = TypedEvent::kind_only("e");
        ev.details.insert("payload".into(), json!({"b": 1, "a": 2}));
        // whitespace-insensitive
        assert!(Predicate::DetailEqualsJson {
            key: "payload".into(),
            json: "{ \"a\" : 2 , \"b\" : 1 }".into(),
        }
        .matches(&ev));
        // object key order-insensitive
        assert!(Predicate::DetailEqualsJson {
            key: "payload".into(),
            json: "{\"a\":2,\"b\":1}".into(),
        }
        .matches(&ev));
        // invalid expected JSON never matches/panics
        assert!(!Predicate::DetailEqualsJson {
            key: "payload".into(),
            json: "{not json}".into(),
        }
        .matches(&ev));
        // wrong value still does not match
        assert!(!Predicate::DetailEqualsJson {
            key: "payload".into(),
            json: "{\"a\":2,\"b\":9}".into(),
        }
        .matches(&ev));
        // missing key does not match
        assert!(!Predicate::DetailEqualsJson {
            key: "missing".into(),
            json: "{\"a\":2}".into(),
        }
        .matches(&ev));
    }
}
