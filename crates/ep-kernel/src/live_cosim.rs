//! Track 4A — Mixed-Signal Co-Simulation Bridge (`ep-avr` & Verilog-2005 RTL -> `ep-mixed` + `ep-circuit` + thermal).
//! Shared identically across native Tauri IPC and `ep-kernel-wasm`.

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_avr::asm::*;
use ep_avr::regs::*;
use ep_avr::{Atmega328p, PinElectricalMode, PortId};
use ep_circuit::{Netlist, TransientCircuit, TransientOptions};
use ep_logic::{
    run_logic, synthesize_verilog, LogicValue, RunOptions, SynthSummary, VerilogSynthOptions,
};
use ep_mixed::{DacPinConfig, MixedLogicLevel, MixedScheduler, SoaPinLimits, WaveformSample};
use serde::Serialize;

pub fn default_driver_kind() -> String {
    "avr_pwm".to_string()
}
pub fn default_avr_port() -> String {
    "PD6".to_string()
}
pub fn default_pwm_duty() -> u8 {
    127
}
pub fn default_avr_cycles() -> u64 {
    3_840
}
pub fn default_rtl_clock_ps() -> u64 {
    20_000
}
pub fn default_cosim_end_ps() -> u64 {
    0
}
pub fn default_vdd_5v() -> f64 {
    5.0
}
pub fn default_load_topology() -> String {
    "rc_lowpass".to_string()
}
pub fn default_r_1k() -> f64 {
    1_000.0
}
pub fn default_c_47nf() -> f64 {
    47e-9
}
pub fn default_l_100uh() -> f64 {
    100e-6
}
pub fn default_ambient_c() -> f64 {
    25.0
}
pub fn default_r_theta() -> f64 {
    65.0
}
pub fn default_c_thermal() -> f64 {
    0.02
}

const DEFAULT_RTL_VERILOG: &str = "\
module clk_div2(input clk, output reg q);
  always @(posedge clk) begin
    q <= ~q;
  end
endmodule
";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CosimSamplePoint {
    time_ps: u64,
    v_drv_v: f64,
    v_out_v: f64,
    i_pin_ma: f64,
    power_mw: f64,
    temp_c: f64,
}

fn parse_avr_pin(spec: &str) -> Result<(PortId, u8), String> {
    let s = spec.trim().to_ascii_uppercase();
    let bytes = s.as_bytes();
    if bytes.len() != 3 || bytes[0] != b'P' {
        return Err(format!(
            "unsupported avrPort '{spec}' (expected PB0..PB7, PC0..PC6, or PD0..PD7)"
        ));
    }
    let bit = bytes[2].wrapping_sub(b'0');
    let port = match bytes[1] {
        b'B' if bit <= 7 => PortId::B,
        b'C' if bit <= 6 => PortId::C,
        b'D' if bit <= 7 => PortId::D,
        _ => {
            return Err(format!(
                "unsupported avrPort '{spec}' (expected PB0..PB7, PC0..PC6, or PD0..PD7)"
            ))
        }
    };
    Ok((port, bit))
}

fn decimate_indices(len: usize, max_points: usize) -> Vec<usize> {
    if len <= max_points || max_points < 2 {
        return (0..len).collect();
    }
    let step = ((len - 1) as f64) / ((max_points - 1) as f64);
    (0..max_points)
        .map(|i| (((i as f64) * step).round() as usize).min(len - 1))
        .collect()
}

