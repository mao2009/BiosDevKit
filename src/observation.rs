//! Minimal, generic sealed observation records.
//!
//! A record describes one measured callee invocation: adapter-declared state
//! keys, before/after state with an explicit `NOT_MEASURED` marker, an
//! echoed input check, a measurement point that bounds claimed coverage, an
//! optional caller-supplied pair policy, and an integrity digest.
//!
//! The digest is an integrity check only: it detects accidental corruption
//! or resealing omissions. It is NOT authentication, NOT attestation, and
//! NOT ABI verification. Anyone who edits a record can recompute the digest.
//! No CPU names, PCE/MCD/ARM specifics, ROM access, or signing are present
//! in this module.

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const NOT_MEASURED_MARKER: &str = "NOT_MEASURED";

/// Explicit measured-or-not state value. `NotMeasured` is never omitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateValue {
    Measured(serde_json::Value),
    NotMeasured,
}

impl StateValue {
    pub fn is_measured(&self) -> bool {
        matches!(self, Self::Measured(_))
    }
}

/// A measurement point declares which state fields it covers. A record may
/// only claim coverage of fields present here (kind↔field consistency).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasurementPoint {
    pub name: String,
    pub covers: BTreeSet<String>,
}

impl MeasurementPoint {
    pub fn covers_field(&self, field: &str) -> bool {
        self.covers.contains(field)
    }
}

/// Minimal generic sealed observation record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservationRecord {
    /// Adapter-declared state keys. Core never interprets them.
    pub state_keys: Vec<String>,
    /// Requested inputs.
    pub requested_inputs: BTreeMap<String, StateValue>,
    /// Returned/echoed inputs. Must match `requested_inputs`.
    pub echoed_inputs: BTreeMap<String, StateValue>,
    /// State before the call.
    pub before: BTreeMap<String, StateValue>,
    /// State after the call.
    pub after: BTreeMap<String, StateValue>,
    /// Measurement point bounding claimed coverage.
    pub measurement_point: MeasurementPoint,
    /// State fields this record claims to cover.
    pub covered_fields: BTreeSet<String>,
    /// Optional pair policy: caller-supplied key.
    pub pair_key: Option<String>,
    /// Optional pair policy: expected value.
    pub pair_expected: Option<StateValue>,
    /// Optional pair policy: observed value.
    pub pair_observed: Option<StateValue>,
    /// Integrity digest over the canonical serialization (all fields except this one).
    pub digest: String,
}

impl ObservationRecord {
    pub fn new(
        state_keys: Vec<String>,
        requested_inputs: BTreeMap<String, StateValue>,
        echoed_inputs: BTreeMap<String, StateValue>,
        before: BTreeMap<String, StateValue>,
        after: BTreeMap<String, StateValue>,
        measurement_point: MeasurementPoint,
        covered_fields: BTreeSet<String>,
    ) -> Self {
        let mut r = Self {
            state_keys,
            requested_inputs,
            echoed_inputs,
            before,
            after,
            measurement_point,
            covered_fields,
            pair_key: None,
            pair_expected: None,
            pair_observed: None,
            digest: String::new(),
        };
        r.digest = r.compute_digest();
        r
    }

    /// Optional pair policy setter (minimal, generic).
    pub fn with_pair(
        mut self,
        key: Option<String>,
        expected: Option<StateValue>,
        observed: Option<StateValue>,
    ) -> Self {
        self.pair_key = key;
        self.pair_expected = expected;
        self.pair_observed = observed;
        self.digest = self.compute_digest();
        self
    }

