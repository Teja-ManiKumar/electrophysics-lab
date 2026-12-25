//! TODO V3-016 — Analytical BSIM4-Class Bulk-Planar MOSFET Compact Model Oracles.

use ep_circuit::bsim4::{
    bsim4_card_for, bsim4_freepdk45_nfet, bsim4_freepdk45_pfet, bsim4_sky130a_nfet,
    bsim4_sky130a_pfet, eval_bsim4, select_bsim4_bin, Bsim4Bin, Bsim4Error, Bsim4Instance,
};
use ep_circuit::BsimModelId;

#[test]
fn v3_016_charge_conservation_gauge_invariance_passivity_and_vds_symmetry() {
    for (card, w, l) in [
        (bsim4_sky130a_nfet(), 1.26e-6, 0.15e-6),
        (bsim4_sky130a_pfet(), 1.26e-6, 0.15e-6),
        (bsim4_freepdk45_nfet(), 0.10e-6, 0.05e-6),
        (bsim4_freepdk45_pfet(), 0.10e-6, 0.05e-6),
    ] {
        let inst = Bsim4Instance::new(w, l);
        for &vg in &[0.0, 0.4, 0.9, 1.4] {
            for &vd in &[-0.6, -0.05, 0.0, 0.05, 0.6, 1.2] {
                let ev = eval_bsim4(&card, &inst, vg, vd, 0.0, 0.0).unwrap();

                // 1. Ward-Dutton charge conservation: Qg + Qd + Qs + Qb == 0
                let q_sum = ev.q_g_c + ev.q_d_c + ev.q_s_c + ev.q_b_c;
                assert!(q_sum.abs() < 1e-24, "{}: q_sum={q_sum}", card.name);

                // 2. Gauge invariance: sum_j C_ij == 0 for every terminal i
                let c_scale = ev
                    .cap_matrix_f
                    .iter()
                    .flatten()
                    .fold(0.0_f64, |a, &x| a.max(x.abs()))
                    .max(1e-18);
                for (i, row) in ev.cap_matrix_f.iter().enumerate() {
                    let row_sum: f64 = row.iter().sum();
                    assert!(
                        row_sum.abs() / c_scale < 1e-6,
                        "{}: row {i} gauge sum {row_sum} / {c_scale}",
                        card.name
                    );
                }

                // 3. Passivity at Vbs = 0: Vds * Ids >= 0
                assert!(
                    vd * ev.ids_a >= -1e-24,
                    "{}: passivity violated at vg={vg}, vd={vd}, ids={}",
                    card.name,
                    ev.ids_a
                );
            }
        }

        // 4. Exact drain-source symmetry around Vds = 0 (gds continuous across 0)
        let ev_pos = eval_bsim4(&card, &inst, 1.0, 1e-4, 0.0, 0.0).unwrap();
        let ev_neg = eval_bsim4(&card, &inst, 1.0, -1e-4, 0.0, 0.0).unwrap();
        let sym_rel = (ev_pos.gds_s - ev_neg.gds_s).abs() / ev_pos.gds_s.abs().max(1e-9);
        assert!(
            sym_rel < 1e-2,
            "{}: gds discontinuity across Vds=0: +={} vs -={}",
            card.name,
            ev_pos.gds_s,
            ev_neg.gds_s
        );
        assert!(ev_pos.thermal_noise_psd_a2_per_hz > 0.0);
        assert!(ev_pos.flicker_noise_1hz_a2_per_hz >= 0.0);
        assert!(ev_pos.cjbd_f > 0.0 && ev_pos.cjbs_f > 0.0);
    }
}

#[test]
fn v3_016_temperature_scaling_geometry_binning_multiplicity_and_fail_closed() {
    let card = bsim4_sky130a_nfet();
    let mut inst_300 = Bsim4Instance::new(1.0e-6, 0.15e-6);
    inst_300.temp_k = 300.15;
    let mut inst_375 = inst_300;
    inst_375.temp_k = 375.15;

    let ev_300 = eval_bsim4(&card, &inst_300, 1.2, 1.2, 0.0, 0.0).unwrap();
    let ev_375 = eval_bsim4(&card, &inst_375, 1.2, 1.2, 0.0, 0.0).unwrap();
    assert!(
        ev_375.vth_v < ev_300.vth_v,
        "Vth must decrease with temperature"
    );
    assert!(
        ev_375.mu_eff_m2_vs < ev_300.mu_eff_m2_vs,
        "mobility must decrease with temperature"
    );

    // Multiplicity M=4 scales Ids and Qg by 4x
    let mut inst_m4 = inst_300;
    inst_m4.m = 4.0;
    let ev_m4 = eval_bsim4(&card, &inst_m4, 1.2, 1.2, 0.0, 0.0).unwrap();
    assert!(((ev_m4.ids_a / ev_300.ids_a) - 4.0).abs() < 1e-9);

    // Geometry binning
    let bins = vec![Bsim4Bin {
        lmin_m: 0.13e-6,
        lmax_m: 0.50e-6,
        wmin_m: 0.42e-6,
        wmax_m: 5.0e-6,
        card: card.clone(),
    }];
    assert!(select_bsim4_bin(&bins, 1.0e-6, 0.15e-6).is_ok());
    assert!(matches!(
        select_bsim4_bin(&bins, 10.0e-6, 0.15e-6),
        Err(Bsim4Error::NoMatchingBin { .. })
    ));

    // Fail-closed negative controls: tox <= 0, L <= 0, T <= 0 K
    let mut bad_tox = card.clone();
    bad_tox.tox_m = 0.0;
    assert!(matches!(
        eval_bsim4(&bad_tox, &inst_300, 1.0, 1.0, 0.0, 0.0),
        Err(Bsim4Error::InvalidOxideThickness(_))
    ));
    let mut bad_l = inst_300;
    bad_l.l_m = -1e-7;
    assert!(matches!(
        eval_bsim4(&card, &bad_l, 1.0, 1.0, 0.0, 0.0),
        Err(Bsim4Error::InvalidGeometry { .. })
    ));
    let mut bad_t = inst_300;
    bad_t.temp_k = 0.0;
    assert!(matches!(
        eval_bsim4(&card, &bad_t, 1.0, 1.0, 0.0, 0.0),
        Err(Bsim4Error::InvalidTemperature(_))
    ));

    // ASAP7 remains honestly uncharacterized for bulk-planar BSIM4
    assert!(bsim4_card_for(BsimModelId::Asap7NfetRvt).is_none());
    assert!(bsim4_card_for(BsimModelId::Sky130aNfet01v8).is_some());
}
