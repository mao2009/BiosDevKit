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
    /// All must be observed for the milestone to be reached.
    pub requires: Vec<String>,
    /// None may be observed.
    pub forbids: Vec<String>,
    /// Milestone ids that must be Reached first.
    pub after: Vec<String>,
}

impl MilestoneDef {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            requires: Vec::new(),
            forbids: Vec::new(),
            after: Vec::new(),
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
    pub id: String,
    pub status: MilestoneStatus,
    pub observed: Vec<String>,
    pub missing: Vec<String>,
    pub violated_by: Vec<String>,
    pub order_violations: Vec<String>,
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

pub fn evaluate(
    defs: &[MilestoneDef],
    observed_events: &[String],
) -> Result<Vec<MilestoneResult>, String> {
    let mut seen_ids = BTreeSet::new();
    for d in defs {
        if d.id.trim().is_empty() {
            return Err("empty milestone id".into());
        }
        if !seen_ids.insert(d.id.clone()) {
            return Err(format!("duplicate milestone id {}", d.id));
        }
        if d.requires.is_empty() {
            return Err(format!(
                "milestone {} has empty requires; a milestone needs execution evidence",
                d.id
            ));
        }
    }
    for d in defs {
        for p in &d.after {
            if !seen_ids.contains(p) {
                return Err(format!("milestone {} has unknown predecessor {p}", d.id));
            }
            if p == &d.id {
                return Err(format!("milestone {} depends on itself", d.id));
            }
        }
    }
    let observed_set: BTreeSet<&str> = observed_events.iter().map(|s| s.as_str()).collect();
    let mut first_pos: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, e) in observed_events.iter().enumerate() {
        first_pos.entry(e.as_str()).or_insert(i);
    }
    let by_id: BTreeMap<&str, &MilestoneDef> = defs.iter().map(|d| (d.id.as_str(), d)).collect();
    let _ = by_id;
    let mut results_map: BTreeMap<String, MilestoneResult> = BTreeMap::new();
    for &i in &topo_order(defs)? {
        let d = &defs[i];
        let observed: Vec<String> = d
            .requires
            .iter()
            .filter(|r| observed_set.contains(r.as_str()))
            .cloned()
            .collect();
        let missing: Vec<String> = d
            .requires
            .iter()
            .filter(|r| !observed_set.contains(r.as_str()))
            .cloned()
            .collect();
        let violated_by: Vec<String> = d
            .forbids
            .iter()
            .filter(|r| observed_set.contains(r.as_str()))
            .cloned()
            .collect();
        let order_violations: Vec<String> = d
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
        let mut order_violations = order_violations;
        if !d.requires.is_empty() && missing.is_empty() {
            let own_earliest = d
                .requires
                .iter()
                .filter_map(|r| first_pos.get(r.as_str()))
                .min()
                .copied();
            if let Some(own) = own_earliest {
                for pred_id in &d.after {
                    if let Some(pred) = by_id.get(pred_id.as_str()) {
                        let pred_latest = pred
                            .requires
                            .iter()
                            .filter_map(|r| first_pos.get(r.as_str()))
                            .max()
                            .copied();
                        if let Some(pl) = pred_latest {
                            if pl > own && !order_violations.contains(pred_id) {
                                order_violations.push(pred_id.clone());
                            }
                        }
                    }
                }
            }
        }
        let status = if !violated_by.is_empty()
            || (!d.requires.is_empty() && missing.is_empty() && !order_violations.is_empty())
        {
            MilestoneStatus::Violated
        } else if !missing.is_empty() || !order_violations.is_empty() {
            // predecessor not reached and own evidence missing: not reached
            // (ordering violation is only promoted when evidence present)
            MilestoneStatus::NotReached
        } else {
            MilestoneStatus::Reached
        };
        results_map.insert(
            d.id.clone(),
            MilestoneResult {
                id: d.id.clone(),
                status,
                observed,
                missing,
                violated_by,
                order_violations,
            },
        );
    }
    Ok(defs
        .iter()
        .map(|d| results_map[d.id.as_str()].clone())
        .collect())
}

/// Extract the ordered `event` names from Trace Event v1 JSONL evidence.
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

/// Boot is complete only when the terminal milestone is Reached from
/// evidence. Log text alone can never make this true.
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
        assert_eq!(r[2].missing, vec!["os_handoff".to_string()]);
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
}
