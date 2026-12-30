//! Sealed `.epic` (Electrophysics IC) physical macromodel bundles & bond-wire ground-bounce test.

use crate::ibis::{IbisPinModel, PackageFootprint, PackageParasitics};
use crate::nldm::{characterize_cmos_corner, CornerName, NldmTable};
use crate::package_rlgc::{extract_package_rlgc, PackageGeometrySpec, PackageRlgcReport};
use ep_circuit::{admission, Netlist, RailNortonStamp, TransientCircuit, TransientOptions};
use ep_mixed::RadixProfile;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const EPIC_FORMAT: &str = "electrophysics-lab/epic/1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpicBundle {
    pub format: String,
    pub name: String,
    pub radix: RadixProfile,
    pub footprint: PackageFootprint,
    pub package_parasitics: PackageParasitics,
    pub pins: Vec<IbisPinModel>,
    pub corners: BTreeMap<String, NldmTable>,
    pub leakage_w_at_25c: f64,
    pub max_spice_rel_error_pct: f64,
    pub provenance: String,
    pub sha256: String,
}

impl EpicBundle {
    /// Compile a multi-corner (SS/TT/FF) sealed `.epic` package from physical CMOS parameters.
    #[allow(clippy::too_many_arguments)]
    pub fn compile_multicorner(
        name: impl Into<String>,
        radix: RadixProfile,
        footprint: PackageFootprint,
        v_dd_v: f64,
        r_on_tt_25c_ohm: f64,
        c_int_f: f64,
        leakage_w_at_25c: f64,
        pins: Vec<IbisPinModel>,
    ) -> Result<Self, String> {
        let mut corners = BTreeMap::new();
        let corner_specs = [
            ("SS_125C", CornerName::Ss, v_dd_v * 0.90, 125.0),
            ("TT_25C", CornerName::Tt, v_dd_v, 25.0),
            ("FF_M40C", CornerName::Ff, v_dd_v * 1.10, -40.0),
        ];

        let mut worst_err = 0.0_f64;
        for (key, cname, v, t) in corner_specs {
            let tbl = characterize_cmos_corner(v, r_on_tt_25c_ohm, c_int_f, cname, t)?;
            worst_err = worst_err.max(tbl.held_out_max_rel_error_pct);
            corners.insert(key.to_string(), tbl);
        }

        let mut bundle = Self {
            format: EPIC_FORMAT.to_string(),
            name: name.into(),
            radix,
            footprint,
            package_parasitics: footprint.typical_parasitics(),
            pins,
            corners,
            leakage_w_at_25c,
            max_spice_rel_error_pct: worst_err,
            provenance: "SIMULATED_MACROMODEL_NLDM_IBIS: bounded against ep-circuit TR-BDF2; not foundry silicon signoff".to_string(),
            sha256: String::new(),
        };
        bundle.sha256 = bundle.compute_seal()?;
        Ok(bundle)
    }

    pub fn compute_seal(&self) -> Result<String, String> {
        let mut copy = self.clone();
        copy.sha256.clear();
        let canonical = serde_json::to_vec(&copy).map_err(|e| e.to_string())?;
        let digest = Sha256::digest(&canonical);
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Ok(hex)
    }

    /// Compile a multi-corner `.epic` bundle and extract full coupled 3D package RLGC/thermal signoff.
    #[allow(clippy::too_many_arguments)]
    pub fn compile_multicorner_with_geometry(
        name: impl Into<String>,
        radix: RadixProfile,
        footprint: PackageFootprint,
        v_dd_v: f64,
        r_on_tt_25c_ohm: f64,
        c_int_f: f64,
        leakage_w_at_25c: f64,
        pins: Vec<IbisPinModel>,
        geometry: &PackageGeometrySpec,
    ) -> Result<(Self, PackageRlgcReport), String> {
        let rlgc = extract_package_rlgc(geometry)?;
        let mut bundle = Self::compile_multicorner(
            name,
            radix,
            footprint,
            v_dd_v,
            r_on_tt_25c_ohm,
            c_int_f,
            leakage_w_at_25c,
            pins,
        )?;
        // Bind extracted effective package parasitics into the sealed bundle.
        bundle.package_parasitics = PackageParasitics {
            r_pkg_ohm: rlgc.r_diag_ohm.iter().sum::<f64>() / rlgc.r_diag_ohm.len().max(1) as f64,
            l_pkg_h: if rlgc.l_gnd_eff_h.is_finite() {
                rlgc.l_gnd_eff_h
            } else {
                rlgc.l_sig_avg_h
            },
            c_pkg_f: rlgc
                .c_maxwell_f
                .iter()
                .enumerate()
                .map(|(i, row)| row[i])
                .sum::<f64>()
                / rlgc.c_maxwell_f.len().max(1) as f64,
        };
        bundle.sha256 = bundle.compute_seal()?;
        Ok((bundle, rlgc))
    }

