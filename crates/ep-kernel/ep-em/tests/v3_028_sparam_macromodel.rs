//! TODO V3-028 — Multi-Port Full-Wave S/Y/Z Extraction, Touchstone 1.1/2.0,
//! Gustavsen-Semlyen Vector Fitting & Hamiltonian QP Passivity Enforcement Oracles.

use ep_em::fem_maxwell::{
    build_rectangular_box_tet_mesh, extract_boundary_faces, ElementOrder, EmMaterial, C0, C64, MU0,
};
use ep_em::sparam_macromodel::{
    analytic_coupled_line_4port, analytic_microstrip_2port, enforce_passivity_qp,
    export_touchstone_1_1, export_touchstone_2_0, extract_multiport_s_from_fem, max_singular_value,
    parse_touchstone, reciprocity_error_frobenius, s_to_y, s_to_z, vector_fit_admittance,
    verify_macromodel_invariants, y_to_s, z_to_s, FemTe10Port, MultiPortNetwork, TouchstoneFormat,
};
use std::f64::consts::PI;

#[test]
fn v3_028_fem_3d_multiport_s_extraction_and_touchstone_roundtrip() {
    let a = 0.02286;
    let b = 0.01016;
    let length = 0.012;
    let mesh = build_rectangular_box_tet_mesh(6, 1, 5, a, b, length);
    let bdy = extract_boundary_faces(&mesh);

    let mut p1_faces = Vec::new();
    let mut p2_faces = Vec::new();
    let mut pec_faces = Vec::new();
    for (f, c) in bdy {
        if c[2] < 1e-6 {
            p1_faces.push(f);
        } else if (length - c[2]).abs() < 1e-6 {
            p2_faces.push(f);
        } else {
            pec_faces.push(f);
        }
    }

    let freqs = vec![9.0e9, 10.5e9];
    let mut s_list = Vec::new();
    for &freq in &freqs {
        let omega = 2.0 * PI * freq;
        let k0 = omega / C0;
        let beta = (k0 * k0 - (PI / a).powi(2)).sqrt();
        let y_te10 = C64::new(beta / (omega * MU0), 0.0);
        let ports = vec![
            FemTe10Port {
                port_id: 1,
                faces: p1_faces.clone(),
                width_a: a,
                y_port: y_te10,
            },
            FemTe10Port {
                port_id: 2,
                faces: p2_faces.clone(),
                width_a: a,
                y_port: y_te10,
            },
        ];
        let s = extract_multiport_s_from_fem(
            &mesh,
            freq,
            ElementOrder::SecondOrder,
            &pec_faces,
            &ports,
            |_, _, _| EmMaterial::dielectric(1.0, 1.0, 0.01),
        )
        .expect("3D FEM 2-port S-parameter extraction must succeed");

        assert!(
            max_singular_value(&s) <= 1.0 + 1e-10,
            "FEM S must be passive"
        );
        assert!(
            reciprocity_error_frobenius(&s) < 1e-6,
            "FEM S must be reciprocal"
        );

        // Exact S <-> Y <-> Z matrix conversions
        let y = s_to_y(&s, 50.0).unwrap();
        let s_from_y = y_to_s(&y, 50.0).unwrap();
        let z = s_to_z(&s, 50.0).unwrap();
        let s_from_z = z_to_s(&z, 50.0).unwrap();
        for i in 0..2 {
            for j in 0..2 {
                assert!(s[i][j].sub(s_from_y[i][j]).abs() < 1e-12);
                assert!(s[i][j].sub(s_from_z[i][j]).abs() < 1e-12);
            }
        }
        s_list.push(s);
    }

    let net = MultiPortNetwork {
        num_ports: 2,
        z0_ohm: 50.0,
        freqs_hz: freqs,
        s_params: s_list,
    };
    for fmt in [
        TouchstoneFormat::Ri,
        TouchstoneFormat::Ma,
        TouchstoneFormat::Db,
    ] {
        let ts11 = export_touchstone_1_1(&net, fmt);
        let parsed11 = parse_touchstone(&ts11, 2).expect("Touchstone 1.1 parse");
        let ts20 = export_touchstone_2_0(&net, fmt);
        let parsed20 = parse_touchstone(&ts20, 0).expect("Touchstone 2.0 parse");
        assert_eq!(parsed11.num_ports, 2);
        assert_eq!(parsed20.num_ports, 2);
        for fi in 0..net.freqs_hz.len() {
            for i in 0..2 {
                for j in 0..2 {
                    assert!(
                        parsed11.s_params[fi][i][j]
                            .sub(net.s_params[fi][i][j])
                            .abs()
                            < 1e-6
                    );
                    assert!(
                        parsed20.s_params[fi][i][j]
                            .sub(net.s_params[fi][i][j])
                            .abs()
                            < 1e-6
                    );
                }
            }
        }
    }
}

