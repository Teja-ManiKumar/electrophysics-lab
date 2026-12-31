//! TODO V3-087 — Full FMI 2.0 & FMI 3.0 Co-Simulation + Model Exchange Oracles.

use ep_kernel::fmi3::{
    build_electrical_fmu3_md, build_motor_3fmu_links, export_fmi3_xml, parse_fmi3_xml,
    run_coupled_3fmu_vs_monolithic_dae, seal_fmi3_bundle, verify_fmi3_bundle, CoupledFmiMaster,
    Fmi3CouplingScheme, Fmi3Instance, Fmi3InterfaceMode, Fmi3MasterConfig, Fmi3State,
    MotorCoupledParams, MotorDomainFmu3, VR_ELEC_CLOCK, VR_ELEC_I_OUT, VR_ELEC_OVERCURRENT,
    VR_ELEC_R0_PARAM, VR_ELEC_TICK_COUNT, VR_TH_T_OUT,
};
use ep_kernel::fmi_cosim::{acausal_spec_for_fmi_preset, Fmi2AcausalSlave, Fmi2SlaveState};
use ep_kernel::{dispatch_json, KERNEL_PROTOCOL_VERSION};
use serde_json::{json, Value};
use std::process::Command;

#[test]
fn v3_087_oracle1_coupled_3fmu_stiff_loop_matches_monolithic_dae_under_1e5() {
    let cmp = run_coupled_3fmu_vs_monolithic_dae().expect("coupled 3-FMU comparison");
    eprintln!(
        "[V3-087 O1] implicit_max_err={:.3e} (i={:.3e}, T={:.3e}, omega={:.3e}) \
         steps={} rejected={} rollbacks={} newton={} dir_derivs={} res={:.3e} \
         | jacobi_err={:.3e} (final_i={:.3e}) gs_err={:.3e} dae_steps={} dae_res={:.3e}",
        cmp.implicit_max_err_overall,
        cmp.implicit_max_rel_or_abs_err_i,
        cmp.implicit_max_rel_or_abs_err_t,
        cmp.implicit_max_rel_or_abs_err_omega,
        cmp.implicit_report.steps_accepted,
        cmp.implicit_report.steps_rejected,
        cmp.implicit_report.rollbacks,
        cmp.implicit_report.newton_iterations,
        cmp.implicit_report.directional_derivative_evals,
        cmp.implicit_report.max_interface_residual,
        cmp.jacobi_max_err_vs_dae,
        cmp.jacobi_final_current_a,
        cmp.gauss_seidel_max_err_vs_dae,
        cmp.monolithic_dae_steps,
        cmp.monolithic_dae_residual
    );

    assert!(
        cmp.implicit_max_err_overall < 1.0e-5,
        "ImplicitWaveformRelaxation max err {:.3e} must be < 1e-5 vs RadauIia5 DAE",
        cmp.implicit_max_err_overall
    );
    assert!(cmp.implicit_report.rollbacks > 0);
    assert!(cmp.implicit_report.directional_derivative_evals > 0);
    assert!(cmp.implicit_report.max_interface_residual < 1.0e-8);
    // Explicit Jacobi violates stiffness boundary |1 - lambda_em * H| > 1 and drifts/diverges
    assert!(
        cmp.jacobi_max_err_vs_dae > 1.0,
        "Expected stiff explicit Jacobi drift/divergence > 1.0, got {:.3e}",
        cmp.jacobi_max_err_vs_dae
    );
    assert!(cmp.gauss_seidel_max_err_vs_dae > cmp.implicit_max_err_overall * 100.0);

    // Forced early_return / step-size rejection + rollback test
    let params = MotorCoupledParams::default();
    let fmus: Vec<Box<dyn Fmi3Instance>> = vec![
        Box::new(MotorDomainFmu3::electrical(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
        Box::new(
            MotorDomainFmu3::thermal(params, Fmi3InterfaceMode::CoSimulation)
                .with_forced_step_rejection_above(0.015),
        ),
        Box::new(MotorDomainFmu3::mechanical(
            params,
            Fmi3InterfaceMode::CoSimulation,
        )),
    ];
    let mut master = CoupledFmiMaster::new(fmus, build_motor_3fmu_links()).unwrap();
    let rej_rep = master
        .run(&Fmi3MasterConfig {
            scheme: Fmi3CouplingScheme::ImplicitWaveformRelaxation,
            t_start: 0.0,
            t_end: 0.04,
            h_init: 0.02,
            h_min: 1e-5,
            h_max: 0.02,
            newton_tol: 1e-10,
            max_newton_iters: 20,
            adaptive_tol: None,
        })
        .expect("master must recover via rollback + step halving");
    assert!(rej_rep.steps_rejected >= 1);
    assert!(rej_rep.rollbacks >= 1);

    // Verify ModelExchange mode + clocked discrete controller events & event indicators
    let mut me = MotorDomainFmu3::electrical(params, Fmi3InterfaceMode::ModelExchange);
    assert_eq!(me.state(), Fmi3State::Instantiated);
    me.enter_initialization_mode(Some(1e-8), 0.0, Some(0.05))
        .unwrap();
    me.exit_initialization_mode().unwrap();
    assert_eq!(me.state(), Fmi3State::EventMode);
    let _ = me.update_discrete_states().unwrap();
    me.enter_continuous_time_mode().unwrap();
    let ev0 = me.get_event_indicators().unwrap();
    assert_eq!(ev0.len(), 1);
    assert!(ev0[0] > 0.0, "stall current 24 A exceeds 15 A limit");
    for k in 1..=3 {
        me.set_time((k as f64) * 0.01).unwrap();
        me.enter_event_mode().unwrap();
        let _ = me.update_discrete_states().unwrap();
        assert!(me.get_clock(&[VR_ELEC_CLOCK]).unwrap()[0]);
        assert_eq!(me.get_int32(&[VR_ELEC_TICK_COUNT]).unwrap()[0], k);
        assert!(me.get_boolean(&[VR_ELEC_OVERCURRENT]).unwrap()[0]);
        me.enter_continuous_time_mode().unwrap();
    }
    me.terminate().unwrap();
    me.free_instance().unwrap();
    assert_eq!(me.state(), Fmi3State::Freed);
}

#[test]
fn v3_087_oracle2_fmi3_xml_roundtrip_sha256_seal_and_strict_state_machines() {
    let params = MotorCoupledParams::default();
    let md = build_electrical_fmu3_md(&params, true, true);
    let xml = export_fmi3_xml(&md).expect("export FMI 3.0 XML");
    assert!(xml.contains(r#"fmiVersion="3.0""#));
    assert!(xml.contains("<ModelExchange"));
    assert!(xml.contains("<CoSimulation"));
    assert!(xml.contains("<Float64"));
    assert!(xml.contains("<Int32"));
    assert!(xml.contains("<Boolean"));
    assert!(xml.contains("<Clock"));
    assert!(xml.contains("<ClockedState"));
    assert!(xml.contains("<EventIndicator"));
    assert!(xml.contains("<InitialUnknown"));

    let parsed = parse_fmi3_xml(&xml).expect("parse FMI 3.0 XML");
    assert_eq!(parsed, md, "FMI 3.0 XML round-trip must be lossless");

    // SHA-256 sealed bundle + tamper refusal
    let bundle = seal_fmi3_bundle(&md).expect("seal FMI 3.0 bundle");
    verify_fmi3_bundle(&bundle).expect("valid bundle verifies");
    let mut tampered_xml = bundle.clone();
    tampered_xml.xml = tampered_xml.xml.replace("24", "25");
    if tampered_xml.xml == bundle.xml {
        tampered_xml.xml.push(' ');
    }
    assert!(verify_fmi3_bundle(&tampered_xml)
        .unwrap_err()
        .contains("FMI3_XML_SHA256_MISMATCH"));
    let mut tampered_manifest = bundle;
    tampered_manifest.manifest_sha256 = "0".repeat(64);
    assert!(verify_fmi3_bundle(&tampered_manifest)
        .unwrap_err()
        .contains("FMI3_MANIFEST_SEAL_MISMATCH"));

    // Strict FMI 3.0 state-machine fail-closed refusals
    let mut cs = MotorDomainFmu3::electrical(params, Fmi3InterfaceMode::CoSimulation);
    assert!(cs.do_step(0.0, 0.01, false).is_err()); // before init
    assert!(cs.get_float64(&[VR_ELEC_I_OUT]).is_err()); // Instantiated
    assert!(cs.get_continuous_state_derivatives().is_err()); // ME call on CS-only FMU
    assert!(cs.terminate().is_err()); // Instantiated
    assert!(cs.free_instance().is_err()); // Instantiated
    cs.enter_initialization_mode(None, 0.0, Some(1.0)).unwrap();
    assert!(cs.enter_initialization_mode(None, 0.0, Some(1.0)).is_err()); // double enter
    assert!(cs.do_step(0.0, 0.01, false).is_err()); // still in init
    cs.exit_initialization_mode().unwrap();
    assert_eq!(cs.state(), Fmi3State::StepMode);
    // Fixed parameter cannot be changed in StepMode
    assert!(cs.set_float64(&[VR_ELEC_R0_PARAM], &[2.0]).is_err());
    // ME call on CS FMU refused
    assert!(cs.set_time(0.1).is_err());
    assert!(cs.enter_continuous_time_mode().is_err());
    // Rollback snapshot works identically
    let snap = cs.get_fmu_state().unwrap();
    cs.do_step(0.0, 0.01, false).unwrap();
    assert!(cs.get_float64(&[0]).unwrap()[0] > 0.005);
    cs.set_fmu_state(&snap).unwrap();
    assert_eq!(cs.get_float64(&[0]).unwrap()[0], 0.0);
    // Mismatched FMU snapshot refused
    let mut th_snap = snap.clone();
    th_snap.model_name = "OtherFmu".into();
    assert!(cs.set_fmu_state(&th_snap).is_err());
    cs.terminate().unwrap();
    assert!(cs.do_step(0.0, 0.01, false).is_err());
    cs.free_instance().unwrap();
    assert!(cs.get_float64(&[VR_ELEC_I_OUT]).is_err());
    assert!(cs.set_float64(&[VR_ELEC_R0_PARAM], &[1.5]).is_err());

    // Strict FMI 2.0 rollback + ME interface + fail-closed state machine
    let (spec, _, _) = acausal_spec_for_fmi_preset("electro_thermal_loop_tearing").unwrap();
    let mut f2_cs =
        Fmi2AcausalSlave::fmi2_instantiate(&spec, &[], ep_circuit::AcausalIntegratorKind::Bdf1)
            .unwrap();
    assert!(f2_cs.fmi2_do_step(0.0, 0.05).is_err());
    assert!(f2_cs.fmi2_get_derivatives().is_err());
    assert!(f2_cs.fmi2_terminate().is_err());
    f2_cs.fmi2_enter_initialization_mode().unwrap();
    f2_cs.fmi2_exit_initialization_mode().unwrap();
    let s2 = f2_cs.fmi2_get_fmu_state().unwrap();
    let vr_tc = f2_cs.value_reference_of("T_c").unwrap();
    let t_before = f2_cs.fmi2_get_real(&[vr_tc]).unwrap()[0];
    f2_cs.fmi2_do_step(0.0, 0.05).unwrap();
    f2_cs.fmi2_set_fmu_state(&s2).unwrap();
    assert_eq!(f2_cs.fmi2_get_real(&[vr_tc]).unwrap()[0], t_before);
    f2_cs.fmi2_terminate().unwrap();
    f2_cs.fmi2_free_instance().unwrap();
    assert_eq!(f2_cs.state(), Fmi2SlaveState::Freed);
    assert!(f2_cs.fmi2_get_real(&[vr_tc]).is_err());

    let mut f2_me = Fmi2AcausalSlave::fmi2_instantiate_model_exchange(
        &spec,
        &[],
        ep_circuit::AcausalIntegratorKind::Bdf1,
    )
    .unwrap();
    f2_me.fmi2_enter_initialization_mode().unwrap();
    f2_me.fmi2_exit_initialization_mode().unwrap();
    assert!(f2_me.fmi2_do_step(0.0, 0.05).is_err());
    f2_me.fmi2_enter_continuous_time_mode().unwrap();
    let derivs = f2_me.fmi2_get_derivatives().unwrap();
    assert!(!derivs.is_empty());
    f2_me.fmi2_terminate().unwrap();
    f2_me.fmi2_free_instance().unwrap();

    // Ensure unused VR_TH_T_OUT isn't flagged while validating VR presence
    let th_md = ep_kernel::fmi3::build_thermal_fmu3_md(&params);
    assert!(th_md
        .variables
        .iter()
        .any(|v| v.value_reference == VR_TH_T_OUT));
}

#[test]
fn v3_087_oracle3_cli_and_live_ipc() {
    for mode in ["coupled_3fmu", "xml_roundtrip", "model_exchange_clocked"] {
        let req = json!({
            "version": KERNEL_PROTOCOL_VERSION,
            "requestId": format!("v3-087-{mode}"),
            "workspaceId": "circuit",
            "payload": {
                "kind": "fmi3MasterCosim",
                "mode": mode
            }
        });
        let resp: Value =
            serde_json::from_str(&dispatch_json(&req.to_string(), "native-rust")).unwrap();
        assert_eq!(resp["admitted"], true, "mode={mode}: {resp}");
    }
    let req_bad = json!({
        "version": KERNEL_PROTOCOL_VERSION,
        "requestId": "v3-087-bad",
        "workspaceId": "circuit",
        "payload": {
            "kind": "fmi3MasterCosim",
            "mode": "invalid_mode"
        }
    });
    let resp_bad: Value =
        serde_json::from_str(&dispatch_json(&req_bad.to_string(), "native-rust")).unwrap();
    assert_eq!(resp_bad["admitted"], false);

    let cli_exe = env!("CARGO_BIN_EXE_ep-kernel-cli");
    let out = Command::new(cli_exe)
        .args(["--fmi3"])
        .output()
        .expect("run ep-kernel-cli --fmi3");
    assert!(
        out.status.success(),
        "ep-kernel-cli --fmi3 failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json_out: Value = serde_json::from_slice(&out.stdout).expect("valid --fmi3 JSON");
    assert_eq!(json_out["fmiVersion"], "3.0");
    assert_eq!(json_out["xmlRoundTripExact"], true);
    assert!(json_out["implicitMaxErrVsDae"].as_f64().unwrap() < 1e-5);
}