    /// Canonical serialization as a compact JSON string with sorted keys and
    /// explicit `NOT_MEASURED` marker.
    pub fn canonical_string(&self) -> String {
        let mut map = serde_json::Map::new();
        // state_keys
        map.insert("state_keys".into(), serde_json::json!(self.state_keys));
        // requested_inputs
        map.insert(
            "requested_inputs".into(),
            state_map_to_json(&self.requested_inputs),
        );
        map.insert(
            "echoed_inputs".into(),
            state_map_to_json(&self.echoed_inputs),
        );
        map.insert("before".into(), state_map_to_json(&self.before));
        map.insert("after".into(), state_map_to_json(&self.after));
        // measurement point
        let mut mp = serde_json::Map::new();
        mp.insert(
            "name".into(),
            serde_json::json!(self.measurement_point.name),
        );
        mp.insert(
            "covers".into(),
            serde_json::json!(self.measurement_point.covers.iter().collect::<Vec<_>>()),
        );
        map.insert("measurement_point".into(), serde_json::Value::Object(mp));
        map.insert(
            "covered_fields".into(),
            serde_json::json!(self.covered_fields.iter().collect::<Vec<_>>()),
        );
        if let Some(k) = &self.pair_key {
            map.insert("pair_key".into(), serde_json::json!(k));
        } else {
            map.insert("pair_key".into(), serde_json::Value::Null);
        }
        map.insert(
            "pair_expected".into(),
            state_value_to_json_opt(&self.pair_expected),
        );
        map.insert(
            "pair_observed".into(),
            state_value_to_json_opt(&self.pair_observed),
        );
        serde_json::to_string(&serde_json::Value::Object(map))
            .expect("serializing a JSON object cannot fail")
    }

    pub fn canonical_bytes(&self) -> Vec<u8> {
        self.canonical_string().into_bytes()
    }

    pub fn compute_digest(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.canonical_string().as_bytes());
        format!("{:x}", hasher.finalize())
    }

    /// Seal (recompute and store digest).
    pub fn seal(&mut self) {
        self.digest = self.compute_digest();
    }

    /// Verify integrity and all consistency rules. Returns Ok on success.
    pub fn verify(&self) -> Result<(), String> {
        // integrity digest
        if self.digest != self.compute_digest() {
            return Err("digest mismatch: record is tampered".into());
        }
        // echo check
        if self.requested_inputs != self.echoed_inputs {
            return Err("input echo mismatch: echoed inputs do not match requested inputs".into());
        }
        // state keys: before/after keys must always be adapter-declared subset
        for key in self.before.keys().chain(self.after.keys()) {
            if !self.state_keys.iter().any(|k| k == key) {
                return Err(format!("unknown state key: {key}"));
            }
        }
        // measure point coverage: every covered field must be adapter-declared
        for field in &self.measurement_point.covers {
            if !self.state_keys.iter().any(|k| k == field) {
                return Err(format!("undeclared measurement point field: {field}"));
            }
        }
        // coverage: claimed fields must be covered by measurement point
        for field in &self.covered_fields {
            if !self.measurement_point.covers_field(field) {
                return Err(format!(
                    "uncovered field: measurement point does not cover {field}"
                ));
            }
        }
        // pair policy
        if self.pair_key.is_none() && (self.pair_expected.is_some() || self.pair_observed.is_some())
        {
            return Err("pair policy requires pair_key".into());
        }
        if self.pair_key.is_some() {
            match (&self.pair_expected, &self.pair_observed) {
                (Some(e), Some(o)) => {
                    if e != o {
                        return Err("pair mismatch".into());
                    }
                }
                _ => {
                    return Err("pair policy requires both expected and observed".into());
                }
            }
        }
        Ok(())
    }
}

/// Standalone helpers.
pub fn seal_record(record: &mut ObservationRecord) {
    record.seal();
}

pub fn verify_record(record: &ObservationRecord) -> Result<(), String> {
    record.verify()
}

pub fn compute_digest(record: &ObservationRecord) -> String {
    record.compute_digest()
}

fn state_map_to_json(map: &BTreeMap<String, StateValue>) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    for (k, v) in map {
        obj.insert(k.clone(), state_value_to_json(v));
    }
    serde_json::Value::Object(obj)
}

fn state_value_to_json(v: &StateValue) -> serde_json::Value {
    match v {
        StateValue::Measured(x) => serde_json::json!({"measured": x}),
        StateValue::NotMeasured => serde_json::json!({"not_measured": true}),
    }
}

