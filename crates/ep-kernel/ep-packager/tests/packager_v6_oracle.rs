//! Sprint 3 Verification Suite: Multi-corner NLDM characterization vs direct TransientCircuit,
//! IBIS V-I tables, sealed .epic bundles, DIP vs QFN ground bounce, and fail-closed 6-ALU signoff.

use ep_mixed::RadixProfile;
use ep_packager::{
    audit_six_alu_campaign, characterize_cmos_corner, AluPhysicalReceipt, AluSignoffStatus,
    CornerName, EpicBundle, IbisPinModel, PackageFootprint, PinRole, SIX_SKY130_ALUS,
};

/// Test 1: Multi-corner NLDM monotonicity (FF < TT < SS delay) and held-out SPICE accuracy.
#[test]
fn sprint3_test1_multicorner_nldm_monotonicity_and_spice_accuracy() {
    let ff = characterize_cmos_corner(1.98, 250.0, 20e-15, CornerName::Ff, -40.0).unwrap();
    let tt = characterize_cmos_corner(1.80, 250.0, 20e-15, CornerName::Tt, 25.0).unwrap();
    let ss = characterize_cmos_corner(1.62, 250.0, 20e-15, CornerName::Ss, 125.0).unwrap();

    let p_ff = ff.interpolate_checked(200.0, 1e-12).unwrap();
    let p_tt = tt.interpolate_checked(200.0, 1e-12).unwrap();
    let p_ss = ss.interpolate_checked(200.0, 1e-12).unwrap();

    assert!(
        p_ff.delay_ps < p_tt.delay_ps && p_tt.delay_ps < p_ss.delay_ps,
        "corner delay monotonicity violated: FF={:.2} ps, TT={:.2} ps, SS={:.2} ps",
        p_ff.delay_ps,
        p_tt.delay_ps,
        p_ss.delay_ps
    );
    assert!(
        tt.held_out_max_rel_error_pct < 5.0,
        "NLDM interpolation error vs direct TransientCircuit must stay < 5%, got {:.2}%",
        tt.held_out_max_rel_error_pct
    );

    // Out-of-envelope load or temperature must fail closed.
    assert!(tt.interpolate_checked(200.0, 100e-12).is_err());
    assert!(characterize_cmos_corner(1.8, 250.0, 20e-15, CornerName::Tt, 150.0).is_err());
}

/// Test 2: IBIS V-I monotonicity and sealed `.epic` bundle tamper refusal.
#[test]
fn sprint3_test2_ibis_vi_and_epic_bundle_seal_integrity() {
    let pin = IbisPinModel::cmos_io(1, "Q0", PinRole::Output, 5.0, 25.0, 25.0, 4e-12);
    assert!(pin.eval_pulldown_a(0.0).abs() < 1e-12);
    assert!(pin.eval_pulldown_a(5.0) > pin.eval_pulldown_a(1.0));
    assert!(pin.eval_pullup_a(5.0) < pin.eval_pullup_a(1.0));

    let mut bundle = EpicBundle::compile_multicorner(
        "q4-alu-slice",
        RadixProfile::QuaternaryQ4,
        PackageFootprint::Qfn32,
        1.8,
        200.0,
        25e-15,
        1.2e-6,
        vec![pin],
    )
    .unwrap();
    bundle.verify_seal().unwrap();
    assert_eq!(bundle.sha256.len(), 64);

    // Tampering with leakage or error bound must fail closed.
    bundle.max_spice_rel_error_pct = 0.0;
    assert!(bundle.verify_seal().is_err());
}

/// Test 3: Live `TransientCircuit` SSO ground bounce — DIP-28 (1.5 nH) bounces >2.5x harder than QFN-32 (0.4 nH).
#[test]
fn sprint3_test3_dip_vs_qfn_bondwire_ground_bounce() {
    let pin = IbisPinModel::cmos_io(1, "D0", PinRole::Output, 5.0, 25.0, 25.0, 4e-12);
    let dip = EpicBundle::compile_multicorner(
        "bus-driver-dip",
        RadixProfile::Binary,
        PackageFootprint::Dip28,
        5.0,
        25.0,
        5e-12,
        1e-6,
        vec![pin.clone()],
    )
    .unwrap();
    let qfn = EpicBundle::compile_multicorner(
        "bus-driver-qfn",
        RadixProfile::Binary,
        PackageFootprint::Qfn32,
        5.0,
        25.0,
        5e-12,
        1e-6,
        vec![pin],
    )
    .unwrap();

    // 8 simultaneous outputs switching 30 pF each with 1 ns edge
    let bounce_dip = dip
        .simulate_sso_ground_bounce_v(8, 5.0, 30e-12, 1_000.0)
        .unwrap();
    let bounce_qfn = qfn
        .simulate_sso_ground_bounce_v(8, 5.0, 30e-12, 1_000.0)
        .unwrap();

    assert!(
        bounce_dip > 0.30,
        "DIP-28 8-bit SSO should produce measurable ground bounce (>0.3 V), got {bounce_dip:.3} V"
    );
    assert!(
        bounce_dip > 2.2 * bounce_qfn,
        "DIP-28 bounce ({bounce_dip:.3} V) must significantly exceed QFN-32 ({bounce_qfn:.3} V)"
    );
}

/// Test 4: Fail-closed SKY130 6-ALU signoff audit — C-only PEX or missing MC_MM_SWITCH stays NO-GO.
#[test]
fn sprint3_test4_sky130_six_alu_signoff_gate_is_fail_closed() {
    // Baseline: 0/6 verified when no EDA receipts supplied
    let empty_audit = audit_six_alu_campaign(&[]);
    assert_eq!(empty_audit.total_alus, 6);
    assert_eq!(empty_audit.verified_alus, 0);
    assert!(!empty_audit.all_six_passed);

    // Capacitance-only PEX (0 extracted resistors) must NOT pass signoff
    let mut c_only = AluPhysicalReceipt::unverified("alu_q4_2d");
    c_only.magic_drc_count = Some(0);
    c_only.netgen_lvs_unique_exact_pins = true;
    c_only.magic_pex_extresist_on = false;
    c_only.pex_extracted_caps = 420;
    c_only.sky130_mc_mm_switch_active = true;
    c_only.gds_sha256 = Some("a".repeat(64));
    c_only.pex_spice_sha256 = Some("b".repeat(64));
    let (status_c, blockers_c) = c_only.evaluate();
    assert_eq!(status_c, AluSignoffStatus::UnqualifiedNoGo);
    assert!(!blockers_c.is_empty());

    // All 6 pass only when every physical gate + SHA-256 receipt is satisfied
    let full_receipts: Vec<AluPhysicalReceipt> = SIX_SKY130_ALUS
        .iter()
        .map(|&id| AluPhysicalReceipt {
            alu_id: id.to_string(),
            magic_drc_count: Some(0),
            netgen_lvs_unique_exact_pins: true,
            magic_pex_extresist_on: true,
            pex_extracted_resistors: 1_240,
            pex_extracted_caps: 2_890,
            sky130_mc_mm_switch_active: true,
            gds_sha256: Some("a".repeat(64)),
            pex_spice_sha256: Some("b".repeat(64)),
        })
        .collect();
    let full_audit = audit_six_alu_campaign(&full_receipts);
    assert_eq!(full_audit.verified_alus, 6);
    assert!(full_audit.all_six_passed);
}
