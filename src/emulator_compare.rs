//! Cross-emulator comparison over normalized Trace Event v1 lanes.
//!
//! Extends `trace_diff` (sanitized first-difference) with field-level
//! divergence *candidates*: which fields first differ (event kind,
//! address, `registers.<k>`, `details.<k>`), after removing events the
//! caller declares nondeterministic or ignorable. No emulator-specific
//! output format enters this module: adapters (Opera, 5DO, ...) emit
//! Trace Event v1 via `trace_ingest`, this code compares lanes.
//!
//! Honest limits: the first divergence is a candidate for the first
//! causal split, not proof of root cause; screenshot equality is not
//! used here and is never treated as full compatibility evidence.
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComparePolicy {
    pub ignore_nondeterministic: bool,
    pub ignored_kinds: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareVerdict {
    /// Compared >0 events, no filtering applied, no divergence.
    Identical,
    /// Compared >0 events, no divergence, but policy filtering was applied.
    IdenticalUnderPolicy,
    Diverged,
    /// Zero compared events, everything filtered, or a required lane
    /// missing on one side. Never a success.
    InsufficientEvidence,
}

impl CompareVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            CompareVerdict::Identical => "IDENTICAL",
            CompareVerdict::IdenticalUnderPolicy => "IDENTICAL_UNDER_POLICY",
            CompareVerdict::Diverged => "DIVERGED",
            CompareVerdict::InsufficientEvidence => "INSUFFICIENT_EVIDENCE",
        }
    }
    pub fn is_success(&self) -> bool {
        matches!(
            self,
            CompareVerdict::Identical | CompareVerdict::IdenticalUnderPolicy
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstDivergence {
    /// Index into the sorted union of lane keys (stream_id, cpu);
    /// same convention as
    /// `trace_diff`); raw run/stream/cpu ids are not echoed.
    pub lane_index: usize,
    /// Index within the filtered lane sequence.
    pub event_index: usize,
    pub differing_fields: Vec<String>,
    pub expected_kind: Option<String>,
    pub actual_kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmulatorCompareReport {
    pub verdict: CompareVerdict,
    pub first: Option<FirstDivergence>,
    pub compared_events: usize,
    pub skipped_nondeterministic: usize,
    pub skipped_ignored: usize,
    pub lanes_compared: usize,
}

impl EmulatorCompareReport {
    pub fn identical(&self) -> bool {
        self.verdict == CompareVerdict::Identical
    }
    pub fn is_success(&self) -> bool {
        self.verdict.is_success()
    }
    pub fn to_json(&self) -> Value {
        json!({
            "schema": "biosdevkit-emulator-compare-v1",
            "identical": self.identical(),
            "verdict": self.verdict.as_str(),
            "success": self.is_success(),
            "compared_events": self.compared_events,
            "skipped_nondeterministic": self.skipped_nondeterministic,
            "skipped_ignored": self.skipped_ignored,
            "lanes_compared": self.lanes_compared,
            "first_divergence": self.first.as_ref().map(|d| json!({
                "lane_index": d.lane_index,
                "event_index": d.event_index,
                "differing_fields": d.differing_fields,
                "expected_kind": d.expected_kind,
                "actual_kind": d.actual_kind,
            })),
        })
    }
}

type LaneKey = (String, String);

fn public_kind(v: &Value) -> Option<String> {
    match v.get("event").and_then(|x| x.as_str()) {
        Some(k @ ("bios_call" | "bios_return" | "interrupt" | "memory_write" | "device_event")) => {
            Some(k.to_string())
        }
        _ => None,
    }
}

fn is_nondeterministic(v: &Value) -> bool {
    v.get("details")
        .and_then(|d| d.get("nondeterministic"))
        .and_then(|x| x.as_bool())
        .unwrap_or(false)
}

/// Public-report key policy (R3-03): a charset check alone cannot
/// stop identifier-shaped keys (game/title/file slugs are
/// alphanumeric+`-_`). Only allowlisted standard field names are
/// echoed; everything else becomes `<redacted>`.
fn safe_register_key(k: &str) -> String {
    const NAMED: &[&str] = &["sp", "lr", "pc", "fp", "ip", "cpsr", "spsr", "sr"];
    let digits = |s: &str, pred: &dyn Fn(char) -> bool| !s.is_empty() && s.chars().all(pred);
    let ok = NAMED.contains(&k)
        || k.len() == 1 && k.chars().all(|c| c.is_ascii_lowercase())
        || k.strip_prefix('r')
            .is_some_and(|d| digits(d, &|c: char| c.is_ascii_digit()) && d.len() <= 2)
        || k.strip_prefix('d')
            .is_some_and(|d| digits(d, &|c: char| ('0'..='7').contains(&c)) && d.len() == 1)
        || k.strip_prefix('a')
            .is_some_and(|d| digits(d, &|c: char| ('0'..='7').contains(&c)) && d.len() == 1);
    if ok {
        k.to_string()
    } else {
        "<redacted>".to_string()
    }
}

fn safe_detail_key(k: &str) -> String {
    // Only the module-standard nondeterminism marker is echoed;
    // adapter-defined detail keys are never trusted into reports.
    if k == "nondeterministic" {
        k.to_string()
    } else {
        "<redacted>".to_string()
    }
}

fn differing_fields(a: &Value, b: &Value, include_nondet_marker: bool) -> Vec<String> {
    let mut out = Vec::new();
    if a.get("event") != b.get("event") {
        out.push("event".to_string());
    }
    if a.get("address") != b.get("address") {
        out.push("address".to_string());
    }
    let regs = |v: &Value, key: &str| -> BTreeSet<String> {
        v.get(key)
            .and_then(|x| x.as_object())
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default()
    };
    let (ra, rb) = (regs(a, "registers"), regs(b, "registers"));
    let mut reg_keys: BTreeSet<String> = ra.union(&rb).cloned().collect();
    reg_keys.retain(|k| a["registers"].get(k) != b["registers"].get(k));
    let reg_fields: BTreeSet<String> = reg_keys
        .iter()
        .map(|k| format!("registers.{}", safe_register_key(k)))
        .collect();
    out.extend(reg_fields);
    let (da, db) = (regs(a, "details"), regs(b, "details"));
    let mut det_keys: BTreeSet<String> = da.union(&db).cloned().collect();
    det_keys.retain(|k| {
        let (x, y) = (a["details"].get(k), b["details"].get(k));
        // the nondeterminism marker is policy metadata only when the
        // policy ignores nondeterministic events (R1-09)
        (include_nondet_marker || k != "nondeterministic") && x != y
    });
    let det_fields: BTreeSet<String> = det_keys
        .iter()
        .take(8)
        .map(|k| format!("details.{}", safe_detail_key(k)))
        .collect();
    out.extend(det_fields);
    out
}

fn filtered(
    events: &[Value],
    policy: &ComparePolicy,
    skipped_nondet: &mut usize,
    skipped_ignored: &mut usize,
) -> Vec<Value> {
    let ignored: BTreeSet<&str> = policy.ignored_kinds.iter().map(|s| s.as_str()).collect();
    let mut out = Vec::new();
    for v in events {
        let kind = v.get("event").and_then(|x| x.as_str()).unwrap_or("");
        if policy.ignore_nondeterministic && is_nondeterministic(v) {
            *skipped_nondet += 1;
            continue;
        }
        if ignored.contains(kind) {
            *skipped_ignored += 1;
            continue;
        }
        out.push(v.clone());
    }
    out
}

pub fn compare(
    expected: &str,
    actual: &str,
    policy: &ComparePolicy,
) -> Result<EmulatorCompareReport, String> {
    crate::traces::validate_jsonl(expected)
        .map_err(|_| "invalid expected trace input".to_string())?;
    crate::traces::validate_jsonl(actual).map_err(|_| "invalid actual trace input".to_string())?;
    let build = |input: &str| -> Result<BTreeMap<LaneKey, Vec<Value>>, String> {
        let mut runs_per_lane: BTreeMap<LaneKey, BTreeSet<String>> = BTreeMap::new();
        let mut m: BTreeMap<LaneKey, Vec<Value>> = BTreeMap::new();
        for line in input.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let v: Value = serde_json::from_str(line).expect("validated above");
            // Pairing rule (R1-06): lanes are (stream_id, cpu).
            // run_id differs naturally between emulator captures and is
            // not part of the lane key; adapters that capture multiple
            // runs must give them distinct stream_ids.
            let key = (
                v["stream_id"].as_str().unwrap_or("").to_string(),
                v["cpu"].as_str().unwrap_or("").to_string(),
            );
            runs_per_lane
                .entry(key.clone())
                .or_default()
                .insert(v["run_id"].as_str().unwrap_or("").to_string());
            m.entry(key).or_default().push(v);
        }
        // CR-BDK-02: one lane must come from exactly one execution.
        // Mixed runs in a lane are rejected, ids never echoed.
        if runs_per_lane.values().any(|runs| runs.len() > 1) {
            return Err("mixed run ids within a lane: explicit single-run capture required".into());
        }
        Ok(m)
    };
    let left = build(expected)?;
    let right = build(actual)?;
    let mut lane_keys: Vec<LaneKey> = left.keys().chain(right.keys()).cloned().collect();
    lane_keys.sort();
    lane_keys.dedup();
    // R5-03: check lane presence before policy filtering. A lane
    // present on only one side whose events would all be filtered away
    // must not be hidden by the policy (the verdict contract says a
    // one-sided lane is INSUFFICIENT_EVIDENCE, never success). Record
    // the condition and still compare shared lanes so a concrete
    // divergence on a shared lane is never masked. No lane identifier
    // is echoed.
    let mut one_sided_lane = false;
    // R6-01: a shared-lane length mismatch is insufficient evidence,
    // but it must not hide a concrete field/event divergence on a
    // later shared lane. Record the first mismatch and keep scanning.
    let mut length_mismatch: Option<FirstDivergence> = None;
    let mut report = EmulatorCompareReport {
        verdict: CompareVerdict::InsufficientEvidence,
        first: None,
        compared_events: 0,
        skipped_nondeterministic: 0,
        skipped_ignored: 0,
        lanes_compared: 0,
    };
    for (lane_index, key) in lane_keys.iter().enumerate() {
        if !left.contains_key(key) || !right.contains_key(key) {
            one_sided_lane = true;
            continue;
        }
        report.lanes_compared += 1;
        let (le, re) = (left.get(key).unwrap(), right.get(key).unwrap());
        let lf = filtered(
            le,
            policy,
            &mut report.skipped_nondeterministic,
            &mut report.skipped_ignored,
        );
        let rf = filtered(
            re,
            policy,
            &mut report.skipped_nondeterministic,
            &mut report.skipped_ignored,
        );
        let n = lf.len().min(rf.len());
        for i in 0..n {
            report.compared_events += 1;
            let fields = differing_fields(&lf[i], &rf[i], !policy.ignore_nondeterministic);
            if !fields.is_empty() {
                report.first = Some(FirstDivergence {
                    lane_index,
                    event_index: i,
                    differing_fields: fields,
                    expected_kind: public_kind(&lf[i]),
                    actual_kind: public_kind(&rf[i]),
                });
                report.verdict = CompareVerdict::Diverged;
                return Ok(report);
            }
        }
        if lf.len() != rf.len() && length_mismatch.is_none() {
            let (ek, ak) = if lf.len() > rf.len() {
                (public_kind(&lf[n]), None)
            } else {
                (None, public_kind(&rf[n]))
            };
            length_mismatch = Some(FirstDivergence {
                lane_index,
                event_index: n,
                differing_fields: vec!["<missing>".to_string()],
                expected_kind: ek,
                actual_kind: ak,
            });
        }
    }
    report.verdict = if report.compared_events == 0 || one_sided_lane || length_mismatch.is_some() {
        if let Some(m) = length_mismatch {
            report.first = Some(m);
        }
        CompareVerdict::InsufficientEvidence
    } else if report.skipped_nondeterministic > 0 || report.skipped_ignored > 0 {
        CompareVerdict::IdenticalUnderPolicy
    } else {
        CompareVerdict::Identical
    };
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(seq: u64, kind: &str, extra: &str) -> String {
        format!(
            "{{\"schema_version\":1,\"sequence\":{seq},\"run_id\":\"r1\",\"stream_id\":\"s\",\"cpu\":\"arm60\",\"event\":\"{kind}\",\"registers\":{{}}{extra}}}"
        )
    }
    fn join(v: &[String]) -> String {
        v.join("\n")
    }

    #[test]
    fn identical_traces_have_no_divergence() {
        let t = join(&[
            ev(1, "bios_call", ",\"address\":\"0x1000\""),
            ev(2, "memory_write", ",\"address\":\"0x2000\""),
        ]);
        let r = compare(&t, &t, &ComparePolicy::default()).unwrap();
        assert!(r.identical());
        assert_eq!(r.compared_events, 2);
    }

    #[test]
    fn register_difference_is_named() {
        let a = join(&[ev(
            1,
            "bios_call",
            ",\"registers\":{\"r0\":\"1\",\"r1\":\"5\"}",
        )]);
        let b = join(&[ev(
            1,
            "bios_call",
            ",\"registers\":{\"r0\":\"1\",\"r1\":\"6\"}",
        )]);
        let r = compare(&a, &b, &ComparePolicy::default()).unwrap();
        let d = r.first.expect("divergence");
        assert_eq!(d.differing_fields, vec!["registers.r1".to_string()]);
        assert_eq!(d.event_index, 0);
    }

    #[test]
    fn nondeterministic_events_are_separated_by_policy() {
        let a = join(&[
            ev(
                1,
                "device_event",
                ",\"details\":{\"nondeterministic\":true,\"v\":1}",
            ),
            ev(2, "bios_call", ""),
        ]);
        let b = join(&[
            ev(
                1,
                "device_event",
                ",\"details\":{\"nondeterministic\":true,\"v\":2}",
            ),
            ev(2, "bios_call", ""),
        ]);
        // CR-BDK-01: the *default* policy must not let input-side flags
        // filter evidence; only an explicit trusted opt-in may.
        let r = compare(&a, &b, &ComparePolicy::default()).unwrap();
        assert_eq!(r.verdict, CompareVerdict::Diverged);
        let trusting = ComparePolicy {
            ignore_nondeterministic: true,
            ignored_kinds: vec![],
        };
        let r = compare(&a, &b, &trusting).unwrap();
        assert_eq!(r.verdict, CompareVerdict::IdenticalUnderPolicy);
        assert!(r.is_success());
        assert_eq!(r.skipped_nondeterministic, 2);
        let strict = ComparePolicy {
            ignore_nondeterministic: false,
            ignored_kinds: vec![],
        };
        let r = compare(&a, &b, &strict).unwrap();
        assert!(r.first.is_some());
    }

    #[test]
    fn missing_tail_and_ignored_kind() {
        let a = join(&[ev(1, "bios_call", ""), ev(2, "interrupt", "")]);
        let b = join(&[ev(1, "bios_call", "")]);
        let policy = ComparePolicy {
            ignore_nondeterministic: true,
            ignored_kinds: vec!["interrupt".into()],
        };
        let r = compare(&a, &b, &policy).unwrap();
        assert_eq!(r.verdict, CompareVerdict::IdenticalUnderPolicy);
        assert_eq!(r.skipped_ignored, 1);
        let r = compare(&a, &b, &ComparePolicy::default()).unwrap();
        assert_eq!(r.verdict, CompareVerdict::InsufficientEvidence);
        let d = r.first.as_ref().unwrap();
        assert_eq!(d.differing_fields, vec!["<missing>".to_string()]);
        assert_eq!(d.expected_kind.as_deref(), Some("interrupt"));
        assert_eq!(d.actual_kind, None);
    }

    #[test]
    fn untrusted_register_keys_are_redacted() {
        // RE-04/R1-10: private-looking keys must not leak into reports.
        let a = join(&[ev(
            1,
            "bios_call",
            ",\"registers\":{\"/private/game.cue\":\"1\"}",
        )]);
        let b = join(&[ev(
            1,
            "bios_call",
            ",\"registers\":{\"/private/game.cue\":\"2\"}",
        )]);
        let r = compare(&a, &b, &ComparePolicy::default()).unwrap();
        let json = serde_json::to_string(&r.to_json()).unwrap();
        let d = r.first.as_ref().unwrap();
        assert_eq!(d.differing_fields, vec!["registers.<redacted>".to_string()]);
        assert!(!json.contains("/private"));
    }

    #[test]
    fn identifier_shaped_keys_are_redacted() {
        // R3-03: alphanumeric+dash slugs pass a charset check but must
        // still never reach a public report.
        let a = join(&[ev(
            1,
            "bios_call",
            ",\"registers\":{\"zelda-save-slot-1\":\"1\"},\"details\":{\"secretgame_title\":\"x\"}",
        )]);
        let b = join(&[ev(
            1,
            "bios_call",
            ",\"registers\":{\"zelda-save-slot-1\":\"2\"},\"details\":{\"secretgame_title\":\"y\"}",
        )]);
        let r = compare(&a, &b, &ComparePolicy::default()).unwrap();
        let json = serde_json::to_string(&r.to_json()).unwrap();
        assert!(!json.contains("zelda"), "{json}");
        assert!(!json.contains("secretgame"), "{json}");
        let d = r.first.unwrap();
        assert!(
            d.differing_fields
                .contains(&"registers.<redacted>".to_string()),
            "{:?}",
            d.differing_fields
        );
        assert!(
            d.differing_fields
                .contains(&"details.<redacted>".to_string()),
            "{:?}",
            d.differing_fields
        );
    }

    #[test]
    fn differing_run_ids_still_pair_by_stream_and_cpu() {
        // R1-06: cross-emulator captures carry different run_ids.
        let a = join(&[ev(1, "bios_call", ",\"address\":\"0x10\"")]);
        let b = a.replace("\"r1\"", "\"other-emu-run\"");
        let r = compare(&a, &b, &ComparePolicy::default()).unwrap();
        assert!(r.identical(), "{r:?}");
        assert_eq!(r.compared_events, 1);
    }

    #[test]
    fn address_difference_named_and_invalid_rejected() {
        let a = join(&[ev(1, "memory_write", ",\"address\":\"0x10\"")]);
        let b = join(&[ev(1, "memory_write", ",\"address\":\"0x20\"")]);
        let r = compare(&a, &b, &ComparePolicy::default()).unwrap();
        assert_eq!(
            r.first.unwrap().differing_fields,
            vec!["address".to_string()]
        );
        assert!(compare("junk", &b, &ComparePolicy::default()).is_err());
    }

    #[test]
    fn lanes_compared_counts_only_processed_lanes() {
        // Two lanes; divergence in the first (sorted stream "a")
        // stops the scan, so only that lane counts as processed (R2-05).
        let a1 = ev(1, "bios_call", ",\"address\":\"0x10\"");
        let a2 = String::from("{\"schema_version\":1,\"sequence\":1,\"run_id\":\"r1\",\"stream_id\":\"a\",\"cpu\":\"arm60\",\"event\":\"bios_call\",\"registers\":{},\"address\":\"0x20\"}");
        let a = join(&[a1, a2]);
        let b = a.replace("0x20", "0x99");
        let r = compare(&a, &b, &ComparePolicy::default()).unwrap();
        assert_eq!(r.verdict, CompareVerdict::Diverged);
        assert_eq!(r.lanes_compared, 1);
    }

    #[test]
    fn all_events_filtered_is_insufficient_not_identical() {
        let a = join(&[ev(
            1,
            "device_event",
            ",\"details\":{\"nondeterministic\":true}",
        )]);
        let trusting = ComparePolicy {
            ignore_nondeterministic: true,
            ignored_kinds: vec![],
        };
        let r = compare(&a, &a, &trusting).unwrap();
        assert_eq!(r.verdict, CompareVerdict::InsufficientEvidence);
        assert!(!r.is_success());
        assert_eq!(r.compared_events, 0);
    }

    #[test]
    fn mixed_runs_in_one_lane_rejected() {
        let a = join(&[ev(1, "bios_call", ""), ev2(2, "bios_call", "", "run2")]);
        let r = compare(&a, &a, &ComparePolicy::default());
        assert!(r.unwrap_err().contains("mixed run ids"));
    }

    fn ev2(seq: u64, kind: &str, extra: &str, run: &str) -> String {
        format!("{{\"schema_version\":1,\"sequence\":{seq},\"run_id\":\"{run}\",\"stream_id\":\"s\",\"cpu\":\"arm60\",\"event\":\"{kind}\",\"registers\":{{}}{extra}}}")
    }

    fn ev_lane(seq: u64, stream: &str, kind: &str, extra: &str) -> String {
        format!("{{\"schema_version\":1,\"sequence\":{seq},\"run_id\":\"r1\",\"stream_id\":\"{stream}\",\"cpu\":\"arm60\",\"event\":\"{kind}\",\"registers\":{{}}{extra}}}")
    }

    #[test]
    fn filtered_away_expected_only_lane_is_insufficient() {
        // R5-03: a lane present only on the expected side must not be
        // hidden when policy filters away all of its events.
        let policy = ComparePolicy {
            ignore_nondeterministic: false,
            ignored_kinds: vec!["interrupt".into()],
        };
        let shared = ev_lane(1, "s", "bios_call", "");
        let expected = join(&[
            shared.clone(),
            ev_lane(2, "private-expected-lane", "interrupt", ""),
        ]);
        let r = compare(&expected, &shared, &policy).unwrap();
        assert_eq!(r.verdict, CompareVerdict::InsufficientEvidence, "{r:?}");
        assert!(!r.is_success());
        assert!(!serde_json::to_string(&r.to_json())
            .unwrap()
            .contains("private-expected-lane"));
    }

    #[test]
    fn filtered_away_actual_only_lane_is_insufficient() {
        // R5-03: same rule on the actual-only side, via the
        // nondeterministic filter.
        let policy = ComparePolicy {
            ignore_nondeterministic: true,
            ignored_kinds: vec![],
        };
        let shared = ev_lane(1, "s", "bios_call", "");
        let actual = join(&[
            shared.clone(),
            ev_lane(
                2,
                "private-actual-lane",
                "device_event",
                ",\"details\":{\"nondeterministic\":true}",
            ),
        ]);
        let r = compare(&shared, &actual, &policy).unwrap();
        assert_eq!(r.verdict, CompareVerdict::InsufficientEvidence, "{r:?}");
        assert!(!r.is_success());
        assert!(!serde_json::to_string(&r.to_json())
            .unwrap()
            .contains("private-actual-lane"));
    }

    #[test]
    fn both_sides_filtered_lane_stays_identical_under_policy() {
        // R5-03 preservation: both sides carry the same lane and all
        // of its events are filtered by policy -> still a success.
        let policy = ComparePolicy {
            ignore_nondeterministic: true,
            ignored_kinds: vec!["interrupt".into()],
        };
        let t = join(&[
            ev_lane(1, "s", "bios_call", ""),
            ev_lane(
                2,
                "filtered-both",
                "device_event",
                ",\"details\":{\"nondeterministic\":true}",
            ),
            ev_lane(3, "filtered-both", "interrupt", ""),
        ]);
        let r = compare(&t, &t, &policy).unwrap();
        assert_eq!(r.verdict, CompareVerdict::IdenticalUnderPolicy);
        assert!(r.is_success());
        assert_eq!(r.compared_events, 1);
        assert_eq!(r.skipped_nondeterministic, 2);
        assert_eq!(r.skipped_ignored, 2);
    }

    #[test]
    fn shared_divergence_survives_missing_filtered_lane() {
        // R5-03: a one-sided lane (even if policy would filter all of
        // its events away) forces INSUFFICIENT_EVIDENCE only when no
        // shared lane diverges. Check both sorted orderings and both
        // sides for the one-sided lane; no lane identifier is echoed.
        let policy = ComparePolicy {
            ignore_nondeterministic: false,
            ignored_kinds: vec!["interrupt".into()],
        };
        for (side_lane, lane_index, on_expected) in [
            ("a-private", 1, true),
            ("z-private", 0, true),
            ("a-private", 1, false),
            ("z-private", 0, false),
        ] {
            let shared_e = ev_lane(1, "s", "bios_call", ",\"address\":\"0x10\"");
            let shared_a = ev_lane(1, "s", "bios_call", ",\"address\":\"0x20\"");
            let one_sided = ev_lane(2, side_lane, "interrupt", "");
            let (expected, actual) = if on_expected {
                (join(&[shared_e, one_sided]), shared_a)
            } else {
                (shared_e, join(&[shared_a, one_sided]))
            };
            let r = compare(&expected, &actual, &policy).unwrap();
            assert_eq!(r.verdict, CompareVerdict::Diverged, "{r:?}");
            let d = r.first.as_ref().expect("divergence");
            assert_eq!(d.lane_index, lane_index);
            assert_eq!(d.differing_fields, vec!["address".to_string()]);
            let json = serde_json::to_string(&r.to_json()).unwrap();
            assert!(!json.contains(side_lane), "{json}");
        }
    }

    #[test]
    fn length_mismatch_earlier_lane_does_not_hide_later_divergence() {
        // R6-01: an earlier sorted shared lane with a length mismatch
        // must not mask a concrete field/event divergence on a later
        // shared lane. The concrete divergence wins as DIVERGED.
        let a1 = ev_lane(1, "a-private", "bios_call", "");
        let a2 = ev_lane(2, "a-private", "interrupt", "");
        let b_e = ev_lane(1, "b-private", "bios_call", ",\"address\":\"0x10\"");
        let b_a = ev_lane(1, "b-private", "bios_call", ",\"address\":\"0x20\"");
        // lane a: expected longer (length mismatch), lane b: field divergence
        let expected = join(&[a1.clone(), a2, b_e.clone()]);
        let actual = join(&[a1, b_a]);
        let r = compare(&expected, &actual, &ComparePolicy::default()).unwrap();
        assert_eq!(r.verdict, CompareVerdict::Diverged, "{r:?}");
        let d = r.first.as_ref().expect("divergence");
        assert_eq!(d.lane_index, 1);
        assert_eq!(d.event_index, 0);
        assert_eq!(d.differing_fields, vec!["address".to_string()]);
        let json = serde_json::to_string(&r.to_json()).unwrap();
        assert!(!json.contains("a-private"), "{json}");
        assert!(!json.contains("b-private"), "{json}");
    }
}
