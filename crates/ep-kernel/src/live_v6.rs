//! v6.0 Phase 1 live IPC handlers for `ep-mixed`, `ep-avr`, `ep-pcb`, and `ep-packager`.
//! Shared identically across native Tauri IPC and `ep-kernel-wasm`.

use super::{LiveRequest, LiveResponse, ProvenanceBadge};
use ep_avr::asm::*;
use ep_avr::regs::*;
use ep_avr::{Atmega328p, BodLevel, PinElectricalMode, PortId};
use ep_circuit::{Netlist, TransientCircuit, TransientOptions};
use ep_mixed::{
    AdcPinConfig, DacPinConfig, DigitalGate, GateKind, MixedLogicLevel, MixedScheduler,
    RadixProfile, SoaPinLimits, WaveformSample,
};
use ep_packager::{
    audit_six_alu_campaign, AluPhysicalReceipt, EpicBundle, IbisPinModel, PackageFootprint, PinRole,
};
use ep_pcb::{
    evaluate_trace_pdn_thermal, export_fabrication_bundle, extract_parallel_crosstalk,
    extract_trace_parasitics, extract_via_parasitics, run_drc, BreadboardProfile, DrcRules,
    PcbBoard,
};
use serde::Deserialize;
use std::collections::BTreeMap;

pub fn default_mixed_preset() -> String {
    "ring_oscillator".to_string()
}
pub fn default_mixed_end_ps() -> u64 {
    500_000
}
pub fn default_vdd_5v() -> f64 {
    5.0
}
pub fn default_r_1k() -> f64 {
    1_000.0
}
pub fn default_c_100pf() -> f64 {
    100e-12
}
pub fn default_pin_max_a() -> f64 {
    0.040
}

pub fn default_avr_preset() -> String {
    "usart_hello".to_string()
}
pub fn default_avr_cycles() -> u64 {
    5_000
}
pub fn default_bod_level() -> String {
    "4.3".to_string()
}

pub fn default_temp_25c() -> f64 {
    25.0
}
pub fn default_rise_1ns() -> f64 {
    1.0
}

