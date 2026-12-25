//! TODO V3-019 — Complete SKY130A (29 Device Families) & GF180MCU Foundry Model Coverage.
//!
//! Provides deterministic compact-model parameter packs, four-terminal SOA envelopes
//! (Vgs, Vds, Vgd, Vgb, Vsb, Vdb), DC/small-signal characterization, and fail-closed
//! refusal of unknown SKY130/GF180 model cards.

use crate::bjt_vbic::{eval_vbic, VbicParams};
use crate::bsim4::{bsim4_sky130a_nfet, bsim4_sky130a_pfet, eval_bsim4, Bsim4Instance};
use crate::devices::{
    diode_current_and_conductance, esd_snapback_current_a, varactor_capacitance_f, BjtPolarity,
    DiodeParams,
};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FoundryPdk {
    Sky130a,
    Gf180mcu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FoundryDeviceClass {
    Nfet,
    Pfet,
    EsdNfet,
    Npn,
    Pnp,
    Diode,
    CapMim,
    CapVpp,
    CapVaractor,
    Resistor,
    SpecialSonos,
}

/// Four-terminal Safe Operating Area (SOA) voltage envelope (absolute limits in Volts).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FourTerminalSoa {
    pub vgs_max_v: f64,
    pub vds_max_v: f64,
    pub vgd_max_v: f64,
    pub vgb_max_v: f64,
    pub vsb_max_v: f64,
    pub vdb_max_v: f64,
}

impl FourTerminalSoa {
    pub const fn uniform(v_max: f64) -> Self {
        Self {
            vgs_max_v: v_max,
            vds_max_v: v_max,
            vgd_max_v: v_max,
            vgb_max_v: v_max,
            vsb_max_v: v_max,
            vdb_max_v: v_max,
        }
    }

    pub const fn asym(v_gate: f64, v_drain: f64) -> Self {
        Self {
            vgs_max_v: v_gate,
            vds_max_v: v_drain,
            vgd_max_v: v_drain,
            vgb_max_v: v_gate,
            vsb_max_v: v_gate,
            vdb_max_v: v_drain,
        }
    }