fn build_analog_load(
    load_topology: &str,
    vdd_v: f64,
    r_ohm: f64,
    c_f: f64,
    l_h: f64,
) -> Result<TransientCircuit, String> {
    match load_topology {
        "rc_lowpass" => {
            let mut nl = Netlist::new(&["gnd", "vdd", "drv_pin", "v_out"]);
            nl.add_v_source("vdd", "gnd", vdd_v, "Vdd");
            nl.add_resistor("drv_pin", "v_out", r_ohm, "R_series");
            let mut tc = TransientCircuit::new(nl);
            tc.add_capacitor("v_out", "gnd", c_f, Some(0.0), "C_load")
                .map_err(|e| e.to_string())?;
            Ok(tc)
        }
        "rc_divider" => {
            let mut nl = Netlist::new(&["gnd", "vdd", "drv_pin", "v_out"]);
            nl.add_v_source("vdd", "gnd", vdd_v, "Vdd");
            nl.add_resistor("drv_pin", "v_out", r_ohm, "R_series");
            nl.add_resistor("v_out", "gnd", r_ohm * 2.0, "R_bleed");
            let mut tc = TransientCircuit::new(nl);
            tc.add_capacitor("v_out", "gnd", c_f, Some(0.0), "C_load")
                .map_err(|e| e.to_string())?;
            Ok(tc)
        }
        "rl_inductive" => {
            let mut nl = Netlist::new(&["gnd", "vdd", "drv_pin", "v_out"]);
            nl.add_v_source("vdd", "gnd", vdd_v, "Vdd");
            nl.add_resistor("drv_pin", "v_out", r_ohm, "R_series");
            let mut tc = TransientCircuit::new(nl);
            tc.add_inductor("v_out", "gnd", l_h, 0.5, Some(0.0), "L_load")
                .map_err(|e| e.to_string())?;
            Ok(tc)
        }
        other => Err(format!(
            "unsupported loadTopology '{other}' (expected rc_lowpass|rc_divider|rl_inductive)"
        )),
    }
}

