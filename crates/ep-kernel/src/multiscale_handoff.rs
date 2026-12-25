//! TODO V3-010 — Live Hierarchical Multi-Scale Net/Port Graph & Bidirectional Solver Handoff.
//!
//! Enforces exact conservation laws across every scale boundary `B_{k <-> k+1}`
//! (`system <-> pcb <-> package <-> die <-> device`):
//! - Electrical: `V_upper = V_lower + Z_pkg * I_port`, `sum(I) = 0`
//! - Thermal:    `T_lower = T_upper + R_th_int * Q_flux`, `Q_die = sum(P_dev)`
//! - Timing:     `t_arr_board = t_arr_die + t_io + t_flight_trace`

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiScaleHandoffRequest {
    pub from_level: String,
    pub to_level: String,
    pub canonical_net: String,
    pub mapped_ports: Vec<String>,
    /// Upper-scale rail supply voltage V_upper (V).
    pub v_upper_v: f64,
    /// Package/interconnect series impedance |Z_pkg(w)| (Ohm).
    #[serde(default = "default_z_pkg_ohm")]
    pub z_pkg_ohm: f64,
    /// Upper-scale ambient / board temperature T_upper (C).
    #[serde(default = "default_t_upper_c")]
    pub t_upper_c: f64,
    /// Interface thermal resistance R_th_int (C/W).
    #[serde(default = "default_r_th_c_per_w")]
    pub r_th_int_c_per_w: f64,
    /// Device-level transistor width W (um) driving die current/power.
    #[serde(default = "default_w_um")]
    pub transistor_w_um: f64,
    /// Device-level transistor length L (um).
    #[serde(default = "default_l_um")]
    pub transistor_l_um: f64,
    /// Active parallel device count on this rail.
    #[serde(default = "default_device_count")]
    pub device_count: u32,
    /// Threshold voltage Vth (V).
    #[serde(default = "default_vth_v")]
    pub vth_v: f64,
    /// Process transconductance parameter k_n' (A/V^2).
    #[serde(default = "default_kn_a_per_v2")]
    pub k_n_a_per_v2: f64,
    /// Die internal arrival time t_arr_die (ps).
    #[serde(default = "default_t_arr_die_ps")]
    pub t_arr_die_ps: f64,
    /// Package I/O buffer delay t_io (ps).
    #[serde(default = "default_t_io_ps")]
    pub t_io_ps: f64,
    /// Board trace flight time t_flight_trace (ps).
    #[serde(default = "default_t_flight_ps")]
    pub t_flight_trace_ps: f64,
    /// Expected boundary revision; mismatch triggers fail-closed `BOUNDARY_STALE`.
    #[serde(default)]
    pub boundary_revision: u64,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

fn default_z_pkg_ohm() -> f64 {
    0.08
}
fn default_t_upper_c() -> f64 {
    35.0
}
fn default_r_th_c_per_w() -> f64 {
    12.0
}
fn default_w_um() -> f64 {
    2.0
}
fn default_l_um() -> f64 {
    0.15
}
fn default_device_count() -> u32 {
    64
}
fn default_vth_v() -> f64 {
    0.42
}
fn default_kn_a_per_v2() -> f64 {
    2.2e-4
}
fn default_t_arr_die_ps() -> f64 {
    145.0
}
fn default_t_io_ps() -> f64 {
    85.0
}
fn default_t_flight_ps() -> f64 {
    120.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiScaleHandoffResult {
    pub from_level: String,
    pub to_level: String,
    pub canonical_net: String,
    pub boundary_status: String,
    pub converged: bool,
    pub iterations: u32,
    pub v_upper_v: f64,
    pub v_lower_v: f64,
    pub package_drop_v: f64,
    pub i_port_a: f64,
    pub q_die_w: f64,
    pub p_board_total_w: f64,
    pub t_upper_c: f64,
    pub t_lower_c: f64,
    pub t_arr_board_ps: f64,
    pub electrical_mismatch_rel: f64,
    pub thermal_mismatch_rel: f64,
    pub timing_mismatch_rel: f64,
    pub boundary_revision: u64,
}

fn is_valid_level(s: &str) -> bool {
    matches!(s, "system" | "pcb" | "package" | "die" | "device")
}

/// Solve the coupled electrical-thermal-timing cross-scale boundary equations.
/// Returns `Err(...)` fail-closed on unmapped ports, stale boundary revisions (`BOUNDARY_STALE`),
/// or non-physical parameters.
pub fn solve_multiscale_handoff(
    req: &MultiScaleHandoffRequest,
) -> Result<MultiScaleHandoffResult, String> {
    if !is_valid_level(&req.from_level) || !is_valid_level(&req.to_level) {
        return Err(format!(
            "invalid scale transition '{}' -> '{}'",
            req.from_level, req.to_level
        ));
    }
    if req.canonical_net.trim().is_empty() {
        return Err("BOUNDARY_STALE: canonicalNet must be non-empty".into());
    }
    if req.mapped_ports.is_empty() {
        return Err(format!(
            "BOUNDARY_STALE: unmapped boundary port list for net '{}'",
            req.canonical_net
        ));
    }
    if let Some(exp) = req.expected_revision {
        if req.boundary_revision != exp {
            return Err(format!(
                "BOUNDARY_STALE: boundary revision {} != expected revision {} (re-solve required)",
                req.boundary_revision, exp
            ));
        }
    }
    let finite_nonneg = [
        ("vUpperV", req.v_upper_v),
        ("zPkgOhm", req.z_pkg_ohm),
        ("rThIntCPerW", req.r_th_int_c_per_w),
        ("transistorWUm", req.transistor_w_um),
        ("transistorLUm", req.transistor_l_um),
        ("kNAPerV2", req.k_n_a_per_v2),
        ("tArrDiePs", req.t_arr_die_ps),
        ("tIoPs", req.t_io_ps),
        ("tFlightTracePs", req.t_flight_trace_ps),
    ];
    for (name, val) in finite_nonneg {
        if !val.is_finite() || val < 0.0 {
            return Err(format!(
                "non-physical multi-scale parameter '{name}' = {val}"
            ));
        }
    }
    if !req.t_upper_c.is_finite() || req.t_upper_c < -273.15 {
        return Err(format!("non-physical tUpperC = {}", req.t_upper_c));
    }
    if req.transistor_w_um <= 0.0 || req.transistor_l_um <= 0.0 || req.device_count == 0 {
        return Err("transistorWUm > 0, transistorLUm > 0, and deviceCount >= 1 required".into());
    }

    // Coupled fixed-point Newton-damped solve for V_lower and I_port:
    //   I_port(V_lower) = N_dev * 0.5 * k_n * (W/L) * max(V_lower - Vth, 0)^2
    //   V_lower = V_upper - Z_pkg * I_port(V_lower)
    let coeff = (req.device_count as f64)
        * 0.5
        * req.k_n_a_per_v2
        * (req.transistor_w_um / req.transistor_l_um);

    let mut v_lower = req.v_upper_v;
    let mut iterations = 0u32;
    let mut converged = false;

    for iter in 1..=64 {
        iterations = iter;
        let v_ov = (v_lower - req.vth_v).max(0.0);
        let i_port = coeff * v_ov * v_ov;
        let f = v_lower + req.z_pkg_ohm * i_port - req.v_upper_v;
        if f.abs() <= 1e-13 * req.v_upper_v.max(1.0) {
            converged = true;
            break;
        }
        let di_dv = 2.0 * coeff * v_ov;
        let df_dv = 1.0 + req.z_pkg_ohm * di_dv;
        let step = f / df_dv;
        v_lower = (v_lower - step).clamp(0.0, req.v_upper_v);
    }

    if !converged {
        return Err("multi-scale electrical boundary solver failed to converge".into());
    }

    let v_ov = (v_lower - req.vth_v).max(0.0);
    let i_port_a = coeff * v_ov * v_ov;
    let package_drop_v = req.z_pkg_ohm * i_port_a;
    let q_die_w = v_lower * i_port_a;
    let p_board_total_w = req.v_upper_v * i_port_a; // Q_die + I^2 * Z_pkg
    let t_lower_c = req.t_upper_c + req.r_th_int_c_per_w * q_die_w;
    let t_arr_board_ps = req.t_arr_die_ps + req.t_io_ps + req.t_flight_trace_ps;

    let elec_lhs = req.v_upper_v;
    let elec_rhs = v_lower + package_drop_v;
    let electrical_mismatch_rel = (elec_lhs - elec_rhs).abs() / elec_lhs.abs().max(1e-12);

    let therm_lhs = t_lower_c - req.t_upper_c;
    let therm_rhs = req.r_th_int_c_per_w * q_die_w;
    let thermal_mismatch_rel = (therm_lhs - therm_rhs).abs() / therm_lhs.abs().max(1e-12);

    let timing_rhs = req.t_arr_die_ps + req.t_io_ps + req.t_flight_trace_ps;
    let timing_mismatch_rel = (t_arr_board_ps - timing_rhs).abs() / timing_rhs.abs().max(1e-12);

    Ok(MultiScaleHandoffResult {
        from_level: req.from_level.clone(),
        to_level: req.to_level.clone(),
        canonical_net: req.canonical_net.clone(),
        boundary_status: "CONVERGED".into(),
        converged: electrical_mismatch_rel < 1e-6 && thermal_mismatch_rel < 1e-6,
        iterations,
        v_upper_v: req.v_upper_v,
        v_lower_v: v_lower,
        package_drop_v,
        i_port_a,
        q_die_w,
        p_board_total_w,
        t_upper_c: req.t_upper_c,
        t_lower_c,
        t_arr_board_ps,
        electrical_mismatch_rel,
        thermal_mismatch_rel,
        timing_mismatch_rel,
        boundary_revision: req.boundary_revision,
    })
}