#[test]
fn v3_028_microstrip_2port_vector_fitting_passivity_causality_and_spice() {
    let freqs: Vec<f64> = (0..80).map(|k| 0.5e9 + 9.5e9 * (k as f64) / 79.0).collect();
    let net = analytic_microstrip_2port(&freqs, 50.0, 52.0, 3.2, 0.015, 2.0);

    let mut model = vector_fit_admittance(&net, 14, 8).expect("2-port microstrip VF");
    let (qp_iters, crossings) =
        enforce_passivity_qp(&mut model, &freqs, 2e-5, 25).expect("2-port passivity QP");
    let rep = verify_macromodel_invariants(&model, &net, qp_iters).expect("invariant verify");

    assert_eq!(
        crossings, 0,
        "Hamiltonian must have zero imaginary crossings"
    );
    assert_eq!(rep.hamiltonian_imag_crossings, 0);
    assert!(rep.max_pole_real_part < 0.0, "all poles must lie in LHP");
    assert!(
        rep.max_singular_value_s <= 1.0 + 1e-10,
        "passivity violated: sigma_max(S) = {:.12}",
        rep.max_singular_value_s
    );
    assert!(
        rep.max_reciprocity_error_frob < 1e-6,
        "reciprocity error {:.3e} >= 1e-6",
        rep.max_reciprocity_error_frob
    );
    assert_eq!(rep.max_precursor_impulse, 0.0, "zero pre-cursor for t < 0");
    assert!(
        rep.kramers_kronig_rel_error < 0.02,
        "Kramers-Kronig error {:.4} must be < 2%",
        rep.kramers_kronig_rel_error
    );
    assert!(
        rep.max_inband_s_db_error < 0.5,
        "2-port microstrip in-band error {:.4} dB must be < 0.5 dB",
        rep.max_inband_s_db_error
    );

    let subckt = model.synthesize_spice_subckt("MICROSTRIP_2P");
    assert!(subckt.contains(".SUBCKT MICROSTRIP_2P p1 p2 gnd"));
    assert!(subckt.contains(".ENDS MICROSTRIP_2P"));
}

#[test]
fn v3_028_coupled_line_4port_coupler_vector_fitting_and_passivity() {
    let freqs: Vec<f64> = (0..60).map(|k| 0.5e9 + 5.5e9 * (k as f64) / 59.0).collect();
    let net = analytic_coupled_line_4port(&freqs, 50.0, 69.444, 36.0, 3.0, 0.0144, 1.5);

    // Also verify 4-port Touchstone 2.0 round-trip
    let ts20 = export_touchstone_2_0(&net, TouchstoneFormat::Ri);
    let parsed = parse_touchstone(&ts20, 0).expect("4-port Touchstone 2.0 parse");
    assert_eq!(parsed.num_ports, 4);
    assert!(parsed.s_params[10][2][0].sub(net.s_params[10][2][0]).abs() < 1e-7);

    let mut model = vector_fit_admittance(&net, 10, 6).expect("4-port coupler VF");
    let (qp_iters, crossings) =
        enforce_passivity_qp(&mut model, &freqs, 2e-5, 25).expect("4-port passivity QP");
    let rep = verify_macromodel_invariants(&model, &net, qp_iters).expect("invariant verify");

    assert_eq!(
        crossings, 0,
        "4-port Hamiltonian must have zero imaginary crossings"
    );
    assert_eq!(rep.hamiltonian_imag_crossings, 0);
    assert!(rep.max_pole_real_part < 0.0);
    assert!(
        rep.max_singular_value_s <= 1.0 + 1e-10,
        "4-port passivity violated: sigma_max(S) = {:.12}",
        rep.max_singular_value_s
    );
    assert!(rep.max_reciprocity_error_frob < 1e-6);
    assert_eq!(rep.max_precursor_impulse, 0.0);
    assert!(rep.kramers_kronig_rel_error < 0.02);
    assert!(
        rep.max_inband_s_db_error < 0.5,
        "4-port coupler in-band error {:.4} dB must be < 0.5 dB",
        rep.max_inband_s_db_error
    );
}