fn summarize_waveforms(
    samples: &[WaveformSample],
    drv_idx: usize,
    out_idx: usize,
    r_ohm: f64,
    ambient_temp_c: f64,
    r_theta_c_per_w: f64,
    c_thermal_j_per_c: f64,
) -> (Vec<CosimSamplePoint>, serde_json::Value) {
    if samples.is_empty() {
        return (
            Vec::new(),
            serde_json::json!({
                "vDrvMinV": 0.0,
                "vDrvMaxV": 0.0,
                "vOutMinV": 0.0,
                "vOutMaxV": 0.0,
                "vOutMeanV": 0.0,
                "vOutRippleV": 0.0,
                "steadyWindowMeanV": 0.0,
                "peakPinCurrentMa": 0.0,
                "rmsLoadCurrentMa": 0.0,
                "meanPowerMw": 0.0,
                "peakPowerMw": 0.0,
                "ambientTempC": ambient_temp_c,
                "peakTransientTempC": ambient_temp_c,
                "steadyStateTempC": ambient_temp_c,
                "thermalMarginC": 125.0 - ambient_temp_c,
            }),
        );
    }

    let r_on_est_ohm = 25.0;
    let mut t_c = ambient_temp_c;
    let mut prev_ps = samples[0].time_ps;

    let mut v_drv_min = f64::INFINITY;
    let mut v_drv_max = f64::NEG_INFINITY;
    let mut v_out_min = f64::INFINITY;
    let mut v_out_max = f64::NEG_INFINITY;
    let mut peak_i_pin_a = 0.0_f64;
    let mut peak_power_w = 0.0_f64;
    let mut peak_temp_c = ambient_temp_c;

    let mut total_dt = 0.0_f64;
    let mut integral_v_out = 0.0_f64;
    let mut integral_i_sq = 0.0_f64;
    let mut integral_power = 0.0_f64;

    let t_end = samples.last().map(|s| s.time_ps).unwrap_or(0);
    let steady_start_ps = t_end.saturating_mul(3) / 4;
    let mut steady_min = f64::INFINITY;
    let mut steady_max = f64::NEG_INFINITY;
    let mut steady_sum = 0.0_f64;
    let mut steady_count = 0usize;

    let mut full_points: Vec<CosimSamplePoint> = Vec::with_capacity(samples.len());
    for s in samples {
        let v_drv = s.node_voltages.get(drv_idx).copied().unwrap_or(0.0);
        let v_out = s.node_voltages.get(out_idx).copied().unwrap_or(0.0);
        let i_pin = s.dac_currents_a.first().copied().unwrap_or(0.0);
        let i_load = (v_drv - v_out) / r_ohm;
        let p_load = (v_drv - v_out) * i_load;
        let p_pin = i_pin * i_pin * r_on_est_ohm;
        let p_total = p_load.abs() + p_pin;

        let dt_s = s.time_ps.saturating_sub(prev_ps) as f64 * 1e-12;
        prev_ps = s.time_ps;
        if dt_s > 0.0 {
            let denom = 1.0 + dt_s / (r_theta_c_per_w * c_thermal_j_per_c);
            t_c = (t_c + (dt_s / c_thermal_j_per_c) * (p_total + ambient_temp_c / r_theta_c_per_w))
                / denom;
            total_dt += dt_s;
            integral_v_out += v_out * dt_s;
            integral_i_sq += i_load * i_load * dt_s;
            integral_power += p_total * dt_s;
        }

        v_drv_min = v_drv_min.min(v_drv);
        v_drv_max = v_drv_max.max(v_drv);
        v_out_min = v_out_min.min(v_out);
        v_out_max = v_out_max.max(v_out);
        peak_i_pin_a = peak_i_pin_a.max(i_pin.abs());
        peak_power_w = peak_power_w.max(p_total);
        peak_temp_c = peak_temp_c.max(t_c);

        if s.time_ps >= steady_start_ps {
            steady_min = steady_min.min(v_out);
            steady_max = steady_max.max(v_out);
            steady_sum += v_out;
            steady_count += 1;
        }

        full_points.push(CosimSamplePoint {
            time_ps: s.time_ps,
            v_drv_v: v_drv,
            v_out_v: v_out,
            i_pin_ma: i_pin * 1_000.0,
            power_mw: p_total * 1_000.0,
            temp_c: t_c,
        });
    }

    let mean_v_out = if total_dt > 0.0 {
        integral_v_out / total_dt
    } else {
        full_points.last().map(|p| p.v_out_v).unwrap_or(0.0)
    };
    let rms_i_load = if total_dt > 0.0 {
        (integral_i_sq / total_dt).sqrt()
    } else {
        0.0
    };
    let mean_power_w = if total_dt > 0.0 {
        integral_power / total_dt
    } else {
        peak_power_w
    };
    let steady_mean = if steady_count > 0 {
        steady_sum / (steady_count as f64)
    } else {
        mean_v_out
    };
    let ripple_v = if steady_count > 0 && steady_max.is_finite() && steady_min.is_finite() {
        (steady_max - steady_min).max(0.0)
    } else {
        (v_out_max - v_out_min).max(0.0)
    };
    let steady_temp_c = ambient_temp_c + mean_power_w * r_theta_c_per_w;

    let idxs = decimate_indices(full_points.len(), 200);
    let decimated: Vec<CosimSamplePoint> =
        idxs.into_iter().map(|i| full_points[i].clone()).collect();

    let metrics = serde_json::json!({
        "vDrvMinV": v_drv_min,
        "vDrvMaxV": v_drv_max,
        "vOutMinV": v_out_min,
        "vOutMaxV": v_out_max,
        "vOutMeanV": mean_v_out,
        "vOutRippleV": ripple_v,
        "steadyWindowMeanV": steady_mean,
        "peakPinCurrentMa": peak_i_pin_a * 1_000.0,
        "rmsLoadCurrentMa": rms_i_load * 1_000.0,
        "meanPowerMw": mean_power_w * 1_000.0,
        "peakPowerMw": peak_power_w * 1_000.0,
        "ambientTempC": ambient_temp_c,
        "peakTransientTempC": peak_temp_c,
        "steadyStateTempC": steady_temp_c,
        "thermalMarginC": 125.0 - steady_temp_c,
    });
    (decimated, metrics)
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_mixed_signal_cosim(
    req: &LiveRequest,
    backend: &str,
    driver_kind: &str,
    intel_hex: Option<&str>,
    avr_port: &str,
    pwm_duty: u8,
    avr_cycles: u64,
    verilog_source: Option<&str>,
    rtl_output_pin: Option<&str>,
    clock_period_ps: u64,
    end_ps_override: u64,
    vdd_v: f64,
    load_topology: &str,
    r_ohm: f64,
    c_f: f64,
    l_h: f64,
    ambient_temp_c: f64,
    r_theta_c_per_w: f64,
    c_thermal_j_per_c: f64,
) -> LiveResponse {
    if !vdd_v.is_finite()
        || !(0.5..=24.0).contains(&vdd_v)
        || !r_ohm.is_finite()
        || !(1.0..=1e7).contains(&r_ohm)
        || !c_f.is_finite()
        || !(1e-15..=1.0).contains(&c_f)
        || !l_h.is_finite()
        || !(1e-9..=1.0).contains(&l_h)
        || !ambient_temp_c.is_finite()
        || !(-40.0..=125.0).contains(&ambient_temp_c)
        || !r_theta_c_per_w.is_finite()
        || !(0.1..=500.0).contains(&r_theta_c_per_w)
        || !c_thermal_j_per_c.is_finite()
        || !(1e-6..=100.0).contains(&c_thermal_j_per_c)
    {
        return LiveResponse::refused(
            req,
            backend,
            "non-physical co-simulation parameters refused fail-closed".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let tc = match build_analog_load(load_topology, vdd_v, r_ohm, c_f, l_h) {
        Ok(c) => c,
        Err(msg) => {
            return LiveResponse::refused(req, backend, msg, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };

    let vdd_idx = tc.node_index("vdd").unwrap();
    let gnd_idx = tc.node_index("gnd").unwrap();
    let drv_idx = tc.node_index("drv_pin").unwrap();
    let out_idx = tc.node_index("v_out").unwrap();

    let mut sched = MixedScheduler::new(tc, TransientOptions::default(), SoaPinLimits::default());
    let mut digital_edges: u64 = 0;
    let pin_name: String;
    let mut module_name: Option<String> = None;
    let mut rtl_summary: Option<SynthSummary> = None;
    let mut available_rtl_probes: Vec<String> = Vec::new();
    let mut flash_sha256: Option<String> = None;
    let sim_end_ps: u64;

    match driver_kind {
        "avr_pwm" | "avr_hex" => {
            if avr_cycles == 0 || avr_cycles > 20_000 {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("avrCycles={avr_cycles} outside interactive [1, 20_000] budget"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
            let (port_id, bit) = match parse_avr_pin(avr_port) {
                Ok(p) => p,
                Err(msg) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        msg,
                        ProvenanceBadge::SimulatedPhysicsModel,
                    )
                }
            };
            pin_name = if driver_kind == "avr_hex" {
                avr_port.trim().to_ascii_uppercase()
            } else {
                "PD6".to_string()
            };

            let mut mcu = Atmega328p::new(16_000_000);
            if driver_kind == "avr_hex" {
                let hex = match intel_hex {
                    Some(h) if !h.trim().is_empty() => h,
                    _ => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            "avr_hex mode requires non-empty intelHex firmware".to_string(),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        )
                    }
                };
                match mcu.load_intel_hex(hex) {
                    Ok(img) => flash_sha256 = Some(img.sha256),
                    Err(err) => {
                        return LiveResponse::refused(
                            req,
                            backend,
                            format!("{err}"),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        )
                    }
                }
            } else {
                // Fast PWM non-inverting on OC0A (PD6), prescaler=1 -> 62.5 kHz (16 us period)
                let prog = vec![
                    ldi(16, 1 << 6),
                    io_out((DDRD - 0x20) as u8, 16),
                    ldi(16, pwm_duty),
                    io_out((OCR0A - 0x20) as u8, 16),
                    ldi(16, 0x83),
                    io_out((TCCR0A - 0x20) as u8, 16),
                    ldi(16, 0x01),
                    io_out((TCCR0B - 0x20) as u8, 16),
                    rjmp(-1),
                ];
                mcu.load_words(0, &prog);
            }

            let ps_per_cycle: u64 = 62_500; // 16 MHz -> 62.5 ns/cycle
            let max_avr_ps = avr_cycles.saturating_mul(ps_per_cycle);
            sim_end_ps = if end_ps_override > 0 {
                end_ps_override.min(max_avr_ps)
            } else {
                max_avr_ps
            };
            sched.max_analog_step_ps = (sim_end_ps / 160).clamp(500, 2_000_000);

            let mut dac = DacPinConfig::cmos_5v("cosim_drv", drv_idx, vdd_idx, gnd_idx);
            dac.tau_rise_ps = 5_000;
            if let Err(err) = sched.add_dac_pin(dac, MixedLogicLevel::Digit(0)) {
                return LiveResponse::refused(
                    req,
                    backend,
                    err.to_string(),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
            if let Err(err) = sched.initialize() {
                return LiveResponse::refused(
                    req,
                    backend,
                    err.to_string(),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }

            let (watch_port, watch_bit) = if driver_kind == "avr_pwm" {
                (PortId::D, 6)
            } else {
                (port_id, bit)
            };
            let mut last_level = MixedLogicLevel::Digit(0);
            while mcu.cycles < avr_cycles {
                if let Err(err) = mcu.step() {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("AVR step failed: {err}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    );
                }
                let t_ps = mcu.cycles.saturating_mul(ps_per_cycle);
                if t_ps > sim_end_ps {
                    break;
                }
                let next_lvl = match mcu.pin_electrical_mode(watch_port, watch_bit) {
                    PinElectricalMode::OutputHigh { .. } => MixedLogicLevel::Digit(1),
                    PinElectricalMode::OutputLow { .. } => MixedLogicLevel::Digit(0),
                    _ => MixedLogicLevel::HighZ,
                };
                if next_lvl != last_level {
                    last_level = next_lvl;
                    digital_edges += 1;
                    if let Err(err) = sched.schedule_dac_level(t_ps, "cosim_drv", next_lvl) {
                        return LiveResponse::refused(
                            req,
                            backend,
                            err.to_string(),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                }
            }
        }
        "verilog_rtl" => {
            if !(100..=5_000_000).contains(&clock_period_ps) {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("clockPeriodPs={clock_period_ps} outside [100, 5_000_000] ps"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
            let src = verilog_source
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(DEFAULT_RTL_VERILOG);
            let rtl = match synthesize_verilog(
                src,
                VerilogSynthOptions {
                    clock_period_ps,
                    gate_delay_ps: 25,
                    t_setup_ps: 10,
                    t_hold_ps: 5,
                    tco_ps: 10,
                    ..Default::default()
                },
            ) {
                Ok(r) => r,
                Err(err) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        err.to_string(),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    )
                }
            };

            let default_end = clock_period_ps.saturating_mul(8).min(20_000_000);
            sim_end_ps = if end_ps_override > 0 {
                end_ps_override.min(20_000_000)
            } else {
                default_end
            };
            let run = match run_logic(
                &rtl.diagram,
                RunOptions {
                    max_events: 50_000,
                    max_ticks: sim_end_ps,
                },
            ) {
                Ok(r) => r,
                Err(err) => {
                    return LiveResponse::refused(
                        req,
                        backend,
                        format!("{err}"),
                        ProvenanceBadge::SimulatedPhysicsModel,
                    )
                }
            };

            available_rtl_probes = run.probes.iter().map(|(_, p)| p.label.clone()).collect();
            let chosen_probe =
                if let Some(req_pin) = rtl_output_pin.filter(|s| !s.trim().is_empty()) {
                    match run.probes.iter().find(|(id, p)| {
                        p.label == req_pin || id == req_pin || id == &format!("P_{req_pin}")
                    }) {
                        Some((_, p)) => p,
                        None => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                format!(
                                    "rtlOutputPin '{req_pin}' not found (available: {})",
                                    available_rtl_probes.join(", ")
                                ),
                                ProvenanceBadge::SimulatedPhysicsModel,
                            )
                        }
                    }
                } else {
                    match run
                        .probes
                        .iter()
                        .find(|(_, p)| {
                            let lower = p.label.to_ascii_lowercase();
                            lower != "clk" && lower != "clock" && lower != "rst" && lower != "rst_n"
                        })
                        .or_else(|| run.probes.first())
                    {
                        Some((_, p)) => p,
                        None => {
                            return LiveResponse::refused(
                                req,
                                backend,
                                "synthesized Verilog module exposed no observable output probes"
                                    .to_string(),
                                ProvenanceBadge::SimulatedPhysicsModel,
                            )
                        }
                    }
                };

            pin_name = chosen_probe.label.clone();
            module_name = Some(rtl.module_name);
            rtl_summary = Some(rtl.summary);

            let initial_lvl = match chosen_probe
                .values
                .first()
                .copied()
                .unwrap_or(LogicValue::Digit(0))
            {
                LogicValue::Digit(0) => MixedLogicLevel::Digit(0),
                LogicValue::Digit(_) => MixedLogicLevel::Digit(1),
                LogicValue::Z => MixedLogicLevel::HighZ,
            };

            sched.max_analog_step_ps = (sim_end_ps / 160).clamp(50, 200_000);
            let mut dac = DacPinConfig::cmos_5v("cosim_drv", drv_idx, vdd_idx, gnd_idx);
            dac.tau_rise_ps = (clock_period_ps / 40).clamp(50, 2_000);
            if let Err(err) = sched.add_dac_pin(dac, initial_lvl) {
                return LiveResponse::refused(
                    req,
                    backend,
                    err.to_string(),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
            if let Err(err) = sched.initialize() {
                return LiveResponse::refused(
                    req,
                    backend,
                    err.to_string(),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }

            let mut last_lvl = initial_lvl;
            for (&t_ps, &val) in chosen_probe.times.iter().zip(chosen_probe.values.iter()) {
                if t_ps > sim_end_ps {
                    break;
                }
                let next_lvl = match val {
                    LogicValue::Digit(0) => MixedLogicLevel::Digit(0),
                    LogicValue::Digit(_) => MixedLogicLevel::Digit(1),
                    LogicValue::Z => MixedLogicLevel::HighZ,
                };
                if next_lvl != last_lvl {
                    last_lvl = next_lvl;
                    digital_edges += 1;
                    if let Err(err) = sched.schedule_dac_level(t_ps, "cosim_drv", next_lvl) {
                        return LiveResponse::refused(
                            req,
                            backend,
                            err.to_string(),
                            ProvenanceBadge::SimulatedPhysicsModel,
                        );
                    }
                }
            }
        }
        other => {
            return LiveResponse::refused(
                req,
                backend,
                format!("unsupported driverKind '{other}' (expected avr_pwm|avr_hex|verilog_rtl)"),
                ProvenanceBadge::SimulatedPhysicsModel,
            )
        }
    }

    match sched.run_until(sim_end_ps) {
        Ok(summary) => {
            let total_samples = summary.samples.len();
            let (samples, metrics) = summarize_waveforms(
                &summary.samples,
                drv_idx,
                out_idx,
                r_ohm,
                ambient_temp_c,
                r_theta_c_per_w,
                c_thermal_j_per_c,
            );
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-mixed/track4a-cosim-v10",
                None,
                serde_json::json!({
                    "driverKind": driver_kind,
                    "loadTopology": load_topology,
                    "pinName": pin_name,
                    "moduleName": module_name,
                    "rtlSummary": rtl_summary,
                    "availableRtlProbes": available_rtl_probes,
                    "flashSha256": flash_sha256,
                    "endPs": summary.end_ps,
                    "digitalEdges": digital_edges,
                    "analogSteps": summary.analog_steps,
                    "digitalEvents": summary.digital_events,
                    "thresholdRollbacks": summary.threshold_rollbacks,
                    "waveformSha256": summary.waveform_sha256,
                    "soaViolations": summary.soa_violations,
                    "thermalFlags": summary.thermal_flags,
                    "totalSamples": total_samples,
                    "metrics": metrics,
                    "samples": samples,
                }),
            )
        }
        Err(err) => LiveResponse::refused(
            req,
            backend,
            format!("{err}"),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}

#[cfg(test)]
mod track4a_cosim_tests {
    use crate::live::dispatch_json;

    fn call(payload: serde_json::Value) -> serde_json::Value {
        let req = serde_json::json!({
            "version": "ep-kernel/live/1",
            "requestId": "track4a-test",
            "workspaceId": "board",
            "payload": payload,
        });
        let raw = dispatch_json(&req.to_string(), "native");
        serde_json::from_str(&raw).expect("valid json response")
    }

    #[test]
    fn avr_pwm_50pct_drives_rc_lowpass_to_half_vdd() {
        let res = call(serde_json::json!({
            "kind": "mixedSignalCosim",
            "driverKind": "avr_pwm",
            "pwmDuty": 127,
            "avrCycles": 3840,
            "vddV": 5.0,
            "loadTopology": "rc_lowpass",
            "rOhm": 1000.0,
            "cF": 47e-9,
        }));
        assert_eq!(res["admitted"], true, "res={res}");
        let mean = res["data"]["metrics"]["steadyWindowMeanV"]
            .as_f64()
            .unwrap();
        assert!(
            (mean - 2.5).abs() < 0.25,
            "expected ~2.5 V RC filtered mean for 50% PWM, got {mean}"
        );
        assert!(res["data"]["digitalEdges"].as_u64().unwrap() >= 20);
        assert!(res["data"]["metrics"]["steadyStateTempC"].as_f64().unwrap() > 25.0);
    }

    #[test]
    fn avr_pwm_duty_scales_output_voltage_monotonically() {
        let low = call(serde_json::json!({
            "kind": "mixedSignalCosim",
            "driverKind": "avr_pwm",
            "pwmDuty": 63,
            "avrCycles": 3840,
            "vddV": 5.0,
            "rOhm": 1000.0,
            "cF": 47e-9,
        }));
        let high = call(serde_json::json!({
            "kind": "mixedSignalCosim",
            "driverKind": "avr_pwm",
            "pwmDuty": 191,
            "avrCycles": 3840,
            "vddV": 5.0,
            "rOhm": 1000.0,
            "cF": 47e-9,
        }));
        assert_eq!(low["admitted"], true);
        assert_eq!(high["admitted"], true);
        let v_low = low["data"]["metrics"]["steadyWindowMeanV"]
            .as_f64()
            .unwrap();
        let v_high = high["data"]["metrics"]["steadyWindowMeanV"]
            .as_f64()
            .unwrap();
        assert!(v_high > v_low + 1.8, "v_low={v_low}, v_high={v_high}");
    }

    #[test]
    fn verilog_rtl_output_drives_analog_rc_load_and_thermal() {
        let rtl = "\
module pulse_div(input clk, output reg q);
  always @(posedge clk) begin
    q <= ~q;
  end
endmodule
";
        let res = call(serde_json::json!({
            "kind": "mixedSignalCosim",
            "driverKind": "verilog_rtl",
            "verilogSource": rtl,
            "rtlOutputPin": "q",
            "clockPeriodPs": 20000,
            "vddV": 3.3,
            "loadTopology": "rc_lowpass",
            "rOhm": 500.0,
            "cF": 10e-12,
        }));
        assert_eq!(res["admitted"], true, "res={res}");
        assert_eq!(res["data"]["moduleName"], "pulse_div");
        assert_eq!(res["data"]["pinName"], "q");
        assert!(res["data"]["digitalEdges"].as_u64().unwrap() >= 4);
        let vmax = res["data"]["metrics"]["vOutMaxV"].as_f64().unwrap();
        assert!(
            vmax > 2.0,
            "expected RTL analog RC swing > 2.0 V, got {vmax}"
        );
        assert!(res["data"]["metrics"]["peakPowerMw"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn rl_inductive_and_rc_divider_topologies_solve_cleanly() {
        for topo in ["rl_inductive", "rc_divider"] {
            let res = call(serde_json::json!({
                "kind": "mixedSignalCosim",
                "driverKind": "avr_pwm",
                "pwmDuty": 127,
                "avrCycles": 1500,
                "loadTopology": topo,
                "rOhm": 470.0,
                "cF": 22e-9,
                "lH": 100e-6,
            }));
            assert_eq!(res["admitted"], true, "topo={topo} res={res}");
            assert!(!res["data"]["samples"].as_array().unwrap().is_empty());
        }
    }

    #[test]
    fn refuses_bad_verilog_bad_port_and_nonphysical_params() {
        let bad_rtl = call(serde_json::json!({
            "kind": "mixedSignalCosim",
            "driverKind": "verilog_rtl",
            "verilogSource": "module broken(input clk; endmodule",
        }));
        assert_eq!(bad_rtl["admitted"], false);

        let bad_port = call(serde_json::json!({
            "kind": "mixedSignalCosim",
            "driverKind": "avr_hex",
            "avrPort": "PZ9",
            "intelHex": ":00000001FF",
        }));
        assert_eq!(bad_port["admitted"], false);

        let bad_r = call(serde_json::json!({
            "kind": "mixedSignalCosim",
            "driverKind": "avr_pwm",
            "rOhm": -10.0,
        }));
        assert_eq!(bad_r["admitted"], false);
    }
}