fn state_value_to_json_opt(v: &Option<StateValue>) -> serde_json::Value {
    match v {
        Some(StateValue::Measured(x)) => serde_json::json!({"measured": x}),
        Some(StateValue::NotMeasured) => serde_json::json!({"not_measured": true}),
        None => serde_json::Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(covers: &[&str]) -> MeasurementPoint {
        MeasurementPoint {
            name: "mp".into(),
            covers: covers.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn round_trip_not_measured() {
        let mut before = BTreeMap::new();
        before.insert("sp".into(), StateValue::NotMeasured);
        let after = before.clone();
        let rec = ObservationRecord::new(
            vec!["sp".into()],
            BTreeMap::new(),
            BTreeMap::new(),
            before.clone(),
            after.clone(),
            point(&["sp"]),
            BTreeSet::from(["sp".into()]),
        );
        assert_eq!(rec.before.get("sp"), Some(&StateValue::NotMeasured));
        assert!(rec.verify().is_ok());
        // Round-trip: decode the canonical text and compare canonical forms.
        let encoded = rec.canonical_string();
        let decoded = decode(&encoded);
        assert_eq!(decoded.canonical_string(), encoded);
        assert!(decoded.verify().is_ok());
        assert_eq!(decoded.before.get("sp"), Some(&StateValue::NotMeasured));
    }

    /// Test-only decoder for the canonical text (the crate has no Deserialize
    /// impl by design; this proves the encoding is lossless).
    fn decode(canonical: &str) -> ObservationRecord {
        fn state(v: &serde_json::Value) -> StateValue {
            if v.get("not_measured").is_some() {
                StateValue::NotMeasured
            } else {
                StateValue::Measured(v["measured"].clone())
            }
        }
        fn state_map(v: &serde_json::Value) -> BTreeMap<String, StateValue> {
            v.as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), state(v)))
                .collect()
        }
        fn opt_state(v: &serde_json::Value) -> Option<StateValue> {
            if v.is_null() {
                None
            } else {
                Some(state(v))
            }
        }
        let v: serde_json::Value = serde_json::from_str(canonical).unwrap();
        let rec = ObservationRecord::new(
            serde_json::from_value(v["state_keys"].clone()).unwrap(),
            state_map(&v["requested_inputs"]),
            state_map(&v["echoed_inputs"]),
            state_map(&v["before"]),
            state_map(&v["after"]),
            MeasurementPoint {
                name: v["measurement_point"]["name"].as_str().unwrap().into(),
                covers: serde_json::from_value(v["measurement_point"]["covers"].clone()).unwrap(),
            },
            serde_json::from_value(v["covered_fields"].clone()).unwrap(),
        )
        .with_pair(
            v["pair_key"].as_str().map(str::to_string),
            opt_state(&v["pair_expected"]),
            opt_state(&v["pair_observed"]),
        );
        rec
    }

    #[test]
    fn measurement_point_cannot_claim_undeclared_field() {
        let rec = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&["sp"]),
            BTreeSet::from(["sp".into()]),
        );
        assert!(rec.verify().is_err());
    }

    #[test]
    fn tamper_refused() {
        let mut rec = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&[]),
            BTreeSet::new(),
        );
        rec.digest = "0".repeat(64);
        assert!(rec.verify().is_err());
        // Mutating a data field without resealing is also refused.
        let mut rec = ObservationRecord::new(
            vec!["sp".into()],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::from([("sp".into(), StateValue::NotMeasured)]),
            BTreeMap::new(),
            point(&["sp"]),
            BTreeSet::new(),
        );
        rec.before.insert(
            "sp".into(),
            StateValue::Measured(serde_json::json!("changed")),
        );
        assert!(rec.verify().is_err());
    }

    #[test]
    fn echo_mismatch_refused() {
        let mut req = BTreeMap::new();
        req.insert("a".into(), StateValue::Measured(serde_json::json!(1)));
        let mut echo = BTreeMap::new();
        echo.insert("a".into(), StateValue::Measured(serde_json::json!(2)));
        let rec = ObservationRecord::new(
            vec![],
            req,
            echo,
            BTreeMap::new(),
            BTreeMap::new(),
            point(&[]),
            BTreeSet::new(),
        );
        assert!(rec.verify().is_err());
    }

    #[test]
    fn uncovered_field_refused() {
        let rec = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&[]),
            BTreeSet::from(["sp".into()]),
        );
        assert!(rec.verify().is_err());
    }

    #[test]
    fn pair_mismatch_refused() {
        let rec = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&[]),
            BTreeSet::new(),
        )
        .with_pair(
            Some("temp".into()),
            Some(StateValue::Measured(serde_json::json!("cold"))),
            Some(StateValue::Measured(serde_json::json!("warm"))),
        );
        assert!(rec.verify().is_err());
    }

    #[test]
    fn digest_is_integrity_not_authenticity() {
        // mutate a field, re-seal, verify succeeds (digest is integrity, not MAC)
        let mut rec = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&[]),
            BTreeSet::new(),
        );
        rec.state_keys = vec!["x".into()];
        rec.seal();
        assert!(rec.verify().is_ok());
    }

    #[test]
    fn pair_match_ok() {
        let rec = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&[]),
            BTreeSet::new(),
        )
        .with_pair(
            Some("temp".into()),
            Some(StateValue::Measured(serde_json::json!("cold"))),
            Some(StateValue::Measured(serde_json::json!("cold"))),
        );
        assert!(rec.verify().is_ok());
    }

    #[test]
    fn pair_missing_refused() {
        let rec = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&[]),
            BTreeSet::new(),
        )
        .with_pair(
            Some("temp".into()),
            Some(StateValue::Measured(serde_json::json!("cold"))),
            None,
        );
        assert!(rec.verify().is_err());
    }

    #[test]
    fn pair_without_key_refused() {
        let rec = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&[]),
            BTreeSet::new(),
        )
        .with_pair(
            None,
            Some(StateValue::Measured(serde_json::json!("cold"))),
            Some(StateValue::Measured(serde_json::json!("cold"))),
        );
        assert!(rec.verify().is_err());
    }

    #[test]
    fn empty_state_keys_rejects_before() {
        let mut before = BTreeMap::new();
        before.insert("sp".into(), StateValue::NotMeasured);
        let rec = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            before,
            BTreeMap::new(),
            point(&[]),
            BTreeSet::new(),
        );
        assert!(rec.verify().is_err());
    }

    #[test]
    fn measure_point_covers_must_be_state_keys() {
        let rec = ObservationRecord::new(
            vec!["sp".into()],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&["unknown"]),
            BTreeSet::new(),
        );
        assert!(rec.verify().is_err());
    }

    #[test]
    fn canonical_distinguishes_measured_marker() {
        let mut before1 = BTreeMap::new();
        before1.insert(
            "sp".into(),
            StateValue::Measured(serde_json::json!("NOT_MEASURED")),
        );
        let rec1 = ObservationRecord::new(
            vec!["sp".into()],
            BTreeMap::new(),
            BTreeMap::new(),
            before1,
            BTreeMap::new(),
            point(&["sp"]),
            BTreeSet::new(),
        );
        let mut before2 = BTreeMap::new();
        before2.insert("sp".into(), StateValue::NotMeasured);
        let rec2 = ObservationRecord::new(
            vec!["sp".into()],
            BTreeMap::new(),
            BTreeMap::new(),
            before2,
            BTreeMap::new(),
            point(&["sp"]),
            BTreeSet::new(),
        );
        assert_ne!(rec1.canonical_string(), rec2.canonical_string());
    }

    #[test]
    fn canonical_distinguishes_pair_none() {
        let rec_none = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&[]),
            BTreeSet::new(),
        )
        .with_pair(None, None, None);
        let rec_some = ObservationRecord::new(
            vec![],
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            point(&[]),
            BTreeSet::new(),
        )
        .with_pair(
            None,
            None,
            Some(StateValue::Measured(serde_json::Value::Null)),
        );
        assert_ne!(rec_none.canonical_string(), rec_some.canonical_string());
    }
}
