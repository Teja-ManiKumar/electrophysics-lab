//! TODO V3-032 — Nonlinear 6-Stage Cryogenic Thermal Balance & Coax Conductivity Oracles.

use ep_thermal::cryo::{
    solve_multistage_cryo_balance, CoaxLinkSpec, CoaxMaterial, CryoStageId, MultiStageCryoConfig,
};

#[test]
fn v3_032_integrated_coax_thermal_conductivity_matches_quadrature_and_material_ordering() {
    // 1. Sub-4K ordering: NbTi (superconducting) < SS304 < CuNi7030 < BeCu
    let i_nbti = CoaxMaterial::NbTi
        .integrated_thermal_conductivity_w_per_m(0.015, 0.100)
        .unwrap();
    let i_ss = CoaxMaterial::StainlessSteel304
        .integrated_thermal_conductivity_w_per_m(0.015, 0.100)
        .unwrap();
    let i_cuni = CoaxMaterial::CuNi7030
        .integrated_thermal_conductivity_w_per_m(0.015, 0.100)
        .unwrap();
    let i_becu = CoaxMaterial::BeCu
        .integrated_thermal_conductivity_w_per_m(0.015, 0.100)
        .unwrap();

    assert!(i_nbti > 0.0 && i_nbti < 0.1 * i_ss);
    assert!(i_ss < i_cuni && i_cuni < i_becu);

    // 2. Exact additivity and Simpson quadrature verification for SS304 (4 K -> 300 K)
    let whole = CoaxMaterial::StainlessSteel304
        .integrated_thermal_conductivity_w_per_m(4.0, 300.0)
        .unwrap();
    let part1 = CoaxMaterial::StainlessSteel304
        .integrated_thermal_conductivity_w_per_m(4.0, 50.0)
        .unwrap();
    let part2 = CoaxMaterial::StainlessSteel304
        .integrated_thermal_conductivity_w_per_m(50.0, 300.0)
        .unwrap();
    assert!((whole - (part1 + part2)).abs() / whole < 1e-12);

    // Numerical midpoint check on [4 K, 50 K]
    let n = 4000usize;
    let dt = (50.0 - 4.0) / (n as f64);
    let mut num = 0.0;
    for k in 0..n {
        let tm = 4.0 + (k as f64 + 0.5) * dt;
        num += CoaxMaterial::StainlessSteel304.thermal_conductivity_w_per_m_k(tm) * dt;
    }
    assert!(
        (part1 - num).abs() / part1 < 1e-4,
        "Closed-form integral {part1:.4} vs numerical {num:.4}"
    );
}

#[test]
fn v3_032_six_stage_nonlinear_balance_hemt_and_fail_closed_mxc_quench() {
    // 1. Nominal 16-qubit Bluefors XLD400 (16 drive lines + 4 NbTi readout lines with 4 mW HEMTs at 4K)
    let cfg = MultiStageCryoConfig::standard_xld400(16, 4, 4.0e-3);
    let rep = solve_multistage_cryo_balance(&cfg).unwrap();

    assert!(
        !rep.mxc_quenched,
        "Nominal 16-drive XLD400 must not quench MXC"
    );
    assert!(!rep.any_stage_quenched);
    assert!(rep.max_balance_residual_w < 1e-9);
    // 4 K plate carries 4 * 4 mW = 16 mW active HEMT dissipation + passive coax load
    assert!(rep.plates[CryoStageId::Pt2_4K.index()].active_load_w >= 0.016 - 1e-12);
    assert!(rep.plates[CryoStageId::Pt2_4K.index()].passive_coax_inflow_w > 0.01);
    // MXC stays regulated at 15 mK
    assert!(
        (rep.plates[CryoStageId::MixingChamber15mK.index()].equilibrium_temp_k - 0.015).abs()
            < 1e-9
    );

    // 2. Replacing NbTi readout lines with BeCu dramatically raises 15 mK passive heat load
    let mut cfg_becu = cfg.clone();
    for link in &mut cfg_becu.coax_links {
        if link.material == CoaxMaterial::NbTi {
            link.material = CoaxMaterial::BeCu;
        }
    }
    let rep_becu = solve_multistage_cryo_balance(&cfg_becu).unwrap();
    assert!(rep_becu.plates[5].passive_coax_inflow_w > 2.0 * rep.plates[5].passive_coax_inflow_w);

    // 3. Fail-closed MXC quench whenever total 15 mK load strictly exceeds 12 mW Q_cool(15 mK)
    let mut cfg_quench = cfg.clone();
    cfg_quench.plates[5].active_load_w = 0.015; // 15 mW > 12 mW MXC cooling capacity
    let rep_quench = solve_multistage_cryo_balance(&cfg_quench).unwrap();
    assert!(rep_quench.mxc_quenched);
    assert!(rep_quench.any_stage_quenched);
    // Equilibrium MXC temperature must climb above 15 mK along the quadratic dilution curve
    assert!(rep_quench.plates[5].equilibrium_temp_k > 0.035);

    // 4. Fail-closed validation on invalid link ordering (cold -> hot rejected)
    let mut bad_cfg = cfg;
    bad_cfg.coax_links.push(CoaxLinkSpec {
        upper_stage: CryoStageId::MixingChamber15mK,
        lower_stage: CryoStageId::Pt2_4K,
        material: CoaxMaterial::StainlessSteel304,
        conductor_area_m2: 1e-6,
        length_m: 0.2,
        line_count: 1,
    });
    assert!(solve_multistage_cryo_balance(&bad_cfg).is_err());
}
