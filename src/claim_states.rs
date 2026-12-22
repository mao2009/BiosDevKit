//! Neutral, fail-closed per-field ABI claim states.
//!
//! This module deliberately cannot represent `VERIFIED` or any
//! release-eligibility state. Adapter-declared field names are opaque data:
//! the core never interprets them as CPU registers, axes, or slot tables.
//!
//! `ClaimState::Observed` is a plain value: only [`adjudicate_claim`] checks
//! the evidence behind it. Consumers must treat a state that did not come from
//! the adjudicator as unadjudicated data, never as a verified claim.

/// Per-field claim state. `VERIFIED` and release eligibility are deliberately
/// absent and cannot be constructed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimState {
    NotMeasured,
    SourceClaim,
    StaticClaim,
    Hypothesis,
    Observed,
    Blocked,
}

impl ClaimState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotMeasured => "NOT_MEASURED",
            Self::SourceClaim => "SOURCE_CLAIM",
            Self::StaticClaim => "STATIC_CLAIM",
            Self::Hypothesis => "HYPOTHESIS",
            Self::Observed => "OBSERVED",
            Self::Blocked => "BLOCKED",
        }
    }
}

/// What kind of evidence backs a claim. Source/static evidence is never
/// execution evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceKind {
    None,
    Source,
    Static,
    Execution,
}

/// Trust level attached to a recorded execution. `None` means no trust was
/// recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TrustLevel {
    None,
    Declared,
    FormatOnly,
    HashResolved,
    ProducerAuthenticated,
}

/// Stable refusal reasons returned by the adjudicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalReason {
    SourceCannotPromoteToExecution,
    MissingRecordedExecution,
    MissingTrustLevel,
    MissingEvidence,
    MissingReason,
    ForgedEvidence,
    SelfDeclaredApproval,
    StaticOnlyObservation,
    DevPassTreatedAsAbiPass,
    CrossAxisPromotion,
}

impl RefusalReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::SourceCannotPromoteToExecution => "SOURCE_CANNOT_PROMOTE_TO_EXECUTION",
            Self::MissingRecordedExecution => "MISSING_RECORDED_EXECUTION",
            Self::MissingTrustLevel => "MISSING_TRUST_LEVEL",
            Self::MissingEvidence => "MISSING_EVIDENCE",
            Self::MissingReason => "MISSING_REASON",
            Self::ForgedEvidence => "FORGED_EVIDENCE",
            Self::SelfDeclaredApproval => "SELF_DECLARED_APPROVAL",
            Self::StaticOnlyObservation => "STATIC_ONLY_OBSERVATION",
            Self::DevPassTreatedAsAbiPass => "DEV_PASS_TREATED_AS_ABI_PASS",
            Self::CrossAxisPromotion => "CROSS_AXIS_PROMOTION",
        }
    }
}

impl std::fmt::Display for RefusalReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

/// A proposed per-field claim. Field names are opaque data.
#[derive(Debug, Clone)]
pub struct Claim {
    pub field: String,
    pub requested: ClaimState,
    pub evidence_kind: EvidenceKind,
    pub recorded_execution: bool,
    pub trust_level: TrustLevel,
    pub evidence_present: bool,
    pub reason: Option<String>,
    pub self_declared_approval: bool,
    pub forged_evidence: bool,
    pub static_only: bool,
    pub dev_pass: bool,
    pub abi_pass: bool,
    pub cross_axis: bool,
}