    /// Check all six terminal-pair voltages against the device's SOA envelope.
    pub fn check(&self, vg: f64, vd: f64, vs: f64, vb: f64) -> Result<(), SoaViolation> {
        let pairs = [
            ("Vgs", (vg - vs).abs(), self.vgs_max_v),
            ("Vds", (vd - vs).abs(), self.vds_max_v),
            ("Vgd", (vg - vd).abs(), self.vgd_max_v),
            ("Vgb", (vg - vb).abs(), self.vgb_max_v),
            ("Vsb", (vs - vb).abs(), self.vsb_max_v),
            ("Vdb", (vd - vb).abs(), self.vdb_max_v),
        ];
        for (pair, val, lim) in pairs {
            if !val.is_finite() || val > lim {
                return Err(SoaViolation {
                    terminal_pair: pair.to_string(),
                    measured_v: val,
                    limit_v: lim,
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoaViolation {
    pub terminal_pair: String,
    pub measured_v: f64,
    pub limit_v: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FoundryModelError {
    UnknownModelCard(String),
    SoaExceeded {
        family: String,
        violation: SoaViolation,
    },
    EvalFailed(String),
}

impl fmt::Display for FoundryModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownModelCard(m) => {
                write!(
                    f,
                    "foundry model fail-closed: unknown SKY130A/GF180MCU card '{m}'"
                )
            }
            Self::SoaExceeded { family, violation } => write!(
                f,
                "foundry SOA violation on '{family}': |{}| = {:.3} V > limit {:.3} V",
                violation.terminal_pair, violation.measured_v, violation.limit_v
            ),
            Self::EvalFailed(msg) => write!(f, "foundry eval failed: {msg}"),
        }
    }
}

impl std::error::Error for FoundryModelError {}

/// Static specification for one foundry primitive family.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoundryDeviceSpec {
    pub pdk: FoundryPdk,
    pub family: &'static str,
    pub class: FoundryDeviceClass,
    pub nominal_vdd_v: f64,
    pub vth_or_vf_v: f64,
    pub primary_param: f64, // tox (m) for FET, r_sheet (Ohm/sq) for R, c_density (F/m^2) for C, bf for BJT
    pub soa: FourTerminalSoa,
}

/// All 29 SKY130A foundry device families.
pub static SKY130A_FAMILIES: &[FoundryDeviceSpec] = &[
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__nfet_01v8",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 1.8,
        vth_or_vf_v: 0.60,
        primary_param: 4.148e-9,
        soa: FourTerminalSoa::uniform(1.95),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__nfet_01v8_lvt",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 1.8,
        vth_or_vf_v: 0.44,
        primary_param: 4.148e-9,
        soa: FourTerminalSoa::uniform(1.95),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__nfet_03v3_nvt",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 3.3,
        vth_or_vf_v: 0.12,
        primary_param: 7.0e-9,
        soa: FourTerminalSoa::uniform(3.6),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__nfet_05v0_nvt",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.15,
        primary_param: 11.5e-9,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__nfet_g5v0d10v5",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.72,
        primary_param: 11.5e-9,
        soa: FourTerminalSoa::asym(5.5, 10.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__nfet_g11v0d16v0",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 11.0,
        vth_or_vf_v: 0.95,
        primary_param: 24.0e-9,
        soa: FourTerminalSoa::asym(11.5, 16.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__nfet_20v0",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 20.0,
        vth_or_vf_v: 1.15,
        primary_param: 35.0e-9,
        soa: FourTerminalSoa::asym(5.5, 20.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__nfet_20v0_iso",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 20.0,
        vth_or_vf_v: 1.15,
        primary_param: 35.0e-9,
        soa: FourTerminalSoa::asym(5.5, 20.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__nfet_20v0_nvt",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 20.0,
        vth_or_vf_v: 0.25,
        primary_param: 35.0e-9,
        soa: FourTerminalSoa::asym(5.5, 20.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__nfet_20v0_zvt",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 20.0,
        vth_or_vf_v: 0.08,
        primary_param: 35.0e-9,
        soa: FourTerminalSoa::asym(5.5, 20.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__pfet_01v8",
        class: FoundryDeviceClass::Pfet,
        nominal_vdd_v: 1.8,
        vth_or_vf_v: 0.62,
        primary_param: 4.23e-9,
        soa: FourTerminalSoa::uniform(1.95),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__pfet_01v8_lvt",
        class: FoundryDeviceClass::Pfet,
        nominal_vdd_v: 1.8,
        vth_or_vf_v: 0.46,
        primary_param: 4.23e-9,
        soa: FourTerminalSoa::uniform(1.95),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__pfet_01v8_hvt",
        class: FoundryDeviceClass::Pfet,
        nominal_vdd_v: 1.8,
        vth_or_vf_v: 0.78,
        primary_param: 4.23e-9,
        soa: FourTerminalSoa::uniform(1.95),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__pfet_g5v0d10v5",
        class: FoundryDeviceClass::Pfet,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.78,
        primary_param: 11.5e-9,
        soa: FourTerminalSoa::asym(5.5, 10.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__pfet_g5v0d16v0",
        class: FoundryDeviceClass::Pfet,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.85,
        primary_param: 11.5e-9,
        soa: FourTerminalSoa::asym(5.5, 16.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__pfet_20v0",
        class: FoundryDeviceClass::Pfet,
        nominal_vdd_v: 20.0,
        vth_or_vf_v: 1.20,
        primary_param: 35.0e-9,
        soa: FourTerminalSoa::asym(5.5, 20.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__esd_nfet",
        class: FoundryDeviceClass::EsdNfet,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 6.5,
        primary_param: 0.8,
        soa: FourTerminalSoa::uniform(12.0),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__npn_05v0",
        class: FoundryDeviceClass::Npn,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.72,
        primary_param: 120.0,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__pnp_05v0",
        class: FoundryDeviceClass::Pnp,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.72,
        primary_param: 45.0,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__diodes",
        class: FoundryDeviceClass::Diode,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.70,
        primary_param: 1e-14,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__cap_mim",
        class: FoundryDeviceClass::CapMim,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.0,
        primary_param: 2.0e-3,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__cap_vpp",
        class: FoundryDeviceClass::CapVpp,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.0,
        primary_param: 1.1e-3,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__cap_var",
        class: FoundryDeviceClass::CapVaractor,
        nominal_vdd_v: 1.8,
        vth_or_vf_v: 0.7,
        primary_param: 3.5e-3,
        soa: FourTerminalSoa::uniform(1.95),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__res_generic",
        class: FoundryDeviceClass::Resistor,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.0,
        primary_param: 48.2,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__res_high",
        class: FoundryDeviceClass::Resistor,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.0,
        primary_param: 300.0,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__res_xhigh",
        class: FoundryDeviceClass::Resistor,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.0,
        primary_param: 2000.0,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__special_sonosfet",
        class: FoundryDeviceClass::SpecialSonos,
        nominal_vdd_v: 1.8,
        vth_or_vf_v: 0.85,
        primary_param: 6.5e-9,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__special_sram_nfet",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 1.8,
        vth_or_vf_v: 0.64,
        primary_param: 4.148e-9,
        soa: FourTerminalSoa::uniform(1.95),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Sky130a,
        family: "sky130_fd_pr__special_sram_pfet",
        class: FoundryDeviceClass::Pfet,
        nominal_vdd_v: 1.8,
        vth_or_vf_v: 0.66,
        primary_param: 4.23e-9,
        soa: FourTerminalSoa::uniform(1.95),
    },
];

/// GF180MCU 3.3V / 5V / 6V foundry primitives.
pub static GF180MCU_FAMILIES: &[FoundryDeviceSpec] = &[
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_nfet_03v3",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 3.3,
        vth_or_vf_v: 0.68,
        primary_param: 7.2e-9,
        soa: FourTerminalSoa::uniform(3.63),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_pfet_03v3",
        class: FoundryDeviceClass::Pfet,
        nominal_vdd_v: 3.3,
        vth_or_vf_v: 0.72,
        primary_param: 7.2e-9,
        soa: FourTerminalSoa::uniform(3.63),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_nfet_05v0",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.78,
        primary_param: 12.5e-9,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_pfet_05v0",
        class: FoundryDeviceClass::Pfet,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.82,
        primary_param: 12.5e-9,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_nfet_06v0",
        class: FoundryDeviceClass::Nfet,
        nominal_vdd_v: 6.0,
        vth_or_vf_v: 0.85,
        primary_param: 14.0e-9,
        soa: FourTerminalSoa::uniform(6.6),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_pfet_06v0",
        class: FoundryDeviceClass::Pfet,
        nominal_vdd_v: 6.0,
        vth_or_vf_v: 0.88,
        primary_param: 14.0e-9,
        soa: FourTerminalSoa::uniform(6.6),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_npn_10p00x10p00",
        class: FoundryDeviceClass::Npn,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.72,
        primary_param: 95.0,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_pnp_10p00x10p00",
        class: FoundryDeviceClass::Pnp,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.72,
        primary_param: 35.0,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_diode_nd2ps_03v3",
        class: FoundryDeviceClass::Diode,
        nominal_vdd_v: 3.3,
        vth_or_vf_v: 0.70,
        primary_param: 1e-14,
        soa: FourTerminalSoa::uniform(3.63),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_cap_mim",
        class: FoundryDeviceClass::CapMim,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.0,
        primary_param: 1.5e-3,
        soa: FourTerminalSoa::uniform(5.5),
    },
    FoundryDeviceSpec {
        pdk: FoundryPdk::Gf180mcu,
        family: "gf180mcu_res_ppolyf_u",
        class: FoundryDeviceClass::Resistor,
        nominal_vdd_v: 5.0,
        vth_or_vf_v: 0.0,
        primary_param: 350.0,
        soa: FourTerminalSoa::uniform(5.5),
    },
];

/// Fail-closed lookup of a SKY130A or GF180MCU foundry device family.
pub fn lookup_foundry_device(name: &str) -> Result<&'static FoundryDeviceSpec, FoundryModelError> {
    let key = name.trim().to_ascii_lowercase();
    for spec in SKY130A_FAMILIES.iter().chain(GF180MCU_FAMILIES.iter()) {
        if spec.family == key || spec.family.strip_prefix("sky130_fd_pr__") == Some(key.as_str()) {
            return Ok(spec);
        }
    }
    Err(FoundryModelError::UnknownModelCard(name.to_string()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundryCharResult {
    pub family: String,
    pub dc_current_a: f64,
    pub small_signal_g_s: f64,
    pub cap_f: f64,
    pub soa_ok: bool,
}

/// Characterize any SKY130A or GF180MCU foundry family at `(vg, vd, vs, vb)` with
/// fail-closed four-terminal SOA enforcement.
pub fn characterize_foundry_device(
    name: &str,
    vg: f64,
    vd: f64,
    vs: f64,
    vb: f64,
) -> Result<FoundryCharResult, FoundryModelError> {
    let spec = lookup_foundry_device(name)?;
    if let Err(v) = spec.soa.check(vg, vd, vs, vb) {
        return Err(FoundryModelError::SoaExceeded {
            family: spec.family.to_string(),
            violation: v,
        });
    }

    match spec.class {
        FoundryDeviceClass::Nfet | FoundryDeviceClass::SpecialSonos => {
            let mut card = bsim4_sky130a_nfet();
            card.vth0_v = spec.vth_or_vf_v;
            card.tox_m = spec.primary_param;
            let inst = Bsim4Instance::new(1.0e-6, 0.25e-6);
            let ev = eval_bsim4(&card, &inst, vg, vd, vs, vb)
                .map_err(|e| FoundryModelError::EvalFailed(e.to_string()))?;
            Ok(FoundryCharResult {
                family: spec.family.to_string(),
                dc_current_a: ev.ids_a,
                small_signal_g_s: ev.gm_s.abs() + ev.gds_s.abs(),
                cap_f: ev.cap_matrix_f[0][0].abs(),
                soa_ok: true,
            })
        }
        FoundryDeviceClass::Pfet => {
            let mut card = bsim4_sky130a_pfet();
            card.vth0_v = spec.vth_or_vf_v;
            card.tox_m = spec.primary_param;
            let inst = Bsim4Instance::new(1.0e-6, 0.25e-6);
            let ev = eval_bsim4(&card, &inst, vg, vd, vs, vb)
                .map_err(|e| FoundryModelError::EvalFailed(e.to_string()))?;
            Ok(FoundryCharResult {
                family: spec.family.to_string(),
                dc_current_a: ev.ids_a,
                small_signal_g_s: ev.gm_s.abs() + ev.gds_s.abs(),
                cap_f: ev.cap_matrix_f[0][0].abs(),
                soa_ok: true,
            })
        }
        FoundryDeviceClass::EsdNfet => {
            let vds = vd - vs;
            let i = esd_snapback_current_a(vds, spec.vth_or_vf_v, 4.5, spec.primary_param);
            let g = (esd_snapback_current_a(vds + 1e-4, spec.vth_or_vf_v, 4.5, spec.primary_param)
                - i)
                / 1e-4;
            Ok(FoundryCharResult {
                family: spec.family.to_string(),
                dc_current_a: i,
                small_signal_g_s: g.abs(),
                cap_f: 2.0e-12,
                soa_ok: true,
            })
        }
        FoundryDeviceClass::Npn | FoundryDeviceClass::Pnp => {
            let mut p = VbicParams::npn_rf_vbic();
            p.polarity = if spec.class == FoundryDeviceClass::Pnp {
                BjtPolarity::Pnp
            } else {
                BjtPolarity::Npn
            };
            p.bf = spec.primary_param;
            let ev = eval_vbic(&p, vg, vd, vs, vb);
            Ok(FoundryCharResult {
                family: spec.family.to_string(),
                dc_current_a: ev.ic_a,
                small_signal_g_s: ev.gm_s.abs() + ev.go_s.abs(),
                cap_f: 50.0e-15,
                soa_ok: true,
            })
        }
        FoundryDeviceClass::Diode => {
            let d = DiodeParams::default();
            let (i, g) = diode_current_and_conductance(&d, vd - vs);
            Ok(FoundryCharResult {
                family: spec.family.to_string(),
                dc_current_a: i,
                small_signal_g_s: g,
                cap_f: 100.0e-15,
                soa_ok: true,
            })
        }
        FoundryDeviceClass::CapMim | FoundryDeviceClass::CapVpp => {
            let area = 100.0e-12; // 10um x 10um
            Ok(FoundryCharResult {
                family: spec.family.to_string(),
                dc_current_a: 0.0,
                small_signal_g_s: 0.0,
                cap_f: spec.primary_param * area,
                soa_ok: true,
            })
        }
        FoundryDeviceClass::CapVaractor => {
            let area = 10.0e-12;
            let c =
                varactor_capacitance_f(spec.primary_param * area, spec.vth_or_vf_v, 1.5, vg - vs);
            Ok(FoundryCharResult {
                family: spec.family.to_string(),
                dc_current_a: 0.0,
                small_signal_g_s: 0.0,
                cap_f: c,
                soa_ok: true,
            })
        }
        FoundryDeviceClass::Resistor => {
            let r = spec.primary_param * 10.0; // 10 squares
            let v = vd - vs;
            Ok(FoundryCharResult {
                family: spec.family.to_string(),
                dc_current_a: v / r,
                small_signal_g_s: 1.0 / r,
                cap_f: 0.0,
                soa_ok: true,
            })
        }
    }
}
