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
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub index: usize,
    pub kind: ViolationKind,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistenceReport {
    pub violations: Vec<Violation>,
    pub saves_observed: usize,
    pub loads_ok: usize,
    pub final_media: Option<String>,
}

impl PersistenceReport {
    /// Compliant means no violations; it does *not* by itself prove
    /// evidence exists (see `has_evidence`).
    pub fn is_compliant(&self) -> bool {
        self.violations.is_empty()
    }
    pub fn has_evidence(&self) -> bool {
        self.saves_observed > 0 || self.loads_ok > 0
    }
    pub fn to_json(&self) -> Value {
        json!({
            "schema": "biosdevkit-persistence-v1",
            "compliant": self.is_compliant(),
            "has_evidence": self.has_evidence(),
            "saves_observed": self.saves_observed,
            "loads_ok": self.loads_ok,
            "final_media": self.final_media,
            "violations": self.violations.iter().map(|v| json!({
                "index": v.index, "kind": v.kind.as_str(), "detail": v.detail,
            })).collect::<Vec<_>>(),
        })
    }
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
                let key = media_key(media);
                if saves.contains(&key) {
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
            PersistEvent::DiscSwap { media } => {
                current_media = Some(media.clone());
            }
            PersistEvent::ContextSet { id } => {
                lost.remove(id);
                consumed_ids.remove(id);
                contexts.insert(id.clone());
            }
            PersistEvent::ContextConsumed { id } => {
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
                contexts.clear();
            }
        }
    }
    PersistenceReport {
        violations,
        saves_observed,
        loads_ok,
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
    }
}
