//! WP-9.1 Hard Acceptance Gate — Multi-corner (TT/SS/FF, -40..125 C) and
//! tolerance device vault Rust oracle.

use ep_circuit::{
    bsim_mosfet_current, bsim_operating_point, bsim_operating_point_at_condition, bsim_profile,
    sample_device_perturbation, sample_passive_multiplier, sample_supply_multiplier,
    terminal_charges_at_condition, verify_multicorner_anchor, BsimError, BsimModelId,
    OperatingCondition, PassiveToleranceClass, ProcessCorner, SupplyRippleClass,
};
use ep_core::reference::{load_verified_multicorner_vault, verify_manifest_bytes};
use std::path::Path;

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("repo root")
        .to_path_buf()
}

#[test]
fn multicorner_vault_is_sha256_verified_and_anchored() {
    let lib_dir = repo_root().join("data").join("reference-library");
    let vault = load_verified_multicorner_vault(&lib_dir)
        .expect("reference library manifest must verify byte-exactly");
    let json02 =
        std::fs::read_to_string(lib_dir.join("02_semiconductor_pdk_silicon.json")).unwrap();
    let anchored = verify_multicorner_anchor(&json02)
        .expect("crate multi-corner constants must match sealed 02 vault");
    assert_eq!(vault, anchored);
    assert!(!vault.asap7.characterized);
    assert_eq!(vault.asap7.refusal_code, "INSUFFICIENT_MODEL_DATA");
}

#[test]
fn tampered_vault_bytes_are_refused_fail_closed() {
    let lib_dir = repo_root().join("data").join("reference-library");
    let manifest_json = std::fs::read_to_string(lib_dir.join("MANIFEST.json")).unwrap();
    let err = verify_manifest_bytes(&manifest_json, &|name| {
        let mut bytes = std::fs::read(lib_dir.join(name)).ok()?;
        if name == "02_semiconductor_pdk_silicon.json" {
            bytes.push(b' ');
        }
        Some(bytes)
    })
    .unwrap_err();
    assert_eq!(err.file, "02_semiconductor_pdk_silicon.json");
    assert!(
        err.reason.contains("mismatch"),
        "expected size/sha256 mismatch, got: {}",
        err.reason
    );
}

#[test]
fn corner_monotonicity_ff_gt_tt_gt_ss_across_temperature_envelope() {
    let cases = [
        (BsimModelId::Sky130aNfet01v8, 1.26, 0.15, 1.8, 1.8, 0.0),
        (BsimModelId::Sky130aPfet01v8, 1.26, 0.15, 0.0, 0.0, 1.8),
        (BsimModelId::FreePdk45Nfet, 0.1, 0.05, 1.0, 1.0, 0.0),
        (BsimModelId::FreePdk45Pfet, 0.1, 0.05, 0.0, 0.0, 1.0),
    ];
    for (id, w, l, vg, vd, vs) in cases {
        let p = bsim_profile(id);
        for temp_c in [-40.0, 0.0, 30.0, 85.0, 125.0] {
            let op_ss = bsim_operating_point_at_condition(
                p,
                vg,
                vd,
                vs,
                w,
                l,
                &OperatingCondition::at(ProcessCorner::Ss, temp_c),
            )
            .expect("SS op");
            let op_tt = bsim_operating_point_at_condition(
                p,
                vg,
                vd,
                vs,
                w,
                l,
                &OperatingCondition::at(ProcessCorner::Tt, temp_c),
            )
            .expect("TT op");
            let op_ff = bsim_operating_point_at_condition(
                p,
                vg,
                vd,
                vs,
                w,
                l,
                &OperatingCondition::at(ProcessCorner::Ff, temp_c),
            )
            .expect("FF op");

            assert!(
                op_ff.i > op_tt.i && op_tt.i > op_ss.i && op_ss.i > 0.0,
                "{:?} @ {temp_c} C failed FF > TT > SS: ff={}, tt={}, ss={}",
                id,
                op_ff.i,
                op_tt.i,
                op_ss.i
            );
            assert!(op_ff.gm > 0.0 && op_tt.gm > 0.0 && op_ss.gm > 0.0);
        }
    }
}