    /// Fail-closed integrity check — rejects any tampered pin, table, or error bound.
    pub fn verify_seal(&self) -> Result<(), String> {
        if self.format != EPIC_FORMAT {
            return Err(format!("unsupported .epic format {}", self.format));
        }
        let expected = self.compute_seal()?;
        if expected != self.sha256 {
            return Err("EPIC_SEAL_MISMATCH: package contents tampered or unsealed".to_string());
        }
        Ok(())
    }

    /// Live `ep-circuit` transient simulation of simultaneous output switching (SSO) ground bounce
    /// across this package's bond-wire inductance `L_pkg` on the die's VSS return path.
    pub fn simulate_sso_ground_bounce_v(
        &self,
        switching_outputs: usize,
        v_dd_v: f64,
        load_cap_per_pin_f: f64,
        edge_ps: f64,
    ) -> Result<f64, String> {
        let n_out = switching_outputs.max(1) as f64;
        let mut nl = Netlist::new(&["gnd", "vdd_board", "vss_die", "out_bus"]);
        nl.add_v_source("vdd_board", "gnd", v_dd_v, "Vdd");

        let mut tc = TransientCircuit::new(nl);
        // Die VSS return bond-wire inductance & resistance
        tc.add_inductor(
            "vss_die",
            "gnd",
            self.package_parasitics.l_pkg_h,
            self.package_parasitics.r_pkg_ohm,
            Some(0.0),
            "L_vss_bondwire",
        )
        .map_err(|e| e.to_string())?;
        // Combined output capacitance initially charged to Vdd before falling edge
        tc.add_capacitor(
            "out_bus",
            "gnd",
            n_out * (load_cap_per_pin_f + self.package_parasitics.c_pkg_f),
            Some(v_dd_v),
            "C_bus",
        )
        .map_err(|e| e.to_string())?;

        let vdd_idx = tc.node_index("vdd_board").unwrap();
        let vss_die_idx = tc.node_index("vss_die").unwrap();
        let out_idx = tc.node_index("out_bus").unwrap();

        let r_on_single = self
            .pins
            .iter()
            .map(|p| p.r_on_low_ohm)
            .next()
            .unwrap_or(25.0);
        let r_on_eff = (r_on_single / n_out).max(0.5);

        let opts = TransientOptions::default();
        let init_stamp = RailNortonStamp {
            label: "sso_bus".into(),
            pin_node: out_idx,
            vdd_node: vdd_idx,
            vss_node: vss_die_idx,
            g_pu: 1.0 / r_on_eff,
            g_pd: 0.0,
            g_leak: 1e-12,
        };
        let mut st = tc
            .initialize(&[init_stamp], &opts, admission())
            .map_err(|e| e.to_string())?;

        let tau_edge_s = (edge_ps * 1e-12).max(50e-12);
        let dt_s = (tau_edge_s / 25.0).max(5e-12);
        let mut peak_bounce_v = 0.0_f64;

        for step_k in 1..=200 {
            let t_s = (step_k as f64) * dt_s;
            let alpha = (1.0 - t_s / tau_edge_s).clamp(0.0, 1.0);
            let stamp = RailNortonStamp {
                label: "sso_bus".into(),
                pin_node: out_idx,
                vdd_node: vdd_idx,
                vss_node: vss_die_idx,
                g_pu: alpha / r_on_eff,
                g_pd: (1.0 - alpha) / r_on_eff,
                g_leak: 1e-12,
            };
            tc.step(&mut st, dt_s, &[stamp], &opts)
                .map_err(|e| e.to_string())?;
            let v_bounce = TransientCircuit::node_voltage(&st, vss_die_idx).abs();
            if v_bounce > peak_bounce_v {
                peak_bounce_v = v_bounce;
            }
        }
        Ok(peak_bounce_v)
    }
}
