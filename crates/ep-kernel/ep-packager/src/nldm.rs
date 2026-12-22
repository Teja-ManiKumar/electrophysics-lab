//! Multi-corner 9x9 NLDM (Non-Linear Delay Model) characterization using live
//! `ep-circuit::TransientCircuit` TR-BDF2 sweeps with honest held-out SPICE error bounds.

use ep_circuit::{admission, Netlist, RailNortonStamp, TransientCircuit, TransientOptions};
use serde::{Deserialize, Serialize};

pub const DEFAULT_SLEWS_PS: [f64; 9] = [
    10.0, 20.0, 45.0, 100.0, 220.0, 500.0, 1_100.0, 2_400.0, 5_000.0,
];
pub const DEFAULT_LOADS_F: [f64; 9] = [
    5e-15, 15e-15, 45e-15, 140e-15, 420e-15, 1.3e-12, 4.0e-12, 14e-12, 50e-12,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CornerName {
    Ss,
    Tt,
    Ff,
}

impl CornerName {
    pub fn as_str(self) -> &'static str {
        match self {
            CornerName::Ss => "SS",
            CornerName::Tt => "TT",
            CornerName::Ff => "FF",
        }
    }

    /// Relative drive strength factor (SS slower, FF faster).
    pub fn drive_multiplier(self) -> f64 {
        match self {
            CornerName::Ss => 0.78,
            CornerName::Tt => 1.00,
            CornerName::Ff => 1.22,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NldmSample {
    pub delay_ps: f64,
    pub out_slew_ps: f64,
    pub energy_j: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NldmTable {
    pub corner: CornerName,
    pub v_dd_v: f64,
    pub temp_c: f64,
    pub r_on_effective_ohm: f64,
    pub input_slews_ps: Vec<f64>,
    pub load_caps_f: Vec<f64>,
    /// Indexed as `[slew_idx][load_idx]`.
    pub delay_ps: Vec<Vec<f64>>,
    pub out_slew_ps: Vec<Vec<f64>>,
    pub energy_j: Vec<Vec<f64>>,
    /// Worst-case relative delay discrepancy (%) against direct held-out `TransientCircuit` solves.
    pub held_out_max_rel_error_pct: f64,
}

impl NldmTable {
    /// Fail-closed bilinear interpolation (log-slew x linear-load) across `(input_slew_ps, load_cap_f)`.
    pub fn interpolate_checked(&self, slew_ps: f64, load_cap_f: f64) -> Result<NldmSample, String> {
        if self.input_slews_ps.len() < 2 || self.load_caps_f.len() < 2 {
            return Err("NLDM table requires at least 2x2 grid points".to_string());
        }
        let s_min = self.input_slews_ps[0];
        let s_max = *self.input_slews_ps.last().unwrap();
        let c_min = self.load_caps_f[0];
        let c_max = *self.load_caps_f.last().unwrap();

        if slew_ps < s_min || slew_ps > s_max {
            return Err(format!(
                "INSUFFICIENT_MODEL_DATA: slew {slew_ps:.2} ps outside characterized [{s_min:.2}, {s_max:.2}] ps"
            ));
        }
        if load_cap_f < c_min || load_cap_f > c_max {
            return Err(format!(
                "INSUFFICIENT_MODEL_DATA: load {load_cap_f:.3e} F outside characterized [{c_min:.3e}, {c_max:.3e}] F"
            ));
        }

        let (si, su) = bracket_log(&self.input_slews_ps, slew_ps);
        let (ci, cu) = bracket_linear(&self.load_caps_f, load_cap_f);

        Ok(NldmSample {
            delay_ps: bilerp(&self.delay_ps, si, su, ci, cu),
            out_slew_ps: bilerp(&self.out_slew_ps, si, su, ci, cu),
            energy_j: bilerp(&self.energy_j, si, su, ci, cu),
        })
    }
}

fn bracket_linear(axis: &[f64], x: f64) -> (usize, f64) {
    for i in 0..(axis.len() - 1) {
        if x <= axis[i + 1] {
            let span: f64 = (axis[i + 1] - axis[i]).max(1e-30);
            return (i, ((x - axis[i]) / span).clamp(0.0, 1.0));
        }
    }
    (axis.len() - 2, 1.0)
}

fn bracket_log(axis: &[f64], x: f64) -> (usize, f64) {
    for i in 0..(axis.len() - 1) {
        if x <= axis[i + 1] {
            if axis[i] > 0.0 && axis[i + 1] > 0.0 && x > 0.0 {
                let lo: f64 = ep_core::det_ln(axis[i]);
                let hi: f64 = ep_core::det_ln(axis[i + 1]);
                let span: f64 = (hi - lo).max(1e-30);
                return (i, ((ep_core::det_ln(x) - lo) / span).clamp(0.0, 1.0));
            }
            let span: f64 = (axis[i + 1] - axis[i]).max(1e-30);
            return (i, ((x - axis[i]) / span).clamp(0.0, 1.0));
        }
    }
    (axis.len() - 2, 1.0)
}

fn bilerp(grid: &[Vec<f64>], si: usize, su: f64, ci: usize, cu: f64) -> f64 {
    let q00 = grid[si][ci];
    let q01 = grid[si][ci + 1];
    let q10 = grid[si + 1][ci];
    let q11 = grid[si + 1][ci + 1];
    let a = q00 + cu * (q01 - q00);
    let b = q10 + cu * (q11 - q10);
    a + su * (b - a)
}

/// Effective channel resistance at `(corner, temp_c)` using physical silicon mobility scaling (T^-1.5).
pub fn corner_effective_r_on(r_on_tt_25c: f64, corner: CornerName, temp_c: f64) -> f64 {
    let t_k: f64 = (temp_c + 273.15).max(150.0);
    let t_ref_k: f64 = 25.0 + 273.15;
    let t_ratio: f64 = t_k / t_ref_k;
    let mobility_scale: f64 = 1.0 / (t_ratio * t_ratio.sqrt());
    r_on_tt_25c / (corner.drive_multiplier() * mobility_scale).max(0.1)
}

/// Run a single live `ep-circuit::TransientCircuit` TR-BDF2 sweep to extract `(t_pd, out_slew, energy)`.
pub fn simulate_stage_point(
    v_dd_v: f64,
    r_on_ohm: f64,
    c_int_f: f64,
    slew_ps: f64,
    load_cap_f: f64,
) -> Result<NldmSample, String> {
    let mut nl = Netlist::new(&["gnd", "vdd", "out"]);
    nl.add_v_source("vdd", "gnd", v_dd_v, "Vdd");
    let mut tc = TransientCircuit::new(nl);
    let c_tot = (c_int_f + load_cap_f).max(1e-16);
    tc.add_capacitor("out", "gnd", c_tot, Some(0.0), "C_total")
        .map_err(|e| e.to_string())?;

    let vdd_idx = tc.node_index("vdd").unwrap();
    let gnd_idx = tc.node_index("gnd").unwrap();
    let out_idx = tc.node_index("out").unwrap();

    let opts = TransientOptions::default();
    let stamp0 = RailNortonStamp {
        label: "drv".into(),
        pin_node: out_idx,
        vdd_node: vdd_idx,
        vss_node: gnd_idx,
        g_pu: 0.0,
        g_pd: 1.0 / r_on_ohm.max(1.0),
        g_leak: 1e-12,
    };
    let mut st = tc
        .initialize(&[stamp0], &opts, admission())
        .map_err(|e| e.to_string())?;

    let tau_in_s = (slew_ps * 1e-12).max(1e-15);
    let tau_rc_s = r_on_ohm * c_tot;
    let dt_s = ((tau_in_s + tau_rc_s) / 120.0).max(1e-15);

    let v10 = 0.10 * v_dd_v;
    let v50 = 0.50 * v_dd_v;
    let v90 = 0.90 * v_dd_v;

    let mut t10: Option<f64> = None;
    let mut t50: Option<f64> = None;
    let mut t90: Option<f64> = None;
    let mut energy_j = 0.0_f64;
    let mut prev_v = 0.0_f64;
    let mut prev_t = 0.0_f64;
    let mut prev_p = 0.0_f64;

    for _ in 0..1_000 {
        let t_next = prev_t + dt_s;
        let alpha = (t_next / tau_in_s).clamp(0.0, 1.0);
        let g_pu = alpha / r_on_ohm.max(1.0);
        let g_pd = (1.0 - alpha) / r_on_ohm.max(1.0);
        let stamp = RailNortonStamp {
            label: "drv".into(),
            pin_node: out_idx,
            vdd_node: vdd_idx,
            vss_node: gnd_idx,
            g_pu,
            g_pd,
            g_leak: 1e-12,
        };
        tc.step(&mut st, dt_s, &[stamp], &opts)
            .map_err(|e| e.to_string())?;

        let curr_v = TransientCircuit::node_voltage(&st, out_idx);
        let i_vdd = g_pu * (v_dd_v - curr_v);
        let curr_p = (v_dd_v * i_vdd).max(0.0);
        energy_j += 0.5 * (prev_p + curr_p) * dt_s;

        if t10.is_none() && curr_v >= v10 {
            let f = ((v10 - prev_v) / (curr_v - prev_v).max(1e-12)).clamp(0.0, 1.0);
            t10 = Some(prev_t + f * dt_s);
        }
        if t50.is_none() && curr_v >= v50 {
            let f = ((v50 - prev_v) / (curr_v - prev_v).max(1e-12)).clamp(0.0, 1.0);
            t50 = Some(prev_t + f * dt_s);
        }
        if t90.is_none() && curr_v >= v90 {
            let f = ((v90 - prev_v) / (curr_v - prev_v).max(1e-12)).clamp(0.0, 1.0);
            t90 = Some(prev_t + f * dt_s);
            break;
        }

        prev_v = curr_v;
        prev_t = t_next;
        prev_p = curr_p;
    }

    let t_in_50 = 0.5 * tau_in_s;
    let t_50 = t50.ok_or_else(|| "output never reached 50% Vdd".to_string())?;
    let t_10 = t10.unwrap_or(0.0);
    let t_90 = t90.ok_or_else(|| "output never reached 90% Vdd".to_string())?;

    Ok(NldmSample {
        delay_ps: ((t_50 - t_in_50).max(1e-15)) * 1e12,
        out_slew_ps: ((t_90 - t_10).max(1e-15)) * 1e12,
        energy_j,
    })
}

/// Characterize a full 9x9 NLDM grid at `(corner, v_dd_v, temp_c)` and verify against 4 interior held-out points.
pub fn characterize_cmos_corner(
    v_dd_v: f64,
    r_on_tt_25c_ohm: f64,
    c_int_f: f64,
    corner: CornerName,
    temp_c: f64,
) -> Result<NldmTable, String> {
    if !(-40.0..=125.0).contains(&temp_c) {
        return Err(format!(
            "INSUFFICIENT_MODEL_DATA: temperature {temp_c} C outside [-40, 125] C envelope"
        ));
    }
    let r_eff = corner_effective_r_on(r_on_tt_25c_ohm, corner, temp_c);
    let slews = DEFAULT_SLEWS_PS.to_vec();
    let loads = DEFAULT_LOADS_F.to_vec();

    let mut delay_ps = vec![vec![0.0; loads.len()]; slews.len()];
    let mut out_slew_ps = vec![vec![0.0; loads.len()]; slews.len()];
    let mut energy_j = vec![vec![0.0; loads.len()]; slews.len()];

    for (si, &s) in slews.iter().enumerate() {
        for (ci, &c) in loads.iter().enumerate() {
            let pt = simulate_stage_point(v_dd_v, r_eff, c_int_f, s, c)?;
            delay_ps[si][ci] = pt.delay_ps;
            out_slew_ps[si][ci] = pt.out_slew_ps;
            energy_j[si][ci] = pt.energy_j;
        }
    }

    let mut table = NldmTable {
        corner,
        v_dd_v,
        temp_c,
        r_on_effective_ohm: r_eff,
        input_slews_ps: slews,
        load_caps_f: loads,
        delay_ps,
        out_slew_ps,
        energy_j,
        held_out_max_rel_error_pct: 0.0,
    };

    let held_out = [
        (30.0_f64, 28e-15_f64),
        (160.0_f64, 250e-15_f64),
        (750.0_f64, 2.4e-12_f64),
        (3_500.0_f64, 28e-12_f64),
    ];
    let mut worst_pct = 0.0_f64;
    for &(s, c) in &held_out {
        let interp = table.interpolate_checked(s, c)?;
        let direct = simulate_stage_point(v_dd_v, r_eff, c_int_f, s, c)?;
        let rel_pct =
            ((interp.delay_ps - direct.delay_ps).abs() / direct.delay_ps.max(1e-9)) * 100.0;
        if rel_pct > worst_pct {
            worst_pct = rel_pct;
        }
    }
    table.held_out_max_rel_error_pct = worst_pct;
    Ok(table)
}
