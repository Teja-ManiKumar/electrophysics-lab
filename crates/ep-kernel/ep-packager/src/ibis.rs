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

// ============================================================================
// V3-061: Full Nonlinear IBIS Buffer Model, V-T K-Factor Solver, .ibs Parser
//         & Transient MNA Nonlinear Companion Stamp.
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IbisVtPoint {
    pub time_s: f64,
    pub voltage_v: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IbisWaveformTable {
    pub r_fixture_ohm: f64,
    pub v_fixture_v: f64,
    pub points: Vec<IbisVtPoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IbisRampSpec {
    pub dv_dt_r_v_per_s: f64,
    pub dv_dt_f_v_per_s: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IbisKFactorPoint {
    pub time_s: f64,
    pub k_u: f64,
    pub k_d: f64,
}

/// Complete nonlinear IBIS buffer model including clamps, V-T waveforms, `C_comp`, and package RLC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IbisBufferModel {
    pub model_name: String,
    pub v_dd_v: f64,
    pub c_comp_f: f64,
    pub pkg: PackageParasitics,
    pub pullup_iv: Vec<IbisIvPoint>,
    pub pulldown_iv: Vec<IbisIvPoint>,
    pub power_clamp_iv: Vec<IbisIvPoint>,
    pub gnd_clamp_iv: Vec<IbisIvPoint>,
    pub ramp: IbisRampSpec,
    pub rising_waveforms: Vec<IbisWaveformTable>,
    pub falling_waveforms: Vec<IbisWaveformTable>,
}

fn eval_vt(table: &IbisWaveformTable, t_s: f64) -> f64 {
    if table.points.is_empty() {
        return table.v_fixture_v;
    }
    if t_s <= table.points[0].time_s {
        return table.points[0].voltage_v;
    }
    let last = &table.points[table.points.len() - 1];
    if t_s >= last.time_s {
        return last.voltage_v;
    }
    for w in table.points.windows(2) {
        if t_s >= w[0].time_s && t_s <= w[1].time_s {
            let span = (w[1].time_s - w[0].time_s).max(1e-18);
            let f = (t_s - w[0].time_s) / span;
            return w[0].voltage_v + f * (w[1].voltage_v - w[0].voltage_v);
        }
    }
    last.voltage_v
}

impl IbisBufferModel {
    /// Build a physically realistic CMOS 3.3 V / 1.8 V IBIS buffer with clamps and dual-load V-T waveforms.
    pub fn cmos_reference(
        model_name: impl Into<String>,
        v_dd_v: f64,
        r_on_ohm: f64,
        c_comp_f: f64,
        t_rise_s: f64,
        pkg: PackageParasitics,
    ) -> Result<Self, String> {
        if !v_dd_v.is_finite()
            || v_dd_v <= 0.0
            || !r_on_ohm.is_finite()
            || r_on_ohm <= 0.0
            || !c_comp_f.is_finite()
            || c_comp_f < 0.0
            || !t_rise_s.is_finite()
            || t_rise_s <= 0.0
        {
            return Err("invalid IBIS CMOS reference parameters".into());
        }
        let base = IbisPinModel::cmos_io(
            1,
            "IO",
            PinRole::Output,
            v_dd_v,
            r_on_ohm,
            r_on_ohm,
            c_comp_f,
        );
        // ESD protection clamps (conduct only beyond rails: V < 0 or V > V_dd).
        let mut gnd_clamp_iv = Vec::new();
        let mut power_clamp_iv = Vec::new();
        for k in -6..=6 {
            let v = (k as f64) * 0.25;
            let ig = if v < -0.5 {
                -0.02 * ep_core::det_exp(((-v - 0.5) / 0.12).min(6.0))
            } else {
                0.0
            };
            gnd_clamp_iv.push(IbisIvPoint {
                voltage_v: v,
                current_a: ig,
            });
            // Power clamp indexed by (V_dd - V_out): conducts when V_out > V_dd + 0.5 (i.e. v_rel < -0.5)
            let ip = if v < -0.5 {
                -0.02 * ep_core::det_exp(((-v - 0.5) / 0.12).min(6.0))
            } else {
                0.0
            };
            power_clamp_iv.push(IbisIvPoint {
                voltage_v: v,
                current_a: ip,
            });
        }

        // Generate consistent dual-fixture V-T waveforms from smooth complementary switching ku(t), kd(t)
        // matching the exact I-V tables (so solve_ku_kd_from_vt recovers exact ku, kd in [0, 1]).
        let gen_vt = |rising: bool, v_fix: f64, r_fix: f64| -> IbisWaveformTable {
            let n = 25usize;
            let t_end = 2.0 * t_rise_s;
            let mut pts = Vec::with_capacity(n);
            for i in 0..n {
                let t = (i as f64 / (n - 1) as f64) * t_end;
                let s = 1.0 / (1.0 + ep_core::det_exp(-6.0 * (t / t_rise_s - 0.8)));
                let (ku, kd) = if rising { (s, 1.0 - s) } else { (1.0 - s, s) };
                // Solve KCL: ku*I_pu(V_dd-V) + kd*I_pd(V) + (V - V_fix)/r_fix = 0 by bisection.
                let mut lo = 0.0_f64;
                let mut hi = v_dd_v;
                for _ in 0..48 {
                    let mid = 0.5 * (lo + hi);
                    let f = ku * interp_iv(&base.pullup_iv, v_dd_v - mid)
                        + kd * interp_iv(&base.pulldown_iv, mid)
                        + (mid - v_fix) / r_fix;
                    if f > 0.0 {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                pts.push(IbisVtPoint {
                    time_s: t,
                    voltage_v: 0.5 * (lo + hi),
                });
            }
            IbisWaveformTable {
                r_fixture_ohm: r_fix,
                v_fixture_v: v_fix,
                points: pts,
            }
        };

        let rising_waveforms = vec![gen_vt(true, 0.0, 50.0), gen_vt(true, v_dd_v, 50.0)];
        let falling_waveforms = vec![gen_vt(false, 0.0, 50.0), gen_vt(false, v_dd_v, 50.0)];
        let dv_dt = (0.6 * v_dd_v) / t_rise_s;
        Ok(Self {
            model_name: model_name.into(),
            v_dd_v,
            c_comp_f,
            pkg,
            pullup_iv: base.pullup_iv,
            pulldown_iv: base.pulldown_iv,
            power_clamp_iv,
            gnd_clamp_iv,
            ramp: IbisRampSpec {
                dv_dt_r_v_per_s: dv_dt,
                dv_dt_f_v_per_s: dv_dt,
            },
            rising_waveforms,
            falling_waveforms,
        })
    }

    /// Solve exact IBIS K-factor switching coefficients `(k_u(t), k_d(t))` from two V-T waveform tables.
    pub fn solve_ku_kd_from_vt(&self, rising: bool) -> Result<Vec<IbisKFactorPoint>, String> {
        let wfs = if rising {
            &self.rising_waveforms
        } else {
            &self.falling_waveforms
        };
        if wfs.len() < 2 {
            return Err("IBIS K-factor solve requires at least 2 V-T waveform fixtures".into());
        }
        let wf1 = &wfs[0];
        let wf2 = &wfs[1];
        if wf1.points.is_empty() || wf2.points.is_empty() {
            return Err("IBIS V-T waveform tables must be non-empty".into());
        }
        let mut out = Vec::with_capacity(wf1.points.len());
        for pt in &wf1.points {
            let t = pt.time_s;
            let v1 = pt.voltage_v;
            let v2 = eval_vt(wf2, t);
            let i_pu1 = interp_iv(&self.pullup_iv, self.v_dd_v - v1);
            let i_pd1 = interp_iv(&self.pulldown_iv, v1);
            let i_cl1 = interp_iv(&self.gnd_clamp_iv, v1)
                + interp_iv(&self.power_clamp_iv, self.v_dd_v - v1);
            let rhs1 = (wf1.v_fixture_v - v1) / wf1.r_fixture_ohm.max(1e-6) - i_cl1;

            let i_pu2 = interp_iv(&self.pullup_iv, self.v_dd_v - v2);
            let i_pd2 = interp_iv(&self.pulldown_iv, v2);
            let i_cl2 = interp_iv(&self.gnd_clamp_iv, v2)
                + interp_iv(&self.power_clamp_iv, self.v_dd_v - v2);
            let rhs2 = (wf2.v_fixture_v - v2) / wf2.r_fixture_ohm.max(1e-6) - i_cl2;

            let det = i_pu1 * i_pd2 - i_pu2 * i_pd1;
            let (ku, kd) = if det.abs() > 1e-12 {
                (
                    ((rhs1 * i_pd2 - rhs2 * i_pd1) / det).clamp(0.0, 1.0),
                    ((i_pu1 * rhs2 - i_pu2 * rhs1) / det).clamp(0.0, 1.0),
                )
            } else {
                // Smooth fallback at static endpoints where one driver saturates to zero.
                let s = if rising {
                    (v1 / self.v_dd_v.max(1e-6)).clamp(0.0, 1.0)
                } else {
                    (1.0 - v1 / self.v_dd_v.max(1e-6)).clamp(0.0, 1.0)
                };
                if rising {
                    (s, 1.0 - s)
                } else {
                    (1.0 - s, s)
                }
            };
            out.push(IbisKFactorPoint {
                time_s: t,
                k_u: ku,
                k_d: kd,
            });
        }
        Ok(out)
    }

    /// Evaluate nonlinear driver current `i_out(v_out)` (flowing out of pin into load) and
    /// small-signal output conductance `g_out = -d(i_out)/d(v_out)` for MNA Newton stamping.
    pub fn eval_driver_iv_and_g(&self, v_out: f64, k_u: f64, k_d: f64) -> (f64, f64) {
        let i_at = |v: f64| -> f64 {
            // Pullup pulls current OUT of pin (positive); pulldown sinks current INTO pin (negative).
            -(k_u * interp_iv(&self.pullup_iv, self.v_dd_v - v)
                + k_d * interp_iv(&self.pulldown_iv, v)
                + interp_iv(&self.gnd_clamp_iv, v)
                + interp_iv(&self.power_clamp_iv, self.v_dd_v - v))
        };
        let dv = 1.0e-3_f64;
        let i0 = i_at(v_out);
        let g = (-(i_at(v_out + dv) - i_at(v_out - dv)) / (2.0 * dv)).max(1.0e-6);
        (i0, g)
    }

    /// Serialize to standards-compliant IBIS `.ibs` text format.
    pub fn export_ibs_text(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!(
            "[IBIS Ver] 7.0\n[File Name] {}.ibs\n",
            self.model_name
        ));
        s.push_str(&format!(
            "[Package]\nR_pkg {:.6}\nL_pkg {:.6e}\nC_pkg {:.6e}\n",
            self.pkg.r_pkg_ohm, self.pkg.l_pkg_h, self.pkg.c_pkg_f
        ));
        s.push_str(&format!(
            "[Model] {}\nModel_type I/O\nC_comp {:.6e}\n[Voltage Range] {:.4} {:.4} {:.4}\n",
            self.model_name,
            self.c_comp_f,
            self.v_dd_v,
            self.v_dd_v * 0.9,
            self.v_dd_v * 1.1
        ));
        let dump_iv = |s: &mut String, hdr: &str, pts: &[IbisIvPoint]| {
            s.push_str(&format!("[{hdr}]\n"));
            for p in pts {
                s.push_str(&format!("{:.6} {:.6e}\n", p.voltage_v, p.current_a));
            }
        };
        dump_iv(&mut s, "Pullup", &self.pullup_iv);
        dump_iv(&mut s, "Pulldown", &self.pulldown_iv);
        dump_iv(&mut s, "POWER Clamp", &self.power_clamp_iv);
        dump_iv(&mut s, "GND Clamp", &self.gnd_clamp_iv);
        s.push_str(&format!(
            "[Ramp]\ndV/dt_r {:.6e}/1\ndV/dt_f {:.6e}/1\n",
            self.ramp.dv_dt_r_v_per_s, self.ramp.dv_dt_f_v_per_s
        ));
        for wf in &self.rising_waveforms {
            s.push_str(&format!(
                "[Rising Waveform]\nR_fixture = {:.4}\nV_fixture = {:.4}\n",
                wf.r_fixture_ohm, wf.v_fixture_v
            ));
            for p in &wf.points {
                s.push_str(&format!("{:.6e} {:.6}\n", p.time_s, p.voltage_v));
            }
        }
        for wf in &self.falling_waveforms {
            s.push_str(&format!(
                "[Falling Waveform]\nR_fixture = {:.4}\nV_fixture = {:.4}\n",
                wf.r_fixture_ohm, wf.v_fixture_v
            ));
            for p in &wf.points {
                s.push_str(&format!("{:.6e} {:.6}\n", p.time_s, p.voltage_v));
            }
        }
        s.push_str("[End]\n");
        s
    }

    /// Parse a full IBIS `.ibs` buffer definition fail-closed.
    pub fn parse_ibs_text(src: &str) -> Result<Self, String> {
        let mut model_name = String::new();
        let mut v_dd_v = 0.0_f64;
        let mut c_comp_f = 0.0_f64;
        let mut pkg = PackageParasitics {
            r_pkg_ohm: 0.0,
            l_pkg_h: 0.0,
            c_pkg_f: 0.0,
        };
        let mut pullup_iv = Vec::new();
        let mut pulldown_iv = Vec::new();
        let mut power_clamp_iv = Vec::new();
        let mut gnd_clamp_iv = Vec::new();
        let mut ramp = IbisRampSpec {
            dv_dt_r_v_per_s: 0.0,
            dv_dt_f_v_per_s: 0.0,
        };
        let mut rising_waveforms: Vec<IbisWaveformTable> = Vec::new();
        let mut falling_waveforms: Vec<IbisWaveformTable> = Vec::new();
        let mut section = String::new();
        let mut saw_end = false;

        for raw in src.lines() {
            let line = raw.split('|').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') {
                let Some(end_b) = line.find(']') else {
                    return Err(format!("malformed IBIS section header: '{line}'"));
                };
                let tag = line[1..end_b].trim();
                let rest = line[end_b + 1..].trim();
                if tag.eq_ignore_ascii_case("End") {
                    saw_end = true;
                    break;
                }
                if tag.eq_ignore_ascii_case("Model") {
                    model_name = rest.to_string();
                } else if tag.eq_ignore_ascii_case("Voltage Range") {
                    v_dd_v = rest
                        .split_whitespace()
                        .next()
                        .ok_or("missing Voltage Range")?
                        .parse::<f64>()
                        .map_err(|_| format!("invalid Voltage Range: '{rest}'"))?;
                } else if tag.eq_ignore_ascii_case("Rising Waveform") {
                    rising_waveforms.push(IbisWaveformTable {
                        r_fixture_ohm: 50.0,
                        v_fixture_v: 0.0,
                        points: Vec::new(),
                    });
                } else if tag.eq_ignore_ascii_case("Falling Waveform") {
                    falling_waveforms.push(IbisWaveformTable {
                        r_fixture_ohm: 50.0,
                        v_fixture_v: 0.0,
                        points: Vec::new(),
                    });
                }
                section = tag.to_ascii_lowercase();
                continue;
            }

            let toks: Vec<&str> = line.split_whitespace().collect();
            match section.as_str() {
                "package" if toks.len() >= 2 => {
                    let v = toks[1]
                        .parse::<f64>()
                        .map_err(|_| format!("invalid package value: '{line}'"))?;
                    match toks[0] {
                        "R_pkg" => pkg.r_pkg_ohm = v,
                        "L_pkg" => pkg.l_pkg_h = v,
                        "C_pkg" => pkg.c_pkg_f = v,
                        _ => {}
                    }
                }
                "model" if toks.len() >= 2 && toks[0] == "C_comp" => {
                    c_comp_f = toks[1]
                        .parse::<f64>()
                        .map_err(|_| format!("invalid C_comp: '{line}'"))?;
                }
                "ramp" if toks.len() >= 2 => {
                    let (num_s, den_s) = toks[1].split_once('/').unwrap_or((toks[1], "1"));
                    let dv = num_s
                        .parse::<f64>()
                        .map_err(|_| format!("invalid ramp dV: '{line}'"))?;
                    let dt = den_s
                        .parse::<f64>()
                        .map_err(|_| format!("invalid ramp dt: '{line}'"))?;
                    let slope = dv / dt.max(1e-18);
                    if toks[0] == "dV/dt_r" {
                        ramp.dv_dt_r_v_per_s = slope;
                    } else if toks[0] == "dV/dt_f" {
                        ramp.dv_dt_f_v_per_s = slope;
                    }
                }
                "pullup" | "pulldown" | "power clamp" | "gnd clamp" if toks.len() >= 2 => {
                    let v = toks[0]
                        .parse::<f64>()
                        .map_err(|_| format!("invalid I-V voltage: '{line}'"))?;
                    let i = toks[1]
                        .parse::<f64>()
                        .map_err(|_| format!("invalid I-V current: '{line}'"))?;
                    let pt = IbisIvPoint {
                        voltage_v: v,
                        current_a: i,
                    };
                    match section.as_str() {
                        "pullup" => pullup_iv.push(pt),
                        "pulldown" => pulldown_iv.push(pt),
                        "power clamp" => power_clamp_iv.push(pt),
                        _ => gnd_clamp_iv.push(pt),
                    }
                }
                "rising waveform" | "falling waveform" => {
                    let wf = if section == "rising waveform" {
                        rising_waveforms.last_mut()
                    } else {
                        falling_waveforms.last_mut()
                    }
                    .ok_or("waveform data without header")?;
                    if let Some((lhs, rhs)) = line.split_once('=') {
                        let val = rhs
                            .trim()
                            .parse::<f64>()
                            .map_err(|_| format!("invalid fixture param: '{line}'"))?;
                        match lhs.trim() {
                            "R_fixture" => wf.r_fixture_ohm = val,
                            "V_fixture" => wf.v_fixture_v = val,
                            _ => {}
                        }
                    } else if toks.len() >= 2 {
                        let t = toks[0]
                            .parse::<f64>()
                            .map_err(|_| format!("invalid V-T time: '{line}'"))?;
                        let v = toks[1]
                            .parse::<f64>()
                            .map_err(|_| format!("invalid V-T voltage: '{line}'"))?;
                        wf.points.push(IbisVtPoint {
                            time_s: t,
                            voltage_v: v,
                        });
                    }
                }
                _ => {}
            }
        }

        if !saw_end
            || model_name.is_empty()
            || v_dd_v <= 0.0
            || pullup_iv.is_empty()
            || pulldown_iv.is_empty()
        {
            return Err("incomplete or malformed IBIS file (missing [End], [Model], [Voltage Range], or [Pullup]/[Pulldown])".into());
        }
        Ok(Self {
            model_name,
            v_dd_v,
            c_comp_f,
            pkg,
            pullup_iv,
            pulldown_iv,
            power_clamp_iv,
            gnd_clamp_iv,
            ramp,
            rising_waveforms,
            falling_waveforms,
        })
    }
}
