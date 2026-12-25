//! Round-1 feedback integration checks: cross-module contracts using
//! constants taken from the real oss-3do-bios producers (kanji ROM
//! builder glyph geometry, DIPIR warm-resume context semantics).
use biosdevkit::font_rom::{BitOrder, GlyphLayout};
use biosdevkit::milestones::{self, MilestoneDef};
use biosdevkit::persistence::{evaluate, PersistContract, PersistEvent};

#[test]
fn kanji_full_glyph_geometry_matches_oss_builder() {
    // oss-3do-bios tools/kanji-rom-builder: FULL_GLYPH_BYTES = 128 for
    // 16x16 at 4bpp -> 8 bytes/row packed.
    let l = GlyphLayout {
        glyph_width_px: 16,
        glyph_height_px: 16,
        bits_per_pixel: 4,
        bit_order: BitOrder::MsbFirst,
        row_stride_bytes: None,
        glyph_count: 94 * 84,
        base_offset: 0,
    };
    assert_eq!(l.packed_row_bytes(), 8);
    assert_eq!(l.glyph_stride_bytes().unwrap(), 128);
    assert_eq!(l.glyph_offset(1).unwrap(), 128);
}

#[test]
fn warm_resume_context_survives_reset_but_not_power_cycle() {
    // Mirrors the oss-3do DIPIR one-shot warm-resume context contract.
    let c = PersistContract::default();
    let warm = evaluate(
        &c,
        &[
            PersistEvent::ContextSet {
                id: "dipir-resume".into(),
            },
            PersistEvent::WarmReset,
            PersistEvent::ContextConsumed {
                id: "dipir-resume".into(),
            },
        ],
    );
    assert!(warm.is_compliant(), "{warm:?}");
    let cold = evaluate(
        &c,
        &[
            PersistEvent::ContextSet {
                id: "dipir-resume".into(),
            },
            PersistEvent::PowerCycle,
            PersistEvent::ContextConsumed {
                id: "dipir-resume".into(),
            },
        ],
    );
    assert!(!cold.is_compliant());
}

#[test]
fn boot_chain_from_trace_evidence() {
    let defs = vec![
        MilestoneDef::new("reset").requires(&["bios_call"]),
        MilestoneDef::new("handoff")
            .requires(&["bios_return"])
            .after(&["reset"]),
    ];
    let jsonl = "{\"schema_version\":1,\"sequence\":1,\"cpu\":\"arm60\",\"event\":\"bios_call\",\"registers\":{},\"run_id\":\"r\",\"stream_id\":\"s\"}\n\
{\"schema_version\":1,\"sequence\":2,\"cpu\":\"arm60\",\"event\":\"bios_return\",\"registers\":{},\"run_id\":\"r\",\"stream_id\":\"s\"}";
    let events = milestones::parse_trace_events(jsonl).unwrap();
    let results = milestones::evaluate(&defs, &events).unwrap();
    assert!(milestones::is_complete(&results, "handoff"));
    // Without the return event the boot is NOT complete, log or not.
    let short = milestones::evaluate(&defs, &events[..1]).unwrap();
    assert!(!milestones::is_complete(&short, "handoff"));
}

#[test]
fn typed_boot_chain_requires_same_non_empty_run() {
    let defs = vec![
        MilestoneDef::new("reset").requires(&["bios_call"]),
        MilestoneDef::new("handoff")
            .requires(&["bios_return"])
            .after(&["reset"]),
    ];
    let ok = "{\"schema_version\":1,\"sequence\":1,\"cpu\":\"arm60\",\"event\":\"bios_call\",\"registers\":{},\"run_id\":\"r\",\"stream_id\":\"s\"}\n\
{\"schema_version\":1,\"sequence\":2,\"cpu\":\"arm60\",\"event\":\"bios_return\",\"registers\":{},\"run_id\":\"r\",\"stream_id\":\"s\"}";
    let report =
        milestones::evaluate_typed(&defs, &milestones::parse_typed_events(ok).unwrap()).unwrap();
    assert!(report.overall_complete("handoff"));

    // missing terminal event
    let missing_terminal = "{\"schema_version\":1,\"sequence\":1,\"cpu\":\"arm60\",\"event\":\"bios_call\",\"registers\":{},\"run_id\":\"r\",\"stream_id\":\"s\"}";
    let report = milestones::evaluate_typed(
        &defs,
        &milestones::parse_typed_events(missing_terminal).unwrap(),
    )
    .unwrap();
    assert!(!report.overall_complete("handoff"));

    // mixed-run evidence does not satisfy strict completion
    let mixed = "{\"schema_version\":1,\"sequence\":1,\"cpu\":\"arm60\",\"event\":\"bios_call\",\"registers\":{},\"run_id\":\"r1\",\"stream_id\":\"s\"}\n\
{\"schema_version\":1,\"sequence\":2,\"cpu\":\"arm60\",\"event\":\"bios_return\",\"registers\":{},\"run_id\":\"r2\",\"stream_id\":\"s\"}";
    let report =
        milestones::evaluate_typed(&defs, &milestones::parse_typed_events(mixed).unwrap()).unwrap();
    assert!(!report.overall_complete("handoff"));
}