#[test]
fn temperature_drift_matches_strong_inversion_and_subthreshold_physics() {
    let p = bsim_profile(BsimModelId::Sky130aNfet01v8);

    // Strong inversion (Vgs = 1.8 V, Vds = 1.8 V): phonon scattering reduces Id at higher T.
    let id_cold = bsim_operating_point_at_condition(
        p,
        1.8,
        1.8,
        0.0,
        1.26,
        0.15,
        &OperatingCondition::at(ProcessCorner::Tt, -40.0),
    )
    .unwrap()
    .i;
    let id_nom = bsim_operating_point_at_condition(
        p,
        1.8,
        1.8,
        0.0,
        1.26,
        0.15,
        &OperatingCondition::at(ProcessCorner::Tt, 30.0),
    )
    .unwrap()
    .i;
    let id_hot = bsim_operating_point_at_condition(
        p,
        1.8,
        1.8,
        0.0,
        1.26,
        0.15,
        &OperatingCondition::at(ProcessCorner::Tt, 125.0),
    )
    .unwrap()
    .i;
    assert!(
        id_cold > id_nom && id_nom > id_hot,
        "strong-inversion drift must be cold > nom > hot: {id_cold} > {id_nom} > {id_hot}"
    );

    // Subthreshold leakage (Vgs = 0.25 V, Vds = 1.8 V): lower Vth raises Id at higher T.
    let leak_cold = bsim_operating_point_at_condition(
        p,
        0.25,
        1.8,
        0.0,
        1.26,
        0.15,
        &OperatingCondition::at(ProcessCorner::Tt, -40.0),
    )
    .unwrap()
    .i;
    let leak_nom = bsim_operating_point_at_condition(
        p,
        0.25,
        1.8,
        0.0,
        1.26,
        0.15,
        &OperatingCondition::at(ProcessCorner::Tt, 30.0),
    )
    .unwrap()
    .i;
    let leak_hot = bsim_operating_point_at_condition(
        p,
        0.25,
        1.8,
        0.0,
        1.26,
        0.15,
        &OperatingCondition::at(ProcessCorner::Tt, 125.0),
    )
    .unwrap()
    .i;
    assert!(
        leak_hot > leak_nom && leak_nom > leak_cold,
        "subthreshold leakage must increase with T: hot={leak_hot} > nom={leak_nom} > cold={leak_cold}"
    );
}

#[test]
fn nominal_tt_at_tnom_is_bit_identical_to_wp22_baseline() {
    for (id, w, l, vg, vd, vs) in [
        (BsimModelId::Sky130aNfet01v8, 1.26, 0.15, 1.2, 1.5, 0.0),
        (BsimModelId::Sky130aPfet01v8, 1.26, 0.15, 0.4, 0.2, 1.8),
        (BsimModelId::FreePdk45Nfet, 0.1, 0.05, 0.8, 0.9, 0.0),
    ] {
        let p = bsim_profile(id);
        let base = bsim_operating_point(p, vg, vd, vs, w, l).unwrap();
        let mc = bsim_operating_point_at_condition(
            p,
            vg,
            vd,
            vs,
            w,
            l,
            &OperatingCondition::nominal_for(id),
        )
        .unwrap();
        assert_eq!(base.i.to_bits(), mc.i.to_bits());
        assert_eq!(base.gm.to_bits(), mc.gm.to_bits());
        assert_eq!(base.gds.to_bits(), mc.gds.to_bits());
        assert_eq!(
            bsim_mosfet_current(p, vg, vd, vs, w, l).unwrap().to_bits(),
            mc.i.to_bits()
        );
    }
}

#[test]
fn charge_conservation_holds_across_all_corners_and_temperatures() {
    let p = bsim_profile(BsimModelId::Sky130aNfet01v8);
    for corner in [ProcessCorner::Ss, ProcessCorner::Tt, ProcessCorner::Ff] {
        for temp_c in [-40.0, 30.0, 125.0] {
            let (qg, qd, qs) = terminal_charges_at_condition(
                p,
                1.4,
                1.2,
                1.26,
                0.15,
                &OperatingCondition::at(corner, temp_c),
            )
            .unwrap();
            assert!(
                (qg + qd + qs).abs() < 1e-26,
                "charge conservation violated at {corner}/{temp_c} C: sum={}",
                qg + qd + qs
            );
        }
    }
}