pub fn default_pkg_name() -> String {
    "custom-ic".to_string()
}
pub fn default_pkg_radix() -> String {
    "binary".to_string()
}
pub fn default_pkg_footprint() -> String {
    "qfn32".to_string()
}
pub fn default_vdd_1v8() -> f64 {
    1.8
}
pub fn default_ron_200() -> f64 {
    200.0
}
pub fn default_cint_20ff() -> f64 {
    20e-15
}
pub fn default_leakage_1uw() -> f64 {
    1e-6
}
pub fn default_sso_outputs() -> usize {
    4
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvrAdcChannelInput {
    pub channel: usize,
    pub voltage_v: f64,
    #[serde(default = "default_r_1k")]
    pub source_impedance_ohm: f64,
}

fn decimate_samples(samples: &[WaveformSample], max_points: usize) -> Vec<WaveformSample> {
    if samples.len() <= max_points || max_points < 2 {
        return samples.to_vec();
    }
    let step = ((samples.len() - 1) as f64) / ((max_points - 1) as f64);
    let mut out = Vec::with_capacity(max_points);
    for i in 0..max_points {
        let idx = ((i as f64) * step).round() as usize;
        out.push(samples[idx.min(samples.len() - 1)].clone());
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_mixed_signal_run(
    req: &LiveRequest,
    backend: &str,
    preset: &str,
    end_ps: u64,
    vdd_v: f64,
    r_ohm: f64,
    c_f: f64,
    max_pin_current_a: f64,
) -> LiveResponse {
    if end_ps == 0 || end_ps > 10_000_000 {
        return LiveResponse::refused(
            req,
            backend,
            format!("endPs={end_ps} outside interactive [1, 10_000_000] ps budget"),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if !vdd_v.is_finite()
        || !(0.5..=24.0).contains(&vdd_v)
        || !r_ohm.is_finite()
        || r_ohm <= 0.0
        || !c_f.is_finite()
        || c_f <= 0.0
        || !max_pin_current_a.is_finite()
        || max_pin_current_a <= 0.0
    {
        return LiveResponse::refused(
            req,
            backend,
            "non-physical mixed-signal parameters refused fail-closed".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let soa_limits = SoaPinLimits {
        max_pin_current_a,
        ..SoaPinLimits::default()
    };

    let build_res: Result<MixedScheduler, String> = match preset {
        "ring_oscillator" => (|| {
            let mut nl = Netlist::new(&["gnd", "vdd", "rc_in", "rc_out"]);
            nl.add_v_source("vdd", "gnd", vdd_v, "Vdd");
            nl.add_resistor("rc_in", "rc_out", r_ohm, "R_rc");
            let mut tc = TransientCircuit::new(nl);
            tc.add_capacitor("rc_out", "gnd", c_f, Some(0.0), "C_rc")
                .map_err(|e| e.to_string())?;
            let (vdd, gnd, rc_in, rc_out) = (
                tc.node_index("vdd").unwrap(),
                tc.node_index("gnd").unwrap(),
                tc.node_index("rc_in").unwrap(),
                tc.node_index("rc_out").unwrap(),
            );
            let mut sched = MixedScheduler::new(tc, TransientOptions::default(), soa_limits);
            sched.max_analog_step_ps = 1_000;
            let mut dac = DacPinConfig::cmos_5v("dac_ring", rc_in, vdd, gnd);
            dac.c_pin_f = 0.0;
            dac.tau_rise_ps = 400;
            sched
                .add_dac_pin(dac, MixedLogicLevel::Digit(1))
                .map_err(|e| e.to_string())?;
            let mut adc = AdcPinConfig::cmos_binary("adc_fb", rc_out, vdd, gnd);
            adc.c_in_f = 0.0;
            sched.add_adc_pin(adc).map_err(|e| e.to_string())?;
            sched.add_gate(DigitalGate::new(
                "inv1",
                GateKind::Not,
                RadixProfile::Binary,
                5_000,
            ));
            sched.add_gate(DigitalGate::new(
                "inv2",
                GateKind::Not,
                RadixProfile::Binary,
                5_000,
            ));
            sched.add_gate(DigitalGate::new(
                "inv3",
                GateKind::Not,
                RadixProfile::Binary,
                5_000,
            ));
            sched
                .connect_adc_to_gate("adc_fb", "inv1", 0)
                .map_err(|e| e.to_string())?;
            sched
                .connect_gate_to_gate("inv1", "inv2", 0)
                .map_err(|e| e.to_string())?;
            sched
                .connect_gate_to_gate("inv2", "inv3", 0)
                .map_err(|e| e.to_string())?;
            sched
                .connect_gate_to_dac("inv3", "dac_ring")
                .map_err(|e| e.to_string())?;
            sched.initialize().map_err(|e| e.to_string())?;
            Ok(sched)
        })(),
        "bus_contention" => (|| {
            let mut nl = Netlist::new(&["gnd", "vdd", "bus"]);
            nl.add_v_source("vdd", "gnd", vdd_v, "Vdd");
            let tc = TransientCircuit::new(nl);
            let (vdd, gnd, bus) = (
                tc.node_index("vdd").unwrap(),
                tc.node_index("gnd").unwrap(),
                tc.node_index("bus").unwrap(),
            );
            let mut sched = MixedScheduler::new(tc, TransientOptions::default(), soa_limits);
            sched
                .add_dac_pin(
                    DacPinConfig::cmos_5v("pin_hi", bus, vdd, gnd),
                    MixedLogicLevel::Digit(1),
                )
                .map_err(|e| e.to_string())?;
            sched
                .add_dac_pin(
                    DacPinConfig::cmos_5v("pin_lo", bus, vdd, gnd),
                    MixedLogicLevel::Digit(0),
                )
                .map_err(|e| e.to_string())?;
            sched.initialize().map_err(|e| e.to_string())?;
            Ok(sched)
        })(),
        "q4_staircase" => (|| {
            let mut nl = Netlist::new(&["gnd", "vdd", "q4_net"]);
            nl.add_v_source("vdd", "gnd", vdd_v, "Vdd");
            let mut tc = TransientCircuit::new(nl);
            tc.add_capacitor("q4_net", "gnd", c_f.min(50e-12), Some(0.0), "C_q4")
                .map_err(|e| e.to_string())?;
            let (vdd, gnd, q4_net) = (
                tc.node_index("vdd").unwrap(),
                tc.node_index("gnd").unwrap(),
                tc.node_index("q4_net").unwrap(),
            );
            let mut sched = MixedScheduler::new(tc, TransientOptions::default(), soa_limits);
            let mut dac = DacPinConfig::cmos_5v("q4_dac", q4_net, vdd, gnd);
            dac.radix = RadixProfile::QuaternaryQ4;
            dac.tau_rise_ps = 500;
            sched
                .add_dac_pin(dac, MixedLogicLevel::Digit(0))
                .map_err(|e| e.to_string())?;
            sched
                .add_adc_pin(AdcPinConfig::multi_radix(
                    "q4_adc",
                    q4_net,
                    vdd,
                    gnd,
                    RadixProfile::QuaternaryQ4,
                ))
                .map_err(|e| e.to_string())?;
            sched.initialize().map_err(|e| e.to_string())?;
            let step = (end_ps / 4).max(1_000);
            sched
                .schedule_dac_level(step, "q4_dac", MixedLogicLevel::Digit(1))
                .map_err(|e| e.to_string())?;
            sched
                .schedule_dac_level(2 * step, "q4_dac", MixedLogicLevel::Digit(2))
                .map_err(|e| e.to_string())?;
            sched
                .schedule_dac_level(3 * step, "q4_dac", MixedLogicLevel::Digit(3))
                .map_err(|e| e.to_string())?;
            Ok(sched)
        })(),
        "inductive_flyback" => (|| {
            let mut nl = Netlist::new(&["gnd", "vdd", "coil_pin"]);
            nl.add_v_source("vdd", "gnd", vdd_v, "Vdd");
            let mut tc = TransientCircuit::new(nl);
            tc.add_inductor("vdd", "coil_pin", 50e-6, 1.0, Some(0.050), "L_coil")
                .map_err(|e| e.to_string())?;
            let (vdd, gnd, pin) = (
                tc.node_index("vdd").unwrap(),
                tc.node_index("gnd").unwrap(),
                tc.node_index("coil_pin").unwrap(),
            );
            let mut sched = MixedScheduler::new(tc, TransientOptions::default(), soa_limits);
            sched.max_analog_step_ps = 500;
            sched
                .add_dac_pin(
                    DacPinConfig::cmos_5v("coil_drv", pin, vdd, gnd),
                    MixedLogicLevel::Digit(0),
                )
                .map_err(|e| e.to_string())?;
            sched.initialize().map_err(|e| e.to_string())?;
            sched
                .schedule_dac_level(2_000.min(end_ps / 2), "coil_drv", MixedLogicLevel::HighZ)
                .map_err(|e| e.to_string())?;
            Ok(sched)
        })(),
        other => Err(format!("unknown mixed-signal preset '{other}'")),
    };

    let mut sched = match build_res {
        Ok(s) => s,
        Err(msg) => {
            return LiveResponse::refused(req, backend, msg, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };

    match sched.run_until(end_ps) {
        Ok(summary) => {
            let node_names = sched.circuit.netlist.node_names.clone();
            let total_samples = summary.samples.len();
            let samples = decimate_samples(&summary.samples, 256);
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-mixed/tr-bdf2-lockstep-v6",
                None,
                serde_json::json!({
                    "preset": preset,
                    "endPs": summary.end_ps,
                    "analogSteps": summary.analog_steps,
                    "digitalEvents": summary.digital_events,
                    "thresholdRollbacks": summary.threshold_rollbacks,
                    "waveformSha256": summary.waveform_sha256,
                    "soaViolations": summary.soa_violations,
                    "thermalFlags": summary.thermal_flags,
                    "nodeNames": node_names,
                    "totalSamples": total_samples,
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

#[allow(clippy::too_many_arguments)]
pub fn dispatch_avr_run(
    req: &LiveRequest,
    backend: &str,
    intel_hex: Option<&str>,
    preset: &str,
    max_cycles: u64,
    v_cc_v: f64,
    bod_level_str: &str,
    adc_channels: &[AvrAdcChannelInput],
) -> LiveResponse {
    if max_cycles == 0 || max_cycles > 2_000_000 {
        return LiveResponse::refused(
            req,
            backend,
            format!("maxCycles={max_cycles} outside [1, 2_000_000] budget"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }
    if !v_cc_v.is_finite() || !(0.0..=6.0).contains(&v_cc_v) {
        return LiveResponse::refused(
            req,
            backend,
            format!("vCcV={v_cc_v} outside [0.0, 6.0] V"),
            ProvenanceBadge::SimulatedArchitecturalModel,
        );
    }

    let bod_level = match bod_level_str {
        "disabled" => BodLevel::Disabled,
        "1.8" => BodLevel::V1_8,
        "2.7" => BodLevel::V2_7,
        "4.3" => BodLevel::V4_3,
        other => {
            return LiveResponse::refused(
                req,
                backend,
                format!("unsupported bodLevel '{other}' (expected disabled|1.8|2.7|4.3)"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    };

    let mut mcu = Atmega328p::new(16_000_000);
    let mut flash_sha256: Option<String> = None;

    if let Some(hex) = intel_hex {
        match mcu.load_intel_hex(hex) {
            Ok(img) => flash_sha256 = Some(img.sha256),
            Err(err) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("{err}"),
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        }
    } else {
        let prog: Vec<u16> = match preset {
            "blink_toggle" => vec![
                ldi(16, 1 << 5),
                io_out((DDRB - 0x20) as u8, 16),
                io_out((PORTB - 0x20) as u8, 16),
                io_out((PINB - 0x20) as u8, 16),
                BREAK,
            ],
            "timer0_pwm" => vec![
                ldi(16, 1 << 6),
                io_out((DDRD - 0x20) as u8, 16),
                ldi(16, 127),
                io_out((OCR0A - 0x20) as u8, 16),
                ldi(16, 0x83),
                io_out((TCCR0A - 0x20) as u8, 16),
                ldi(16, 0x01),
                io_out((TCCR0B - 0x20) as u8, 16),
                rjmp(-1),
            ],
            "adc_read" => {
                let mut p = Vec::new();
                p.push(ldi(16, 0x40));
                p.extend_from_slice(&sts(ADMUX as u16, 16));
                p.push(ldi(16, 0xC7));
                p.extend_from_slice(&sts(ADCSRA as u16, 16));
                let poll_start = p.len();
                p.extend_from_slice(&lds(16, ADCSRA as u16));
                p.push(andi(16, 0x40));
                let back = -((p.len() - poll_start + 1) as i8);
                p.push(brne(back));
                p.extend_from_slice(&lds(18, ADCL as u16));
                p.extend_from_slice(&lds(19, ADCH as u16));
                p.push(BREAK);
                p
            }
            "usart_hello" => {
                let mut p = Vec::new();
                p.push(ldi(16, 1 << 3));
                p.extend_from_slice(&sts(UCSR0B as u16, 16));
                for &b in b"EP-V6" {
                    p.push(ldi(16, b));
                    p.extend_from_slice(&sts(UDR0 as u16, 16));
                }
                p.push(BREAK);
                p
            }
            other => {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("unknown AVR preset '{other}'"),
                    ProvenanceBadge::SimulatedArchitecturalModel,
                );
            }
        };
        mcu.load_words(0, &prog);
    }

    mcu.bod_level = bod_level;
    for ch in adc_channels {
        if ch.channel >= 8 || !ch.voltage_v.is_finite() || !ch.source_impedance_ohm.is_finite() {
            return LiveResponse::refused(
                req,
                backend,
                format!("invalid ADC channel input {:?}", ch.channel),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
        mcu.set_adc_channel(ch.channel, ch.voltage_v, ch.source_impedance_ohm);
    }

    let bod_triggered_on_supply = mcu.update_supply_voltage(v_cc_v);
    if !bod_triggered_on_supply {
        if let Err(err) = mcu.run_cycles(max_cycles) {
            return LiveResponse::refused(
                req,
                backend,
                format!("{err}"),
                ProvenanceBadge::SimulatedArchitecturalModel,
            );
        }
    }

    let adc_last = ((mcu.data[ADCH] as u16) << 8) | (mcu.data[ADCL] as u16);
    let pb5_mode = format!("{:?}", mcu.pin_electrical_mode(PortId::B, 5));
    let pd6_mode = format!("{:?}", mcu.pin_electrical_mode(PortId::D, 6));
    let _ = PinElectricalMode::InputHighZ;

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedArchitecturalModel,
        "ep-avr/atmega328p-16mhz-v6",
        None,
        serde_json::json!({
            "cycles": mcu.cycles,
            "instructionsExecuted": mcu.instructions_executed,
            "halted": mcu.halted,
            "pc": mcu.pc,
            "sreg": mcu.sreg(),
            "mcusr": mcu.data[MCUSR],
            "vCcV": mcu.v_cc_v,
            "flashSha256": flash_sha256,
            "usartTx": String::from_utf8_lossy(&mcu.usart0.tx_log),
            "adcLastCode": adc_last,
            "pb5Mode": pb5_mode,
            "pd6Mode": pd6_mode,
            "portB": mcu.data[PORTB],
            "portD": mcu.data[PORTD],
            "registers": &mcu.data[0..32],
            "sramPreview": &mcu.data[0x100..0x140],
            "bodEvents": mcu.bod_events,
        }),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_pcb_analyze(
    req: &LiveRequest,
    backend: &str,
    board: &PcbBoard,
    temp_c: f64,
    signal_rise_time_ns: f64,
    segment_currents_a: &BTreeMap<String, f64>,
    include_fabrication_bundle: bool,
    breadboard_mode: bool,
) -> LiveResponse {
    if let Err(err) = board.stackup.validate() {
        return LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel);
    }
    if board.width_mm <= 0.0 || board.height_mm <= 0.0 || board.segments.len() > 256 {
        return LiveResponse::refused(
            req,
            backend,
            "invalid PCB dimensions or segment count > 256".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if !temp_c.is_finite() || !signal_rise_time_ns.is_finite() || signal_rise_time_ns <= 0.0 {
        return LiveResponse::refused(
            req,
            backend,
            "non-physical PCB temperature or rise time".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let rise_s = signal_rise_time_ns * 1e-9;
    let trace_parasitics: Vec<_> = board
        .segments
        .iter()
        .map(|s| extract_trace_parasitics(s, &board.stackup, temp_c, rise_s))
        .collect();
    let via_parasitics: Vec<_> = board
        .vias
        .iter()
        .map(|v| extract_via_parasitics(v, &board.stackup, temp_c))
        .collect();
    let crosstalk = extract_parallel_crosstalk(&board.segments, &board.stackup);
    let drc_violations = run_drc(board, &DrcRules::default());

    let mut thermal_reports = Vec::with_capacity(board.segments.len());
    for seg in &board.segments {
        let i_rms = *segment_currents_a.get(&seg.id).unwrap_or(&0.0);
        match evaluate_trace_pdn_thermal(seg, &board.stackup, i_rms, temp_c) {
            Ok(rep) => thermal_reports.push(rep),
            Err(err) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    err,
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        }
    }

    let breadboard = if breadboard_mode {
        Some(BreadboardProfile::default().evaluate_net(4, 2, 1))
    } else {
        None
    };

    let bundle = export_fabrication_bundle(board);
    let bundle_sha256 = bundle.bundle_sha256.clone();

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-pcb/ipc2221-ipc2152-hammerstad-v6",
        None,
        serde_json::json!({
            "boardName": board.name,
            "traceParasitics": trace_parasitics,
            "viaParasitics": via_parasitics,
            "crosstalkPairs": crosstalk,
            "drcViolations": drc_violations,
            "thermalReports": thermal_reports,
            "breadboardParasitics": breadboard,
            "fabricationBundleSha256": bundle_sha256,
            "fabricationBundle": if include_fabrication_bundle { Some(bundle) } else { None },
        }),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_packager_compile(
    req: &LiveRequest,
    backend: &str,
    name: &str,
    radix_str: &str,
    footprint_str: &str,
    v_dd_v: f64,
    r_on_tt_25c_ohm: f64,
    c_int_f: f64,
    leakage_w: f64,
    sso_switching_outputs: usize,
    alu_receipts: &[AluPhysicalReceipt],
) -> LiveResponse {
    if !v_dd_v.is_finite()
        || !(0.4..=6.0).contains(&v_dd_v)
        || !r_on_tt_25c_ohm.is_finite()
        || r_on_tt_25c_ohm <= 0.5
        || !c_int_f.is_finite()
        || c_int_f <= 0.0
        || !leakage_w.is_finite()
        || leakage_w < 0.0
    {
        return LiveResponse::refused(
            req,
            backend,
            "non-physical IC packager electrical parameters refused fail-closed".to_string(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let radix = match radix_str {
        "binary" => RadixProfile::Binary,
        "ternary" => RadixProfile::BalancedTernary,
        "q4" => RadixProfile::QuaternaryQ4,
        other => {
            return LiveResponse::refused(
                req,
                backend,
                format!("unsupported radix '{other}' (expected binary|ternary|q4)"),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let footprint = match footprint_str {
        "dip8" => PackageFootprint::Dip8,
        "dip14" => PackageFootprint::Dip14,
        "dip16" => PackageFootprint::Dip16,
        "dip28" => PackageFootprint::Dip28,
        "soic8" => PackageFootprint::Soic8,
        "soic16" => PackageFootprint::Soic16,
        "qfn32" => PackageFootprint::Qfn32,
        other => {
            return LiveResponse::refused(
                req,
                backend,
                format!("unsupported footprint '{other}'"),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let pin = IbisPinModel::cmos_io(
        1,
        "Q0",
        PinRole::Output,
        v_dd_v,
        r_on_tt_25c_ohm,
        r_on_tt_25c_ohm,
        4e-12,
    );
    let bundle = match EpicBundle::compile_multicorner(
        name,
        radix,
        footprint,
        v_dd_v,
        r_on_tt_25c_ohm,
        c_int_f,
        leakage_w,
        vec![pin],
    ) {
        Ok(b) => b,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                err,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    if let Err(err) = bundle.verify_seal() {
        return LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel);
    }

    let sso_bounce_v = match bundle.simulate_sso_ground_bounce_v(
        sso_switching_outputs.clamp(1, 32),
        v_dd_v,
        20e-12,
        1_000.0,
    ) {
        Ok(v) => v,
        Err(err) => {
            return LiveResponse::refused(
                req,
                backend,
                err,
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
    };

    let alu_audit = audit_six_alu_campaign(alu_receipts);

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-packager/nldm-9x9-ibis-epic-v6",
        None,
        serde_json::json!({
            "format": bundle.format,
            "name": bundle.name,
            "footprint": bundle.footprint,
            "packageParasitics": bundle.package_parasitics,
            "maxSpiceRelErrorPct": bundle.max_spice_rel_error_pct,
            "ssoGroundBounceV": sso_bounce_v,
            "epicSha256": bundle.sha256,
            "provenance": bundle.provenance,
            "aluCampaign": alu_audit,
            "corners": bundle.corners.keys().collect::<Vec<_>>(),
        }),
    )
}

pub fn default_route_prefix() -> String {
    "T_ROUTE".to_string()
}

pub fn default_route_width() -> f64 {
    0.20
}

pub fn dispatch_pcb_manufacture(
    req: &LiveRequest,
    backend: &str,
    assembly: &ep_pcb::PcbAssembly,
    rules: Option<&ep_pcb::DrcRules>,
    include_zip_base64: bool,
) -> LiveResponse {
    if let Err(err) = assembly.board.stackup.validate() {
        let mut resp = LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-pcb/v9-manufacturing",
            None,
            serde_json::Value::Null,
        );
        resp.admitted = false;
        resp.reason = Some(err);
        return resp;
    }

    let default_rules = ep_pcb::DrcRules::default();
    let active_rules = rules.unwrap_or(&default_rules);
    let bundle = ep_pcb::export_manufacturing_bundle(assembly, active_rules);
    let ratsnest = ep_pcb::compute_ratsnest(assembly);
    let zip_bytes = ep_pcb::export_jlcpcb_zip(&bundle);
    let zip_byte_len = zip_bytes.len();
    let zip_base64 = include_zip_base64.then(|| ep_pcb::encode_base64(&zip_bytes));

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-pcb/v9-manufacturing",
        None,
        serde_json::json!({
            "bundle": bundle,
            "ratsnest": ratsnest,
            "unroutedCount": ratsnest.len(),
            "zipBytes": zip_byte_len,
            "zipBase64": zip_base64,
        }),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_pcb_route45(
    req: &LiveRequest,
    backend: &str,
    id_prefix: &str,
    net: &str,
    layer: ep_pcb::CopperLayer,
    width_mm: f64,
    is_power_net: bool,
    max_voltage_v: f64,
    x1_mm: f64,
    y1_mm: f64,
    x2_mm: f64,
    y2_mm: f64,
    horiz_first: bool,
) -> LiveResponse {
    if !width_mm.is_finite() || width_mm <= 0.0 {
        let mut resp = LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-pcb/v9-router",
            None,
            serde_json::Value::Null,
        );
        resp.admitted = false;
        resp.reason = Some("widthMm must be finite and > 0".into());
        return resp;
    }

    let segments = ep_pcb::route_octilinear_45(
        id_prefix,
        net,
        layer,
        width_mm,
        is_power_net,
        max_voltage_v,
        x1_mm,
        y1_mm,
        x2_mm,
        y2_mm,
        horiz_first,
    );
    let total_length_mm: f64 = segments.iter().map(|s| s.length_mm()).sum();

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-pcb/v9-router",
        None,
        serde_json::json!({
            "segments": segments,
            "totalLengthMm": total_length_mm,
        }),
    )
}
pub fn default_kicad_mode() -> String {
    "export".to_string()
}
pub fn default_kicad_board_name() -> String {
    "imported_kicad_pcb".to_string()
}

pub fn dispatch_pcb_kicad_roundtrip(
    req: &LiveRequest,
    backend: &str,
    mode: &str,
    assembly: Option<&ep_pcb::PcbAssembly>,
    kicad_pcb: Option<&str>,
    board_name: &str,
) -> LiveResponse {
    match mode {
        "export" => {
            let Some(asm) = assembly else {
                return LiveResponse::refused(
                    req,
                    backend,
                    "pcbKicadRoundtrip mode='export' requires assembly".into(),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            };
            let sexp = ep_pcb::export_kicad_pcb_assembly(asm);
            LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-pcb/v10-kicad-export",
                None,
                serde_json::json!({
                    "mode": "export",
                    "kicadPcb": sexp,
                    "footprintCount": asm.footprints.len(),
                    "segmentCount": asm.board.segments.len(),
                    "viaCount": asm.board.vias.len(),
                    "pourCount": asm.pours.len(),
                }),
            )
        }
        "import" => {
            let Some(src) = kicad_pcb.map(str::trim).filter(|s| !s.is_empty()) else {
                return LiveResponse::refused(
                    req,
                    backend,
                    "pcbKicadRoundtrip mode='import' requires non-empty kicadPcb".into(),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            };
            match ep_pcb::parse_kicad_pcb_assembly_with_diagnostics(src, board_name) {
                Ok((asm, diagnostics)) => {
                    let ratsnest = ep_pcb::compute_ratsnest(&asm);
                    let drc = ep_pcb::run_assembly_drc(&asm, &ep_pcb::DrcRules::default());
                    LiveResponse::ok(
                        req,
                        backend,
                        ProvenanceBadge::SimulatedPhysicsModel,
                        "ep-pcb/v10-kicad-import",
                        None,
                        serde_json::json!({
                            "mode": "import",
                            "assembly": asm,
                            "ratsnest": ratsnest,
                            "drc": drc,
                            "diagnostics": diagnostics,
                        }),
                    )
                }
                Err(err) => {
                    LiveResponse::refused(req, backend, err, ProvenanceBadge::SimulatedPhysicsModel)
                }
            }
        }
        other => LiveResponse::refused(
            req,
            backend,
            format!("unsupported pcbKicadRoundtrip mode '{other}' (expected export|import)"),
            ProvenanceBadge::SimulatedPhysicsModel,
        ),
    }
}

pub fn dispatch_schematic_erc(
    req: &LiveRequest,
    backend: &str,
    components: &[ep_pcb::SchematicComponent],
    supply_v: f64,
) -> LiveResponse {
    let report = ep_pcb::run_schematic_erc(components, supply_v);
    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-pcb/v10-schematic-erc",
        None,
        serde_json::json!({
            "erc": report,
        }),
    )
}

pub fn dispatch_pcb_sipi_signoff(
    req: &LiveRequest,
    backend: &str,
    assembly: &ep_pcb::PcbAssembly,
    config: Option<&ep_pcb::PcbSipiSignoffConfig>,
    rules: Option<&ep_pcb::DrcRules>,
    include_zip_base64: bool,
) -> LiveResponse {
    let default_cfg = ep_pcb::PcbSipiSignoffConfig::default();
    let active_cfg = config.unwrap_or(&default_cfg);
    let default_rules = ep_pcb::DrcRules::default();
    let active_rules = rules.unwrap_or(&default_rules);

    match ep_pcb::run_pcb_sipi_signoff(assembly, active_cfg, active_rules, include_zip_base64) {
        Ok(report) => LiveResponse::ok(
            req,
            backend,
            ProvenanceBadge::SimulatedPhysicsModel,
            "ep-pcb/v11-sipi-fab-signoff",
            None,
            serde_json::to_value(report).unwrap_or(serde_json::Value::Null),
        ),
        Err(err) => {
            let mut resp = LiveResponse::ok(
                req,
                backend,
                ProvenanceBadge::SimulatedPhysicsModel,
                "ep-pcb/v11-sipi-fab-signoff",
                None,
                serde_json::Value::Null,
            );
            resp.admitted = false;
            resp.reason = Some(err);
            resp
        }
    }
}
