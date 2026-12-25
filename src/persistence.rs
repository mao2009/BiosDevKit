//! Generic persistence / multi-disc / reset contract evaluator.
//!
//! Evaluates an observed event sequence against a declared contract and
//! reports violations structurally. It never relaxes the contract to
//! make an unfinished implementation pass: a missing save is a
//! violation, full stop. Cold boot and power cycle clear volatile
//! context; warm reset behaviour is contract-declared (the oss-3do
//! warm-resume path is exactly such a one-shot context contract).
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistEvent {
    ColdBoot,
    WarmReset,
    PowerCycle,
    /// `None` = internal NVRAM media.
    Save {
        media: Option<String>,
    },
    Load {
        media: Option<String>,
    },
    DiscSwap {
        media: String,
    },
    /// Data-bearing save (CR-BDK-03). `success=false` records a failed
    /// operation and stores nothing.
    SaveData {
        media: Option<String>,
        id: String,
        generation: u64,
        size: usize,
        digest: String,
        success: bool,
    },
    /// Data-bearing load with read-back digest/size evidence.
    LoadData {
        media: Option<String>,
        id: String,
        generation: u64,
        size: usize,
        digest: String,
        success: bool,
    },
    ContextSet {
        id: String,
    },
    ContextConsumed {
        id: String,
    },
    StateDiscarded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistContract {
    pub nvram_survives_power_cycle: bool,
    pub context_survives_warm_reset: bool,
    pub context_survives_power_cycle: bool,
    pub save_bound_to_media: bool,
    pub load_requires_prior_save: bool,
}

impl Default for PersistContract {
    fn default() -> Self {
        Self {
            nvram_survives_power_cycle: true,
            context_survives_warm_reset: true,
            context_survives_power_cycle: false,
            save_bound_to_media: true,
            load_requires_prior_save: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViolationKind {
    LoadWithoutSave,
    LoadWrongMedia,
    ContextLostOnWarmReset,
    ContextLostOnPowerCycle,
    ContextDoubleConsume,
    ContextUnknownConsume,
    DataDigestMismatch,
    DataGenerationMismatch,
    DataSizeMismatch,
    OperationFailed,
}

impl ViolationKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ViolationKind::LoadWithoutSave => "LOAD_WITHOUT_SAVE",
            ViolationKind::LoadWrongMedia => "LOAD_WRONG_MEDIA",
            ViolationKind::ContextLostOnWarmReset => "CONTEXT_LOST_ON_WARM_RESET",
            ViolationKind::ContextLostOnPowerCycle => "CONTEXT_LOST_ON_POWER_CYCLE",
            ViolationKind::ContextDoubleConsume => "CONTEXT_DOUBLE_CONSUME",
            ViolationKind::ContextUnknownConsume => "CONTEXT_UNKNOWN_CONSUME",
            ViolationKind::DataDigestMismatch => "DATA_DIGEST_MISMATCH",
            ViolationKind::DataGenerationMismatch => "DATA_GENERATION_MISMATCH",
            ViolationKind::DataSizeMismatch => "DATA_SIZE_MISMATCH",
            ViolationKind::OperationFailed => "OPERATION_FAILED",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub index: usize,
    pub kind: ViolationKind,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistVerdict {
    /// At least one data load matched its save exactly on generation,
    /// size and a full 64-hex SHA-256 digest, no violations (R3-08).
    DataVerified,
    /// Event order compliant, but no real-data evidence (CR-BDK-03).
    EventContractCompliant,
    /// No evidence events at all: neither compliance nor success can
    /// be claimed (R3-09). `is_compliant()` may still be true.
    InsufficientEvidence,
    NonCompliant,
}

impl PersistVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            PersistVerdict::DataVerified => "DATA_VERIFIED",
            PersistVerdict::EventContractCompliant => "EVENT_CONTRACT_COMPLIANT",
            PersistVerdict::InsufficientEvidence => "INSUFFICIENT_EVIDENCE",
            PersistVerdict::NonCompliant => "NON_COMPLIANT",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistenceReport {
    pub violations: Vec<Violation>,
    pub saves_observed: usize,
    pub loads_ok: usize,
    pub loads_data_ok: usize,
    pub context_ops_observed: usize,
    pub final_media: Option<String>,
}

impl PersistenceReport {
    /// Compliant means no violations; it does *not* by itself prove
    /// evidence exists (see `has_evidence`).
    pub fn is_compliant(&self) -> bool {
        self.violations.is_empty()
    }
    pub fn has_evidence(&self) -> bool {
        self.saves_observed > 0
            || self.loads_ok > 0
            || self.loads_data_ok > 0
            || self.context_ops_observed > 0
    }
    pub fn verdict(&self) -> PersistVerdict {
        if !self.violations.is_empty() {
            PersistVerdict::NonCompliant
        } else if self.loads_data_ok > 0 {
            PersistVerdict::DataVerified
        } else if !self.has_evidence() {
            PersistVerdict::InsufficientEvidence
        } else {
            PersistVerdict::EventContractCompliant
        }
    }
    /// Publication-safe report (CR-BDK-05): identifiers (media ids,
    /// context ids, file names) and violation details are omitted
    /// entirely; only structural verdicts, counts, and violation kinds remain.
    pub fn to_public_json(&self) -> Value {
        json!({
            "schema": "biosdevkit-persistence-public-v1",
            "verdict": self.verdict().as_str(),
            "compliant": self.is_compliant(),
            "has_evidence": self.has_evidence(),
            "saves_observed": self.saves_observed,
            "loads_ok": self.loads_ok,
            "loads_data_ok": self.loads_data_ok,
            "context_ops_observed": self.context_ops_observed,
            // final_media omitted entirely: truncated hashes of
            // low-entropy labels are dictionary-reversible (CR2-PERS-01).
            "violations": self.violations.iter().map(|v| json!({
                "index": v.index, "kind": v.kind.as_str(),
            })).collect::<Vec<_>>(),
        })
    }
    pub fn to_json(&self) -> Value {
        json!({
            "schema": "biosdevkit-persistence-v1",
            "verdict": self.verdict().as_str(),
            "loads_data_ok": self.loads_data_ok,
            "compliant": self.is_compliant(),
            "has_evidence": self.has_evidence(),
            "saves_observed": self.saves_observed,
            "loads_ok": self.loads_ok,
            "context_ops_observed": self.context_ops_observed,
            "final_media": self.final_media,
            "violations": self.violations.iter().map(|v| json!({
                "index": v.index, "kind": v.kind.as_str(), "detail": v.detail,
            })).collect::<Vec<_>>(),
        })
    }
}

/// Shape check for data-event ingestion (>= 8 hex chars). Short
/// digests may still be *matched* as events, but see
/// `full_sha256_digest`: they can never produce `DATA_VERIFIED`.
fn valid_digest(d: &str) -> bool {
    d.len() >= 8 && d.chars().all(|c| c.is_ascii_hexdigit())
}

/// Full SHA-256 digest: exactly 64 hex chars (R3-08). Required for
/// `DATA_VERIFIED`; comparison is case-insensitive (lowercased).
fn full_sha256_digest(d: &str) -> bool {
    d.len() == 64 && d.chars().all(|c| c.is_ascii_hexdigit())
}

fn media_key(m: &Option<String>) -> String {
    match m {
        Some(s) => format!("disc:{s}"),
        None => "nvram".to_string(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LostCause {
    WarmReset,
    PowerCycle,
}

pub fn evaluate(contract: &PersistContract, events: &[PersistEvent]) -> PersistenceReport {
    let mut saves: BTreeSet<String> = BTreeSet::new();
    let mut contexts: BTreeSet<String> = BTreeSet::new();
    let mut consumed_ids: BTreeSet<String> = BTreeSet::new();
    let mut lost: BTreeMap<String, LostCause> = BTreeMap::new();
    let mut current_media: Option<String> = None;
    let mut violations = Vec::new();
    let mut saves_observed = 0usize;
    let mut loads_ok = 0usize;
    let mut loads_data_ok = 0usize;
    let mut context_ops_observed = 0usize;
    // (effective_media_key, id) -> (generation, size, digest_lowercase)
    let mut records: BTreeMap<(String, String), (u64, usize, String)> = BTreeMap::new();
    let eff_key = |contract: &PersistContract, media: &Option<String>| -> String {
        if contract.save_bound_to_media {
            media_key(media)
        } else {
            "*".to_string()
        }
    };

    let clear_contexts = |cause: LostCause,
                          contexts: &mut BTreeSet<String>,
                          lost: &mut BTreeMap<String, LostCause>| {
        for c in std::mem::take(contexts) {
            lost.insert(c, cause);
        }
    };

    for (index, ev) in events.iter().enumerate() {
        match ev {
            PersistEvent::Save { media } => {
                saves_observed += 1;
                saves.insert(media_key(media));
            }
            PersistEvent::Load { media } => {
                // Policy matrix (CR-BDK-04):
                // bound=T,requires=T: same-media save required.
                // bound=T,requires=F: wrong-media still a violation when
                //   saves exist elsewhere; empty store loads freely.
                // bound=F,requires=T: any-media save satisfies; id and
                //   generation (data events) still enforced.
                // bound=F,requires=F: any load is contractually allowed.
                let key = media_key(media);
                let satisfied = if contract.save_bound_to_media {
                    saves.contains(&key)
                } else {
                    !saves.is_empty()
                };
                if satisfied {
                    loads_ok += 1;
                } else if contract.save_bound_to_media && !saves.is_empty() {
                    violations.push(Violation {
                        index,
                        kind: ViolationKind::LoadWrongMedia,
                        detail: format!("load from '{key}' but saves exist only for other media"),
                    });
                } else if contract.load_requires_prior_save {
                    violations.push(Violation {
                        index,
                        kind: ViolationKind::LoadWithoutSave,
                        detail: format!("load from '{key}' with no prior save"),
                    });
                } else {
                    loads_ok += 1;
                }
            }
            PersistEvent::SaveData {
                media,
                id,
                generation,
                size,
                digest,
                success,
            } => {
                if !valid_digest(digest) {
                    violations.push(Violation {
                        index,
                        kind: ViolationKind::OperationFailed,
                        detail: format!("save of '{id}' has malformed digest evidence"),
                    });
                    continue;
                }
                if !success {
                    violations.push(Violation {
                        index,
                        kind: ViolationKind::OperationFailed,
                        detail: format!("save of '{id}' reported failure"),
                    });
                } else {
                    saves.insert(media_key(media));
                    saves_observed += 1;
                    records.insert(
                        (eff_key(contract, media), id.clone()),
                        (*generation, *size, digest.to_ascii_lowercase()),
                    );
                }
            }
            PersistEvent::LoadData {
                media,
                id,
                generation,
                size,
                digest,
                success,
            } => {
                if !valid_digest(digest) {
                    violations.push(Violation {
                        index,
                        kind: ViolationKind::OperationFailed,
                        detail: format!("load of '{id}' has malformed digest evidence"),
                    });
                    continue;
                }
                if !success {
                    violations.push(Violation {
                        index,
                        kind: ViolationKind::OperationFailed,
                        detail: format!("load of '{id}' reported failure"),
                    });
                    continue;
                }
                let key = (eff_key(contract, media), id.clone());
                match records.get(&key) {
                    Some((g, sz, dg)) => {
                        let mut bad = false;
                        if *g != *generation {
                            violations.push(Violation { index, kind: ViolationKind::DataGenerationMismatch, detail: format!("load generation {generation} != save generation {g} for '{id}'") });
                            bad = true;
                        }
                        if *sz != *size {
                            violations.push(Violation {
                                index,
                                kind: ViolationKind::DataSizeMismatch,
                                detail: format!("load size {size} != save size {sz} for '{id}'"),
                            });
                            bad = true;
                        }
                        if *dg != digest.to_ascii_lowercase() {
                            violations.push(Violation {
                                index,
                                kind: ViolationKind::DataDigestMismatch,
                                detail: format!("read-back digest mismatch for '{id}'"),
                            });
                            bad = true;
                        }
                        if !bad {
                            // R3-08: only a full SHA-256 on both sides
                            // counts as data-verified. A matching short
                            // digest is an observed load, not verification.
                            if full_sha256_digest(dg) && full_sha256_digest(digest) {
                                loads_data_ok += 1;
                            }
                            loads_ok += 1;
                        }
                    }
                    None => {
                        // Media binding concerns which media holds a
                        // save of *this id*, not whether any unrelated
                        // record exists. LOAD_WRONG_MEDIA requires the
                        // same id to exist on other media; an id absent
                        // everywhere is a missing save (or an allowed
                        // observed load when no prior save is required).
                        // With save_bound_to_media=false, media-unbound
                        // same-id matching above already covers saved ids.
                        let same_id_on_other_media = contract.save_bound_to_media
                            && records
                                .keys()
                                .any(|(k, rec_id)| rec_id == id && k != &key.0);
                        if same_id_on_other_media {
                            violations.push(Violation {
                                index,
                                kind: ViolationKind::LoadWrongMedia,
                                detail: format!("data load of '{id}' from wrong media"),
                            });
                        } else if contract.load_requires_prior_save {
                            violations.push(Violation {
                                index,
                                kind: ViolationKind::LoadWithoutSave,
                                detail: format!("data load of '{id}' with no matching save"),
                            });
                        } else {
                            loads_ok += 1;
                        }
                    }
                }
            }
            PersistEvent::DiscSwap { media } => {
                current_media = Some(media.clone());
            }
            PersistEvent::ContextSet { id } => {
                context_ops_observed += 1;
                lost.remove(id);
                consumed_ids.remove(id);
                contexts.insert(id.clone());
            }
            PersistEvent::ContextConsumed { id } => {
                context_ops_observed += 1;
                if contexts.remove(id) {
                    lost.remove(id);
                    consumed_ids.insert(id.clone());
                } else if let Some(cause) = lost.remove(id) {
                    let kind = match cause {
                        LostCause::WarmReset => ViolationKind::ContextLostOnWarmReset,
                        LostCause::PowerCycle => ViolationKind::ContextLostOnPowerCycle,
                    };
                    violations.push(Violation {
                        index,
                        kind,
                        detail: format!("context '{id}' consumed after it was cleared"),
                    });
                } else if consumed_ids.contains(id) {
                    violations.push(Violation {
                        index,
                        kind: ViolationKind::ContextDoubleConsume,
                        detail: format!("context '{id}' consumed more than once"),
                    });
                } else {
                    violations.push(Violation {
                        index,
                        kind: ViolationKind::ContextUnknownConsume,
                        detail: format!("context '{id}' consumed but never set"),
                    });
                    consumed_ids.insert(id.clone());
                }
            }
            PersistEvent::WarmReset => {
                if !contract.context_survives_warm_reset {
                    clear_contexts(LostCause::WarmReset, &mut contexts, &mut lost);
                }
            }
            PersistEvent::PowerCycle | PersistEvent::ColdBoot => {
                if !contract.nvram_survives_power_cycle {
                    saves.clear();
                    records.clear();
                }
                if !contract.context_survives_power_cycle {
                    clear_contexts(LostCause::PowerCycle, &mut contexts, &mut lost);
                }
                current_media = None;
            }
            PersistEvent::StateDiscarded => {
                // `lost` and `consumed_ids` intentionally survive: an
                // already-incurred loss must not be washed out (R1-04).
                saves.clear();
                records.clear();
                contexts.clear();
            }
        }
    }
    PersistenceReport {
        violations,
        saves_observed,
        loads_ok,
        loads_data_ok,
        context_ops_observed,
        final_media: current_media,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save(m: Option<&str>) -> PersistEvent {
        PersistEvent::Save {
            media: m.map(|s| s.to_string()),
        }
    }
    fn load(m: Option<&str>) -> PersistEvent {
        PersistEvent::Load {
            media: m.map(|s| s.to_string()),
        }
    }
    fn ctx(id: &str) -> PersistEvent {
        PersistEvent::ContextSet { id: id.into() }
    }
    fn use_ctx(id: &str) -> PersistEvent {
        PersistEvent::ContextConsumed { id: id.into() }
    }

    #[test]
    fn save_then_load_ok() {
        let r = evaluate(&PersistContract::default(), &[save(None), load(None)]);
        assert!(r.is_compliant() && r.has_evidence());
        assert_eq!(r.loads_ok, 1);
    }

    #[test]
    fn load_without_save_is_violation() {
        let r = evaluate(&PersistContract::default(), &[load(None)]);
        assert_eq!(r.violations.len(), 1);
        assert_eq!(r.violations[0].kind, ViolationKind::LoadWithoutSave);
        assert!(!r.is_compliant());
    }

    #[test]
    fn power_cycle_respects_nvram_flag() {
        let ok = evaluate(
            &PersistContract::default(),
            &[save(None), PersistEvent::PowerCycle, load(None)],
        );
        assert!(ok.is_compliant(), "{ok:?}");
        let c = PersistContract {
            nvram_survives_power_cycle: false,
            ..Default::default()
        };
        let bad = evaluate(&c, &[save(None), PersistEvent::PowerCycle, load(None)]);
        assert_eq!(bad.violations[0].kind, ViolationKind::LoadWithoutSave);
        // cold boot behaves like power cycle for saves
        let cold = evaluate(&c, &[save(None), PersistEvent::ColdBoot, load(None)]);
        assert_eq!(cold.violations[0].kind, ViolationKind::LoadWithoutSave);
    }

    #[test]
    fn warm_reset_context_contract() {
        let ok = evaluate(
            &PersistContract::default(),
            &[ctx("resume"), PersistEvent::WarmReset, use_ctx("resume")],
        );
        assert!(ok.is_compliant());
        let c = PersistContract {
            context_survives_warm_reset: false,
            ..Default::default()
        };
        let bad = evaluate(
            &c,
            &[ctx("resume"), PersistEvent::WarmReset, use_ctx("resume")],
        );
        assert_eq!(
            bad.violations[0].kind,
            ViolationKind::ContextLostOnWarmReset
        );
        // power cycle always loses context under default contract
        let pc = evaluate(
            &PersistContract::default(),
            &[ctx("resume"), PersistEvent::PowerCycle, use_ctx("resume")],
        );
        assert_eq!(
            pc.violations[0].kind,
            ViolationKind::ContextLostOnPowerCycle
        );
    }

    #[test]
    fn wrong_media_and_disc_swap() {
        let ev = vec![
            save(Some("disc-a")),
            PersistEvent::DiscSwap {
                media: "disc-b".into(),
            },
            load(Some("disc-a")),
        ];
        let r = evaluate(&PersistContract::default(), &ev);
        assert!(
            r.is_compliant(),
            "explicit old-media load still finds its save: {r:?}"
        );
        let ev2 = vec![
            save(Some("disc-a")),
            PersistEvent::DiscSwap {
                media: "disc-b".into(),
            },
            load(None), // current media disc-b, no save there
        ];
        let r = evaluate(&PersistContract::default(), &ev2);
        assert_eq!(r.violations[0].kind, ViolationKind::LoadWrongMedia);
        assert_eq!(r.final_media.as_deref(), Some("disc-b"));
    }

    #[test]
    fn double_and_unknown_consume_are_violations() {
        let seq = vec![ctx("x"), use_ctx("x"), use_ctx("x")];
        let r = evaluate(&PersistContract::default(), &seq);
        assert_eq!(
            r.violations.last().unwrap().kind,
            ViolationKind::ContextDoubleConsume
        );
        let r = evaluate(&PersistContract::default(), &[use_ctx("never")]);
        assert_eq!(r.violations[0].kind, ViolationKind::ContextUnknownConsume);
    }

    #[test]
    fn discard_does_not_wash_out_context_loss() {
        let c = PersistContract {
            context_survives_warm_reset: false,
            ..Default::default()
        };
        let r = evaluate(
            &c,
            &[
                ctx("x"),
                PersistEvent::WarmReset,
                PersistEvent::StateDiscarded,
                use_ctx("x"),
            ],
        );
        assert_eq!(r.violations[0].kind, ViolationKind::ContextLostOnWarmReset);
    }

    #[test]
    fn none_media_is_always_internal_nvram() {
        // R1-07: save under None is NVRAM even with a disc inserted.
        let seq = vec![
            PersistEvent::DiscSwap {
                media: "disc-a".into(),
            },
            save(None),
            PersistEvent::PowerCycle,
            load(None),
        ];
        let r = evaluate(&PersistContract::default(), &seq);
        assert!(r.is_compliant(), "{r:?}");
    }

    #[test]
    fn empty_sequence_is_vacuously_compliant_without_evidence() {
        let r = evaluate(&PersistContract::default(), &[]);
        assert!(r.is_compliant());
        assert!(!r.has_evidence());
        // R3-09: no evidence is its own verdict, not a success.
        assert_eq!(r.verdict(), PersistVerdict::InsufficientEvidence);
    }

    /// Expand an 8-char fixture digest to a full 64-hex digest (R3-08).
    fn d64(s: &str) -> String {
        s.repeat(8)
    }

    #[test]
    fn short_digest_match_is_not_data_verified() {
        // R3-08: matching truncated digests observe a load but must
        // never yield DATA_VERIFIED.
        let r = evaluate(
            &PersistContract::default(),
            &[
                save_data(None, 3, 64, "ab123456"),
                load_data(None, 3, 64, "AB123456"),
            ],
        );
        assert!(r.violations.is_empty(), "{r:?}");
        assert_eq!(r.loads_data_ok, 0);
        assert_eq!(r.verdict(), PersistVerdict::EventContractCompliant);
    }

    fn save_data(media: Option<&str>, gen: u64, size: usize, digest: &str) -> PersistEvent {
        PersistEvent::SaveData {
            media: media.map(|x| x.to_string()),
            id: "slot1".into(),
            generation: gen,
            size,
            digest: digest.into(),
            success: true,
        }
    }
    fn load_data(media: Option<&str>, gen: u64, size: usize, digest: &str) -> PersistEvent {
        PersistEvent::LoadData {
            media: media.map(|x| x.to_string()),
            id: "slot1".into(),
            generation: gen,
            size,
            digest: digest.into(),
            success: true,
        }
    }

    #[test]
    fn data_verified_only_on_exact_match() {
        let c = PersistContract::default();
        let ok = evaluate(
            &c,
            &[
                save_data(None, 3, 64, &d64("ab123456")),
                load_data(None, 3, 64, &d64("AB123456")),
            ],
        );
        assert_eq!(ok.verdict(), PersistVerdict::DataVerified, "{ok:?}");
        let bad_digest = evaluate(
            &c,
            &[
                save_data(None, 3, 64, "ab123456"),
                load_data(None, 3, 64, "ffffffff"),
            ],
        );
        assert_eq!(
            bad_digest.violations[0].kind,
            ViolationKind::DataDigestMismatch
        );
        assert_eq!(bad_digest.verdict(), PersistVerdict::NonCompliant);
        let bad_gen = evaluate(
            &c,
            &[
                save_data(None, 3, 64, "ab123456"),
                load_data(None, 2, 64, "ab123456"),
            ],
        );
        assert_eq!(
            bad_gen.violations[0].kind,
            ViolationKind::DataGenerationMismatch
        );
        let bad_size = evaluate(
            &c,
            &[
                save_data(None, 3, 64, "ab123456"),
                load_data(None, 3, 32, "ab123456"),
            ],
        );
        assert_eq!(bad_size.violations[0].kind, ViolationKind::DataSizeMismatch);
        // plain events alone never claim data verification
        let plain = evaluate(&c, &[save(None), load(None)]);
        assert_eq!(plain.verdict(), PersistVerdict::EventContractCompliant);
    }

    #[test]
    fn policy_matrix_all_four_combinations() {
        // (bound, requires) x scenarios evaluated table-driven.
        let cases: &[(bool, bool, &[PersistEvent], bool)] = &[
            // bound=T requires=T: wrong media load violates
            (
                true,
                true,
                &[
                    save_data(Some("disc-a"), 1, 8, "d1111111"),
                    load_data(Some("disc-b"), 1, 8, "d1111111"),
                ],
                false,
            ),
            // bound=T requires=F: wrong media still violates when saves exist
            (
                true,
                false,
                &[
                    save_data(Some("disc-a"), 1, 8, "d1111111"),
                    load_data(Some("disc-b"), 1, 8, "d1111111"),
                ],
                false,
            ),
            // bound=T requires=F: empty store load allowed
            (
                true,
                false,
                &[load_data(Some("disc-b"), 1, 8, "d1111111")],
                true,
            ),
            // bound=F requires=T: other-media save satisfies but data must match
            (
                false,
                true,
                &[
                    save_data(Some("disc-a"), 1, 8, "d1111111"),
                    load_data(Some("disc-b"), 1, 8, "d1111111"),
                ],
                true,
            ),
            // bound=F requires=T: no save at all violates
            (
                false,
                true,
                &[load_data(Some("disc-b"), 1, 8, "d1111111")],
                false,
            ),
            // bound=F requires=F: load with no save allowed
            (
                false,
                false,
                &[load_data(Some("disc-b"), 1, 8, "d1111111")],
                true,
            ),
            // bound=T requires=T: exact data round-trip ok
            (
                true,
                true,
                &[
                    save_data(Some("disc-a"), 7, 8, "d1111111"),
                    load_data(Some("disc-a"), 7, 8, "d1111111"),
                ],
                true,
            ),
        ];
        for (i, (bound, requires, events, compliant)) in cases.iter().enumerate() {
            let c = PersistContract {
                save_bound_to_media: *bound,
                load_requires_prior_save: *requires,
                ..Default::default()
            };
            let r = evaluate(&c, events);
            assert_eq!(
                r.is_compliant(),
                *compliant,
                "case {i} bound={bound} requires={requires}: {r:?}"
            );
        }
    }

    #[test]
    fn failed_operations_are_violations() {
        let mut failed_save = save_data(None, 1, 8, "d1111111");
        if let PersistEvent::SaveData { success, .. } = &mut failed_save {
            *success = false;
        }
        let r = evaluate(&PersistContract::default(), &[failed_save]);
        assert_eq!(r.violations[0].kind, ViolationKind::OperationFailed);
    }

    fn data_ev(media: Option<&str>, id: &str, digest: &str) -> PersistEvent {
        PersistEvent::SaveData {
            media: media.map(String::from),
            id: id.into(),
            generation: 7,
            size: 64,
            digest: digest.into(),
            success: true,
        }
    }

    /// Round-5 R5-02: `LoadWrongMedia` requires the same id to exist as
    /// a record on other media, never merely an unrelated save elsewhere.
    /// Absent ids are `LoadWithoutSave` (or allowed when no prior save
    /// is required). Full matrix over save/load media+id combinations
    /// and all four `save_bound_to_media` x `load_requires_prior_save`
    /// flags.
    #[test]
    fn data_load_matching_policy_matrix() {
        #[derive(Clone, Copy)]
        enum Expect {
            Verified,
            Allowed,
            WrongMedia,
            WithoutSave,
        }
        type Case<'a> = (
            &'a str,
            &'a [(Option<&'a str>, &'a str)],
            Option<&'a str>,
            &'a str,
            [Expect; 4],
        );
        let full = d64("ab123456");
        // Expected outcomes in flag order (T,T), (T,F), (F,T), (F,F).
        let cases: &[Case<'_>] = &[
            (
                "same media / same id",
                &[(Some("disc-a"), "slot1")],
                Some("disc-a"),
                "slot1",
                [Expect::Verified; 4],
            ),
            (
                "same media / different id",
                &[(Some("disc-a"), "slot1")],
                Some("disc-a"),
                "slot2",
                [
                    Expect::WithoutSave,
                    Expect::Allowed,
                    Expect::WithoutSave,
                    Expect::Allowed,
                ],
            ),
            (
                "different media / same id",
                &[(Some("disc-a"), "slot1")],
                Some("disc-b"),
                "slot1",
                [
                    Expect::WrongMedia,
                    Expect::WrongMedia,
                    Expect::Verified,
                    Expect::Verified,
                ],
            ),
            (
                "different media / different id (save-id/media conflation)",
                &[(Some("disc-a"), "slot1")],
                Some("disc-b"),
                "slot2",
                [
                    Expect::WithoutSave,
                    Expect::Allowed,
                    Expect::WithoutSave,
                    Expect::Allowed,
                ],
            ),
            (
                "no save record / disc",
                &[],
                Some("disc-b"),
                "slot1",
                [
                    Expect::WithoutSave,
                    Expect::Allowed,
                    Expect::WithoutSave,
                    Expect::Allowed,
                ],
            ),
            (
                "internal NVRAM save / disc load",
                &[(None, "slot1")],
                Some("disc-a"),
                "slot1",
                [
                    Expect::WrongMedia,
                    Expect::WrongMedia,
                    Expect::Verified,
                    Expect::Verified,
                ],
            ),
            (
                "disc save / internal NVRAM load",
                &[(Some("disc-a"), "slot1")],
                None,
                "slot1",
                [
                    Expect::WrongMedia,
                    Expect::WrongMedia,
                    Expect::Verified,
                    Expect::Verified,
                ],
            ),
            (
                "internal NVRAM save / NVRAM load",
                &[(None, "slot1")],
                None,
                "slot1",
                [Expect::Verified; 4],
            ),
            (
                "internal NVRAM save / NVRAM wrong id",
                &[(None, "slot1")],
                None,
                "slot2",
                [
                    Expect::WithoutSave,
                    Expect::Allowed,
                    Expect::WithoutSave,
                    Expect::Allowed,
                ],
            ),
            (
                "unrelated saves on both media / target-media absent id",
                &[(Some("disc-a"), "slot1"), (Some("disc-b"), "slot2")],
                Some("disc-a"),
                "slot3",
                [
                    Expect::WithoutSave,
                    Expect::Allowed,
                    Expect::WithoutSave,
                    Expect::Allowed,
                ],
            ),
            (
                "multi-record exact match on target media",
                &[(Some("disc-a"), "slot1"), (Some("disc-b"), "slot2")],
                Some("disc-a"),
                "slot1",
                [Expect::Verified; 4],
            ),
            (
                "same id on other media / unrelated save on load media",
                &[(Some("disc-a"), "slot1"), (Some("disc-b"), "slot2")],
                Some("disc-a"),
                "slot2",
                [
                    Expect::WrongMedia,
                    Expect::WrongMedia,
                    Expect::Verified,
                    Expect::Verified,
                ],
            ),
            (
                "unrelated ids across both media",
                &[(Some("disc-a"), "slot1"), (Some("disc-b"), "slot2")],
                Some("disc-b"),
                "slot3",
                [
                    Expect::WithoutSave,
                    Expect::Allowed,
                    Expect::WithoutSave,
                    Expect::Allowed,
                ],
            ),
        ];
        let flags = [(true, true), (true, false), (false, true), (false, false)];
        for (label, saves, load_media, load_id, expected) in cases {
            for (i, &(bound, requires)) in flags.iter().enumerate() {
                let c = PersistContract {
                    save_bound_to_media: bound,
                    load_requires_prior_save: requires,
                    ..Default::default()
                };
                let mut events: Vec<PersistEvent> =
                    saves.iter().map(|(m, id)| data_ev(*m, id, &full)).collect();
                events.push(PersistEvent::LoadData {
                    media: load_media.map(String::from),
                    id: (*load_id).into(),
                    generation: 7,
                    size: 64,
                    digest: full.clone(),
                    success: true,
                });
                let r = evaluate(&c, &events);
                let (kind, verdict, loads_ok, loads_data_ok) = match expected[i] {
                    Expect::Verified => (None, PersistVerdict::DataVerified, 1, 1),
                    Expect::Allowed => (None, PersistVerdict::EventContractCompliant, 1, 0),
                    Expect::WrongMedia => (
                        Some(ViolationKind::LoadWrongMedia),
                        PersistVerdict::NonCompliant,
                        0,
                        0,
                    ),
                    Expect::WithoutSave => (
                        Some(ViolationKind::LoadWithoutSave),
                        PersistVerdict::NonCompliant,
                        0,
                        0,
                    ),
                };
                assert_eq!(
                    r.verdict(),
                    verdict,
                    "{label} bound={bound} requires={requires}: {r:?}"
                );
                assert_eq!(
                    r.loads_ok, loads_ok,
                    "{label} bound={bound} requires={requires}"
                );
                assert_eq!(
                    r.loads_data_ok, loads_data_ok,
                    "{label} bound={bound} requires={requires}"
                );
                assert_eq!(
                    r.violations.iter().map(|v| v.kind).collect::<Vec<_>>(),
                    kind.into_iter().collect::<Vec<_>>(),
                    "{label} bound={bound} requires={requires}: {r:?}"
                );
            }
        }
    }

    #[test]
    fn data_evidence_downgrade_and_mismatches_preserved_under_all_flags() {
        let flags = [(true, true), (true, false), (false, true), (false, false)];
        let full = d64("ab123456");
        for (bound, requires) in flags {
            let c = PersistContract {
                save_bound_to_media: bound,
                load_requires_prior_save: requires,
                ..Default::default()
            };
            // Short digest match: observed load, never DATA_VERIFIED.
            let short = evaluate(
                &c,
                &[
                    data_ev(Some("disc-a"), "slot1", "ab123456"),
                    PersistEvent::LoadData {
                        media: Some("disc-a".into()),
                        id: "slot1".into(),
                        generation: 7,
                        size: 64,
                        digest: "AB123456".into(),
                        success: true,
                    },
                ],
            );
            assert_eq!(
                short.verdict(),
                PersistVerdict::EventContractCompliant,
                "{short:?}"
            );
            assert_eq!(short.loads_data_ok, 0);
            assert_eq!(short.loads_ok, 1);

            // Generation / size / digest mismatch checks remain distinct.
            for (bad_gen, bad_size, digest, kind) in [
                (6, 64, full.as_str(), ViolationKind::DataGenerationMismatch),
                (7, 32, full.as_str(), ViolationKind::DataSizeMismatch),
                (
                    7,
                    64,
                    d64("ffffffff").as_str(),
                    ViolationKind::DataDigestMismatch,
                ),
            ] {
                let r = evaluate(
                    &c,
                    &[
                        data_ev(Some("disc-a"), "slot1", &full),
                        PersistEvent::LoadData {
                            media: Some("disc-a".into()),
                            id: "slot1".into(),
                            generation: bad_gen,
                            size: bad_size,
                            digest: digest.into(),
                            success: true,
                        },
                    ],
                );
                assert_eq!(
                    r.violations.iter().map(|v| v.kind).collect::<Vec<_>>(),
                    vec![kind],
                    "bound={bound} requires={requires}: {r:?}"
                );
                assert_eq!(r.verdict(), PersistVerdict::NonCompliant);
                assert_eq!(r.loads_data_ok, 0);
            }
        }
    }

    #[test]
    fn public_report_anonymizes_identifiers() {
        let seq = vec![
            PersistEvent::DiscSwap {
                media: "SecretDisc-XYZ".into(),
            },
            save_data(Some("SecretDisc-XYZ"), 1, 8, "d1111111"),
            load_data(Some("SecretDisc-XYZ"), 1, 8, "WRONG"),
        ];
        let r = evaluate(&PersistContract::default(), &seq);
        let pub_text = serde_json::to_string(&r.to_public_json()).unwrap();
        assert!(!pub_text.contains("SecretDisc"), "leaked: {pub_text}");
        assert!(!pub_text.contains("disc:SecretDisc"), "leaked: {pub_text}");
        assert!(!pub_text.contains("final_media"));
        // different media hash differently (collision sanity)
        let seq2 = vec![PersistEvent::DiscSwap {
            media: "OtherDisc".into(),
        }];
        let r2 = evaluate(&PersistContract::default(), &seq2);
        assert!(r2.to_public_json().get("final_media").is_none());
    }

    #[test]
    fn context_only_compliant_sequence_is_evidence_not_data_verified() {
        // R6-02: context operations are evidence; they must not yield
        // DATA_VERIFIED and must not remain INSUFFICIENT_EVIDENCE.
        let r = evaluate(
            &PersistContract::default(),
            &[ctx("resume"), PersistEvent::WarmReset, use_ctx("resume")],
        );
        assert!(r.is_compliant(), "{r:?}");
        assert!(r.has_evidence());
        assert_eq!(r.context_ops_observed, 2);
        assert_eq!(r.verdict(), PersistVerdict::EventContractCompliant);
        assert_eq!(r.loads_data_ok, 0);
    }

    #[test]
    fn reset_and_disc_swap_only_remain_insufficient_evidence() {
        for events in [
            vec![PersistEvent::WarmReset],
            vec![PersistEvent::PowerCycle],
            vec![PersistEvent::ColdBoot],
            vec![PersistEvent::DiscSwap {
                media: "disc-a".into(),
            }],
            vec![
                PersistEvent::DiscSwap {
                    media: "disc-a".into(),
                },
                PersistEvent::WarmReset,
            ],
        ] {
            let r = evaluate(&PersistContract::default(), &events);
            assert!(r.is_compliant(), "{r:?}");
            assert!(!r.has_evidence(), "{r:?}");
            assert_eq!(r.verdict(), PersistVerdict::InsufficientEvidence, "{r:?}");
            assert_eq!(r.context_ops_observed, 0);
        }
    }

    #[test]
    fn context_violations_remain_non_compliant() {
        // R6-02: context evidence must not downgrade violations.
        let r = evaluate(&PersistContract::default(), &[use_ctx("never")]);
        assert_eq!(r.verdict(), PersistVerdict::NonCompliant);
        assert_eq!(r.context_ops_observed, 1);
        let r = evaluate(
            &PersistContract::default(),
            &[ctx("x"), use_ctx("x"), use_ctx("x")],
        );
        assert_eq!(r.verdict(), PersistVerdict::NonCompliant);
        assert_eq!(r.context_ops_observed, 3);
    }

    #[test]
    fn public_report_exposes_context_count_without_ids() {
        let r = evaluate(
            &PersistContract::default(),
            &[
                ctx("secret-ctx"),
                PersistEvent::WarmReset,
                use_ctx("secret-ctx"),
            ],
        );
        let pub_j = r.to_public_json();
        assert_eq!(pub_j["context_ops_observed"], 2);
        let pub_text = serde_json::to_string(&pub_j).unwrap();
        assert!(!pub_text.contains("secret-ctx"), "leaked: {pub_text}");
    }
}