#[test]
fn seeded_perturbations_and_passive_tolerances_are_deterministic_and_bounded() {
    let p = bsim_profile(BsimModelId::Sky130aNfet01v8);
    let pert_a = sample_device_perturbation(BsimModelId::Sky130aNfet01v8, 2026).unwrap();
    let pert_b = sample_device_perturbation(BsimModelId::Sky130aNfet01v8, 2026).unwrap();
    let pert_c = sample_device_perturbation(BsimModelId::Sky130aNfet01v8, 2027).unwrap();
    assert_eq!(pert_a, pert_b, "identical seed must be bit-identical");
    assert_ne!(
        pert_a, pert_c,
        "distinct seeds must produce distinct samples"
    );

    let op_a = bsim_operating_point_at_condition(
        p,
        1.5,
        1.5,
        0.0,
        1.26,
        0.15,
        &OperatingCondition::at(ProcessCorner::Tt, 30.0).with_perturbation(pert_a),
    )
    .unwrap();
    let op_b = bsim_operating_point_at_condition(
        p,
        1.5,
        1.5,
        0.0,
        1.26,
        0.15,
        &OperatingCondition::at(ProcessCorner::Tt, 30.0).with_perturbation(pert_b),
    )
    .unwrap();
    assert_eq!(op_a.i.to_bits(), op_b.i.to_bits());

    for tol in [
        PassiveToleranceClass::Pct1,
        PassiveToleranceClass::Pct5,
        PassiveToleranceClass::Pct10,
    ] {
        let m1 = sample_passive_multiplier(tol, 99);
        let m2 = sample_passive_multiplier(tol, 99);
        assert_eq!(m1.to_bits(), m2.to_bits());
        assert!((m1 - 1.0).abs() <= tol.rel_3sigma() + 1e-12);
    }

    for ripple in [SupplyRippleClass::Pct5, SupplyRippleClass::Pct10] {
        let s1 = sample_supply_multiplier(ripple, 42);
        let s2 = sample_supply_multiplier(ripple, 42);
        assert_eq!(s1.to_bits(), s2.to_bits());
        assert!((s1 - 1.0).abs() <= ripple.rel_3sigma() + 1e-12);
    }
}

#[test]
fn out_of_envelope_and_uncharacterized_devices_fail_closed() {
    let sky = bsim_profile(BsimModelId::Sky130aNfet01v8);

    // Cold/hot out-of-envelope temperature refusals.
    for bad_t in [-55.0, 150.0, f64::NAN] {
        let err = bsim_operating_point_at_condition(
            sky,
            1.2,
            1.2,
            0.0,
            1.26,
            0.15,
            &OperatingCondition::at(ProcessCorner::Tt, bad_t),
        )
        .unwrap_err();
        match err {
            BsimError::OutOfEnvelope(msg) => assert!(
                msg.contains("INSUFFICIENT_MODEL_DATA"),
                "expected INSUFFICIENT_MODEL_DATA, got: {msg}"
            ),
            other => panic!("expected OutOfEnvelope, got: {other:?}"),
        }
    }

    // Over-voltage (> 1.95 V SKY130 core envelope) refusal.
    let v_err = bsim_operating_point_at_condition(
        sky,
        2.10,
        1.8,
        0.0,
        1.26,
        0.15,
        &OperatingCondition::at(ProcessCorner::Tt, 30.0),
    )
    .unwrap_err();
    match v_err {
        BsimError::OutOfEnvelope(msg) => assert!(msg.contains("INSUFFICIENT_MODEL_DATA")),
        other => panic!("expected OutOfEnvelope, got: {other:?}"),
    }

    // Uncharacterized ASAP7 refusal.
    let asap = bsim_profile(BsimModelId::Asap7NfetRvt);
    let a_err = bsim_operating_point_at_condition(
        asap,
        0.6,
        0.6,
        0.0,
        0.1,
        0.021,
        &OperatingCondition::at(ProcessCorner::Tt, 27.0),
    )
    .unwrap_err();
    match a_err {
        BsimError::NotCharacterized(msg) => assert!(msg.contains("INSUFFICIENT_MODEL_DATA")),
        other => panic!("expected NotCharacterized, got: {other:?}"),
    }
}
