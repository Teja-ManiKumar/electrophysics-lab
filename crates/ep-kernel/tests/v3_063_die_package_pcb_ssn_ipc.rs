//! TODO V3-063 Oracle 3 — Full Die -> BGA Package -> 4L PCB SSN Ground-Bounce Collapse,
//! Track 3 `ep-em` Maxwell Capacitance Cross-Check, and Live IPC `packageInterposerCoDesign`.

use ep_em::{build_snapped_axis, extract_maxwell_capacitance_2d, BoundaryKind, Grid2D};
use ep_kernel::dispatch_json;
use ep_packager::{
    extract_interposer_tsv_rdl, extract_package_rlgc, simulate_die_package_pcb_ssn, InterposerSpec,
    PackageGeometrySpec, SsnScenarioConfig,
};
use serde_json::json;

#[test]
fn v3_063_oracle3_die_bga_pcb_ssn_em_parity_and_live_ipc() {
    // Compare 1:1 signal-to-ground ratio vs 8:1 signal-to-ground ratio on BGA package.
    let bga_1_to_1 = PackageGeometrySpec::bga_sample(4, 4, 1, 1, 0.5);
    let bga_8_to_1 = PackageGeometrySpec::bga_sample(4, 4, 8, 1, 0.5);
    let rlgc_high_gnd = extract_package_rlgc(&bga_1_to_1).expect("1:1 BGA RLGC");
    let rlgc_low_gnd = extract_package_rlgc(&bga_8_to_1).expect("8:1 BGA RLGC");

    let cfg = SsnScenarioConfig {
        switching_drivers: 8,
        v_dd_v: 1.8,
        v_il_threshold_v: 0.35 * 1.8, // CMOS receiver V_IL ~ 0.63 V
        edge_ps: 180.0,
        r_driver_ohm: 12.0,
        c_load_per_pin_f: 15e-12,
        pcb_trace_l_h: 2.5e-9,
        pcb_trace_r_ohm: 0.15,
        pcb_trace_c_f: 1.8e-12,
    };

    let ssn_high_gnd =
        simulate_die_package_pcb_ssn(&rlgc_high_gnd, &cfg).expect("SSN high gnd ratio");
    let ssn_low_gnd = simulate_die_package_pcb_ssn(&rlgc_low_gnd, &cfg).expect("SSN low gnd ratio");

    println!(
        "V3-063 O3 SSN: 1:1 L_gnd={:.4}nH bounce={:.3}V margin={:.3}V collapsed={} | 8:1 L_gnd={:.4}nH bounce={:.3}V margin={:.3}V collapsed={}",
        ssn_high_gnd.l_gnd_eff_nh,
        ssn_high_gnd.peak_v_bounce_v,
        ssn_high_gnd.noise_margin_v,
        ssn_high_gnd.noise_margin_collapsed,
        ssn_low_gnd.l_gnd_eff_nh,
        ssn_low_gnd.peak_v_bounce_v,
        ssn_low_gnd.noise_margin_v,
        ssn_low_gnd.noise_margin_collapsed
    );
    assert!(
        ssn_low_gnd.l_gnd_eff_nh > 2.0 * ssn_high_gnd.l_gnd_eff_nh,
        "reducing ground-ball ratio must sharply raise L_gnd_eff"
    );
    assert!(
        ssn_low_gnd.peak_v_bounce_v > 1.8 * ssn_high_gnd.peak_v_bounce_v,
        "8:1 BGA bounce ({:.3} V) must significantly exceed 1:1 BGA ({:.3} V)",
        ssn_low_gnd.peak_v_bounce_v,
        ssn_high_gnd.peak_v_bounce_v
    );
    assert!(
        ssn_low_gnd.noise_margin_v < ssn_high_gnd.noise_margin_v,
        "noise margin must degrade when ground-ball ratio is reduced"
    );
    assert!(
        ssn_low_gnd.noise_margin_collapsed && !ssn_high_gnd.noise_margin_collapsed,
        "expected 8:1 to collapse V_IL noise margin while 1:1 preserves it"
    );

    // Track 3 ep-em mutual capacitance cross-check on homogeneous SiO2 embedded RDL micro-traces.
    let ip = InterposerSpec::standard_si(1.0);
    let ip_rep = extract_interposer_tsv_rdl(&ip, 1.0e9).expect("interposer rep");
    let w = ip.rdl_width_um * 1e-6;
    let s = ip.rdl_spacing_um * 1e-6;
    let t = ip.rdl_thickness_um * 1e-6;
    let h = ip.rdl_ox_height_um * 1e-6;
    let pad_x = 12.0 * (w + s);
    let x1_l = -0.5 * s - w;
    let x1_r = -0.5 * s;
    let x2_l = 0.5 * s;
    let x2_r = 0.5 * s + w;
    let xs = build_snapped_axis(vec![-pad_x, x1_l, x1_r, x2_l, x2_r, pad_x], w * 0.5, 45);
    let ys = build_snapped_axis(vec![0.0, h, h + t, h + t + 10.0 * h], h * 0.4, 35);
    let (nx, ny) = (xs.len(), ys.len());
    let cell_er = vec![ip.ox_eps_r; (nx - 1) * (ny - 1)];
    let mut node_cond = vec![-1i32; nx * ny];
    for (j, &y) in ys.iter().enumerate() {
        for (i, &x) in xs.iter().enumerate() {
            if j == 0 {
                node_cond[j * nx + i] = 0; // ground plane
            } else if y >= h - 1e-12 && y <= h + t + 1e-12 {
                if x >= x1_l - 1e-12 && x <= x1_r + 1e-12 {
                    node_cond[j * nx + i] = 1;
                } else if x >= x2_l - 1e-12 && x <= x2_r + 1e-12 {
                    node_cond[j * nx + i] = 2;
                }
            }
        }
    }
    let grid = Grid2D {
        xs,
        ys,
        cell_er,
        node_cond,
        left_bc: BoundaryKind::NeumannOpen,
        right_bc: BoundaryKind::NeumannOpen,
        bottom_bc: BoundaryKind::DirichletGround,
        top_bc: BoundaryKind::NeumannOpen,
    };
    let em_rep = extract_maxwell_capacitance_2d(&grid).expect("ep-em RDL Maxwell C");
    let em_c11_pf_m = em_rep.cap_matrix_f_per_m[0][0] * 1e12;
    let em_cm_pf_m = (-em_rep.cap_matrix_f_per_m[0][1]) * 1e12;
    let pkg_c11_pf_m = ip_rep.rdl_c_self_f_per_m * 1e12;
    let pkg_cm_pf_m = ip_rep.rdl_c_mutual_f_per_m * 1e12;
    println!(
        "V3-063 O3 ep-em parity: C11 pkg={pkg_c11_pf_m:.2} vs em={em_c11_pf_m:.2} pF/m | Cm pkg={pkg_cm_pf_m:.2} vs em={em_cm_pf_m:.2} pF/m"
    );
    assert!(em_cm_pf_m > 0.0 && pkg_cm_pf_m > 0.0);
    // Analytic conformal/plate RDL capacitance should land in the same physical band as 2D FIT ep-em.
    let c11_ratio = pkg_c11_pf_m / em_c11_pf_m;
    let cm_ratio = pkg_cm_pf_m / em_cm_pf_m;
    assert!(
        (0.80..=1.20).contains(&c11_ratio),
        "RDL self C ratio out of band: {c11_ratio:.3}"
    );
    assert!(
        (0.80..=1.20).contains(&cm_ratio),
        "RDL mutual C ratio out of band: {cm_ratio:.3}"
    );

    // Live IPC nominal + fail-closed.
    let ok_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_063_ok",
        "workspaceId": "pkg",
        "payload": {
            "kind": "packageInterposerCoDesign",
            "style": "bga",
            "signalToGndRatio": 8
        }
    });
    let resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&ok_req.to_string(), "native-rust")).unwrap();
    assert_eq!(resp["admitted"], true, "resp={resp}");
    assert_eq!(resp["data"]["rlgc"]["lSpdVerified"], true, "resp={resp}");
    assert_eq!(resp["data"]["rlgc"]["cSpdVerified"], true, "resp={resp}");

    let bad_req = json!({
        "version": "ep-kernel/live/1",
        "requestId": "v3_063_bad",
        "workspaceId": "pkg",
        "payload": {
            "kind": "packageInterposerCoDesign",
            "style": "unknown_pkg"
        }
    });
    let bad_resp: serde_json::Value =
        serde_json::from_str(&dispatch_json(&bad_req.to_string(), "native-rust")).unwrap();
    assert_eq!(bad_resp["admitted"], false);
}
