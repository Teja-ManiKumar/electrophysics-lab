//! Physical IC package footprints (DIP/SOIC/QFN), bond-wire parasitics, and IBIS I/O V-I models.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PackageFootprint {
    Dip8,
    Dip14,
    Dip16,
    Dip28,
    Soic8,
    Soic16,
    Qfn32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PackageParasitics {
    pub r_pkg_ohm: f64,
    pub l_pkg_h: f64,
    pub c_pkg_f: f64,
}

impl PackageFootprint {
    pub fn pin_count(self) -> usize {
        match self {
            PackageFootprint::Dip8 | PackageFootprint::Soic8 => 8,
            PackageFootprint::Dip14 => 14,
            PackageFootprint::Dip16 | PackageFootprint::Soic16 => 16,
            PackageFootprint::Dip28 => 28,
            PackageFootprint::Qfn32 => 32,
        }
    }

    /// Typical lead-frame + bond-wire RLC per pin (DIP ~1.5 nH vs QFN ~0.4 nH).
    pub fn typical_parasitics(self) -> PackageParasitics {
        match self {
            PackageFootprint::Dip8
            | PackageFootprint::Dip14
            | PackageFootprint::Dip16
            | PackageFootprint::Dip28 => PackageParasitics {
                r_pkg_ohm: 0.08,
                l_pkg_h: 1.5e-9,
                c_pkg_f: 1.5e-12,
            },
            PackageFootprint::Soic8 | PackageFootprint::Soic16 => PackageParasitics {
                r_pkg_ohm: 0.05,
                l_pkg_h: 0.9e-9,
                c_pkg_f: 0.9e-12,
            },
            PackageFootprint::Qfn32 => PackageParasitics {
                r_pkg_ohm: 0.02,
                l_pkg_h: 0.4e-9,
                c_pkg_f: 0.4e-12,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct IbisIvPoint {
    pub voltage_v: f64,
    pub current_a: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinRole {
    Input,
    Output,
    Inout,
    PowerVdd,
    GroundVss,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IbisPinModel {
    pub pin_number: usize,
    pub pin_name: String,
    pub role: PinRole,
    pub r_on_high_ohm: f64,
    pub r_on_low_ohm: f64,
    pub c_comp_f: f64,
    pub v_dd_nom_v: f64,
    pub pulldown_iv: Vec<IbisIvPoint>,
    pub pullup_iv: Vec<IbisIvPoint>,
}

impl IbisPinModel {
    /// Generate a monotonic CMOS IBIS I/O model with linear-triode to saturation V-I tables.
    pub fn cmos_io(
        pin_number: usize,
        pin_name: impl Into<String>,
        role: PinRole,
        v_dd_nom_v: f64,
        r_on_high_ohm: f64,
        r_on_low_ohm: f64,
        c_comp_f: f64,
    ) -> Self {
        let mut pulldown_iv = Vec::with_capacity(9);
        let mut pullup_iv = Vec::with_capacity(9);
        let i_sat_n = (0.75 * v_dd_nom_v) / r_on_low_ohm.max(1.0);
        let i_sat_p = (0.75 * v_dd_nom_v) / r_on_high_ohm.max(1.0);

        for k in 0..=8 {
            let frac = (k as f64) / 8.0;
            let v = frac * v_dd_nom_v;
            // Smooth hyperbolic-tangent CMOS drive curve matching R_on near 0 V and saturating cleanly
            let i_pd = i_sat_n * ep_core::det_tanh(v / (i_sat_n * r_on_low_ohm.max(1.0)));
            let i_pu = -i_sat_p * ep_core::det_tanh(v / (i_sat_p * r_on_high_ohm.max(1.0)));
            pulldown_iv.push(IbisIvPoint {
                voltage_v: v,
                current_a: i_pd,
            });
            pullup_iv.push(IbisIvPoint {
                voltage_v: v,
                current_a: i_pu,
            });
        }

        Self {
            pin_number,
            pin_name: pin_name.into(),
            role,
            r_on_high_ohm,
            r_on_low_ohm,
            c_comp_f,
            v_dd_nom_v,
            pulldown_iv,
            pullup_iv,
        }
    }

    pub fn eval_pulldown_a(&self, v_out: f64) -> f64 {
        interp_iv(&self.pulldown_iv, v_out)
    }

    pub fn eval_pullup_a(&self, v_dd_minus_out: f64) -> f64 {
        interp_iv(&self.pullup_iv, v_dd_minus_out)
    }
}

fn interp_iv(table: &[IbisIvPoint], v: f64) -> f64 {
    if table.is_empty() {
        return 0.0;
    }
    if v <= table[0].voltage_v {
        return table[0].current_a;
    }
    if v >= table[table.len() - 1].voltage_v {
        return table[table.len() - 1].current_a;
    }
    for w in table.windows(2) {
        if v >= w[0].voltage_v && v <= w[1].voltage_v {
            let span = (w[1].voltage_v - w[0].voltage_v).max(1e-12);
            let t = (v - w[0].voltage_v) / span;
            return w[0].current_a + t * (w[1].current_a - w[0].current_a);
        }
    }
    table[table.len() - 1].current_a
}

/// First-order analytical ground-bounce estimate V_bounce = L_pkg * (dI / dt).
pub fn estimate_ground_bounce_v(l_pkg_h: f64, di_a: f64, dt_s: f64) -> f64 {
    l_pkg_h * di_a.abs() / dt_s.max(1e-15)
}