/// Fail-closed adjudication of a proposed claim.
pub fn adjudicate_claim(claim: &Claim) -> Result<ClaimState, RefusalReason> {
    match claim.requested {
        ClaimState::Observed => {
            // Execution state: never from source/static evidence.
            if claim.evidence_kind != EvidenceKind::Execution {
                return Err(RefusalReason::SourceCannotPromoteToExecution);
            }
            if claim.static_only {
                return Err(RefusalReason::StaticOnlyObservation);
            }
            if claim.forged_evidence {
                return Err(RefusalReason::ForgedEvidence);
            }
            if claim.self_declared_approval {
                return Err(RefusalReason::SelfDeclaredApproval);
            }
            if claim.dev_pass && claim.abi_pass {
                return Err(RefusalReason::DevPassTreatedAsAbiPass);
            }
            if claim.cross_axis {
                return Err(RefusalReason::CrossAxisPromotion);
            }
            if !claim.recorded_execution {
                return Err(RefusalReason::MissingRecordedExecution);
            }
            if claim.trust_level == TrustLevel::None {
                return Err(RefusalReason::MissingTrustLevel);
            }
            if !claim.evidence_present {
                return Err(RefusalReason::MissingEvidence);
            }
            if claim.reason.as_ref().is_none_or(|r| r.trim().is_empty()) {
                return Err(RefusalReason::MissingReason);
            }
            Ok(ClaimState::Observed)
        }
        ClaimState::Blocked => {
            if claim.reason.as_ref().is_none_or(|r| r.trim().is_empty()) {
                return Err(RefusalReason::MissingReason);
            }
            Ok(ClaimState::Blocked)
        }
        ClaimState::NotMeasured
        | ClaimState::SourceClaim
        | ClaimState::StaticClaim
        | ClaimState::Hypothesis => Ok(claim.requested),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_observed() -> Claim {
        Claim {
            field: "opaque_field".into(),
            requested: ClaimState::Observed,
            evidence_kind: EvidenceKind::Execution,
            recorded_execution: true,
            trust_level: TrustLevel::HashResolved,
            evidence_present: true,
            reason: Some("recorded run".into()),
            self_declared_approval: false,
            forged_evidence: false,
            static_only: false,
            dev_pass: false,
            abi_pass: false,
            cross_axis: false,
        }
    }

    #[test]
    fn verified_is_unrepresentable() {
        // Exhaustive match without a wildcard: adding a `Verified`-like variant
        // breaks compilation here instead of passing silently.
        fn describe(state: ClaimState) -> &'static str {
            match state {
                ClaimState::NotMeasured
                | ClaimState::SourceClaim
                | ClaimState::StaticClaim
                | ClaimState::Hypothesis
                | ClaimState::Observed
                | ClaimState::Blocked => state.as_str(),
            }
        }
        assert_eq!(describe(ClaimState::Observed), "OBSERVED");
    }

    #[test]
    fn neutral_states_are_returned_unchanged() {
        for state in [
            ClaimState::NotMeasured,
            ClaimState::SourceClaim,
            ClaimState::StaticClaim,
            ClaimState::Hypothesis,
        ] {
            let c = Claim {
                requested: state,
                ..base_observed()
            };
            assert_eq!(adjudicate_claim(&c).unwrap(), state);
        }
    }

    #[test]
    fn valid_observed_claim_is_allowed() {
        assert_eq!(
            adjudicate_claim(&base_observed()).unwrap(),
            ClaimState::Observed
        );
    }

    #[test]
    fn forged_evidence_fails_closed() {
        let mut c = base_observed();
        c.forged_evidence = true;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::ForgedEvidence
        );
    }

    #[test]
    fn self_declared_approval_fails_closed() {
        let mut c = base_observed();
        c.self_declared_approval = true;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::SelfDeclaredApproval
        );
    }

    #[test]
    fn static_only_observation_fails_closed() {
        let mut c = base_observed();
        c.static_only = true;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::StaticOnlyObservation
        );
    }

    #[test]
    fn source_evidence_cannot_promote_to_observed() {
        let mut c = base_observed();
        c.evidence_kind = EvidenceKind::Source;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::SourceCannotPromoteToExecution
        );
    }

    #[test]
    fn static_evidence_cannot_promote_to_observed() {
        let mut c = base_observed();
        c.evidence_kind = EvidenceKind::Static;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::SourceCannotPromoteToExecution
        );
    }

    #[test]
    fn dev_pass_as_abi_pass_fails_closed() {
        // Each property alone is not a promotion.
        let mut c = base_observed();
        c.dev_pass = true;
        assert_eq!(adjudicate_claim(&c).unwrap(), ClaimState::Observed);
        let mut c = base_observed();
        c.abi_pass = true;
        assert_eq!(adjudicate_claim(&c).unwrap(), ClaimState::Observed);
        // Only DEV PASS standing in for ABI PASS is forbidden.
        let mut c = base_observed();
        c.dev_pass = true;
        c.abi_pass = true;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::DevPassTreatedAsAbiPass
        );
    }

    #[test]
    fn cross_axis_promotion_fails_closed() {
        let mut c = base_observed();
        c.cross_axis = true;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::CrossAxisPromotion
        );
    }

    #[test]
    fn missing_execution_fails_closed() {
        let mut c = base_observed();
        c.recorded_execution = false;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::MissingRecordedExecution
        );
    }

    #[test]
    fn missing_trust_level_fails_closed() {
        let mut c = base_observed();
        c.trust_level = TrustLevel::None;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::MissingTrustLevel
        );
    }

    #[test]
    fn missing_evidence_fails_closed() {
        let mut c = base_observed();
        c.evidence_present = false;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::MissingEvidence
        );
    }

    #[test]
    fn missing_reason_fails_closed() {
        let mut c = base_observed();
        c.reason = None;
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::MissingReason
        );
        let mut c = base_observed();
        c.reason = Some("   ".into());
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::MissingReason
        );
    }

    #[test]
    fn blocked_with_reason_is_allowed() {
        let c = Claim {
            requested: ClaimState::Blocked,
            reason: Some("waiting on hardware".into()),
            ..base_observed()
        };
        assert_eq!(adjudicate_claim(&c).unwrap(), ClaimState::Blocked);
    }

    #[test]
    fn blocked_requires_reason() {
        let c = Claim {
            field: "f".into(),
            requested: ClaimState::Blocked,
            evidence_kind: EvidenceKind::None,
            recorded_execution: false,
            trust_level: TrustLevel::None,
            evidence_present: false,
            reason: None,
            self_declared_approval: false,
            forged_evidence: false,
            static_only: false,
            dev_pass: false,
            abi_pass: false,
            cross_axis: false,
        };
        assert_eq!(
            adjudicate_claim(&c).unwrap_err(),
            RefusalReason::MissingReason
        );
    }

    #[test]
    fn refusal_codes_are_stable() {
        assert_eq!(RefusalReason::ForgedEvidence.code(), "FORGED_EVIDENCE");
    }
}
