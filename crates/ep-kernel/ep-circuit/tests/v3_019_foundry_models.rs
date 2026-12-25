//! TODO V3-019 — Complete SKY130A (29 Device Families) & GF180MCU Foundry Model Oracles.

use ep_circuit::foundry_models::{
    characterize_foundry_device, lookup_foundry_device, FoundryDeviceClass, FoundryModelError,
    GF180MCU_FAMILIES, SKY130A_FAMILIES,
};

#[test]
fn v3_019_all_29_sky130a_and_gf180mcu_families_characterize_cleanly() {
    assert_eq!(
        SKY130A_FAMILIES.len(),
        29,
        "SKY130A must cover all 29 device families"
    );
    assert!(
        GF180MCU_FAMILIES.len() >= 11,
        "GF180MCU must cover 3.3V/5V/6V primitives"
    );

    for spec in SKY130A_FAMILIES.iter().chain(GF180MCU_FAMILIES.iter()) {
        assert!(lookup_foundry_device(spec.family).is_ok());
        // Nominal safe bias inside each family's SOA envelope
        let v_gate = (0.5 * spec.soa.vgs_max_v).min(spec.nominal_vdd_v * 0.6);
        let v_drain = (0.5 * spec.soa.vds_max_v).min(spec.nominal_vdd_v * 0.6);
        let (vg, vd, vs, vb) = match spec.class {
            FoundryDeviceClass::Pfet => (v_drain - v_gate, 0.0, v_drain, v_drain),
            FoundryDeviceClass::Pnp => (v_drain - 0.72, 0.0, v_drain, v_drain),
            FoundryDeviceClass::Npn => (0.72, v_drain.max(1.0), 0.0, 0.0),
            FoundryDeviceClass::Diode => (0.0, 0.65, 0.0, 0.0),
            _ => (v_gate, v_drain, 0.0, 0.0),
        };
        let res = characterize_foundry_device(spec.family, vg, vd, vs, vb).unwrap_or_else(|e| {
            panic!(
                "family {} failed nominal characterization: {e}",
                spec.family
            )
        });
        assert!(res.soa_ok);
        assert!(res.dc_current_a.is_finite());
        assert!(res.small_signal_g_s.is_finite());
        assert!(res.cap_f.is_finite());
    }
}

#[test]
fn v3_019_fail_closed_unknown_model_and_four_terminal_soa_enforcement() {
    // Unknown SKY130 / GF180 card refused fail-closed
    assert!(matches!(
        lookup_foundry_device("sky130_fd_pr__nonexistent_fet"),
        Err(FoundryModelError::UnknownModelCard(_))
    ));
    assert!(matches!(
        lookup_foundry_device("gf180mcu_unknown_99v"),
        Err(FoundryModelError::UnknownModelCard(_))
    ));

    // Core 1.8V NFET (SOA = 1.95 V) must refuse 2.5 V gate bias
    assert!(matches!(
        characterize_foundry_device("sky130_fd_pr__nfet_01v8", 2.5, 1.0, 0.0, 0.0),
        Err(FoundryModelError::SoaExceeded { .. })
    ));

    // HV 20V NFET allows 18V Vds at 3.3V Vgs, but refuses 25V Vds
    assert!(characterize_foundry_device("sky130_fd_pr__nfet_20v0", 3.3, 18.0, 0.0, 0.0).is_ok());
    assert!(matches!(
        characterize_foundry_device("sky130_fd_pr__nfet_20v0", 3.3, 25.0, 0.0, 0.0),
        Err(FoundryModelError::SoaExceeded { .. })
    ));

    // GF180MCU 6V NFET allows 6.0V, refuses 7.5V
    assert!(characterize_foundry_device("gf180mcu_nfet_06v0", 6.0, 6.0, 0.0, 0.0).is_ok());
    assert!(matches!(
        characterize_foundry_device("gf180mcu_nfet_06v0", 7.5, 6.0, 0.0, 0.0),
        Err(FoundryModelError::SoaExceeded { .. })
    ));
}
