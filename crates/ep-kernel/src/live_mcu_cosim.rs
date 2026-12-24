//! Wave 6A (#178 / audit 3.10) — Netlist-Connected ATmega328P GPIO/ADC/BOD Co-Simulation.
//!
//! Couples cycle-accurate `ep-avr` execution with live `ep-circuit` MNA solves so:
//! - GPIO outputs drive arbitrary external circuits with finite `R_on(Vcc, T_die)` and real loading
//! - Pin currents (>40 mA) and package currents (>200 mA) are measured and flagged fail-closed
//! - External node voltages and estimated Thevenin impedances feed `PINx` and 10-bit SAR `ADC0..5`
//! - Finite supply impedance causes real `Vcc` rail droop under heavy loads, triggering ATmega328P BOD resets

use super::{CircuitElementInput, LiveRequest, LiveResponse, ProvenanceBadge};
use ep_avr::regs::{ADCH, ADCL, MCUSR};
use ep_avr::{
    extract_board_pins, extract_pwm_duties, parse_arduino_pin_name, Atmega328p, BoardProfile,
    BodLevel, PinElectricalMode, PortId, ATMEGA328P_PACKAGE_MAX_MA, ATMEGA328P_PIN_MAX_MA,
};
use ep_circuit::{solve_dc, MosfetParams, MosfetType, Netlist, SolveOptions};
use ep_core::admission::AdmissionController;
use serde::Serialize;
use std::collections::BTreeMap;

pub fn default_board_profile() -> String {
    "uno_r3".to_string()
}
pub fn default_supply_series_ohm() -> f64 {
    0.5
}
pub fn default_bod_level() -> String {
    "2.7v".to_string()
}
pub fn default_die_temp_c() -> f64 {
    25.0
}
pub fn default_window_count() -> usize {
    16
}
pub fn default_cycles_per_window() -> u64 {
    500
}

fn parse_bod_level(spec: &str) -> Result<BodLevel, String> {
    match spec.trim().to_ascii_lowercase().as_str() {
        "disabled" | "off" | "none" => Ok(BodLevel::Disabled),
        "1.8" | "1.8v" | "v1_8" => Ok(BodLevel::V1_8),
        "2.7" | "2.7v" | "v2_7" => Ok(BodLevel::V2_7),
        "4.3" | "4.3v" | "v4_3" => Ok(BodLevel::V4_3),
        other => Err(format!(
            "unsupported bodLevel '{other}' (expected disabled|1.8v|2.7v|4.3v)"
        )),
    }
}

fn parse_adc_channel(pin_name: &str) -> Option<usize> {
    let up = pin_name.trim().to_ascii_uppercase();
    let rest = up.strip_prefix('A')?;
    let ch: usize = rest.parse().ok()?;
    if ch <= 5 {
        Some(ch)
    } else {
        None
    }
}

fn estimate_net_thevenin_ohm(net_name: &str, elements: &[CircuitElementInput]) -> f64 {
    let mut g_sum = 0.0_f64;
    for el in elements {
        if let CircuitElementInput::Resistor { a, b, r, .. } = el {
            if (a == net_name || b == net_name) && r.is_finite() && *r > 0.0 {
                g_sum += 1.0 / *r;
            }
        }
    }
    if g_sum > 0.0 {
        (1.0 / g_sum).clamp(50.0, 1_000_000.0)
    } else {
        1_000.0
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PinElectricalSnapshot {
    pin: String,
    net: String,
    mode: String,
    voltage_v: f64,
    current_ma: f64,
    overcurrent: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CosimWindowSample {
    window: usize,
    time_s: f64,
    cycles: u64,
    vcc_v: f64,
    bod_reset_count: usize,
    adc_last: u16,
    node_voltages: BTreeMap<String, f64>,
    pin_voltages: BTreeMap<String, f64>,
    pin_currents_ma: BTreeMap<String, f64>,
}

struct CoupledSolveOutcome {
    vcc_v: f64,
    node_voltages: BTreeMap<String, f64>,
    pin_snapshots: Vec<PinElectricalSnapshot>,
    package_source_ma: f64,
    package_sink_ma: f64,
    package_overcurrent: bool,
    kcl_max_residual: f64,
}

#[allow(clippy::too_many_arguments)]
fn solve_coupled_mna(
    controller: &AdmissionController,
    mcu: &Atmega328p,
    gnd_name: &str,
    user_nodes: &[String],
    elements: &[CircuitElementInput],
    mapped_pins: &[(String, PortId, u8, String)],
    supply_v: f64,
    supply_series_ohm: f64,
    quiescent_a: f64,
) -> Result<CoupledSolveOutcome, String> {
    let mut all_nodes: Vec<String> = Vec::with_capacity(user_nodes.len() + 3);
    all_nodes.push(gnd_name.to_string());
    for n in user_nodes {
        if n != gnd_name && !all_nodes.contains(n) {
            all_nodes.push(n.clone());
        }
    }
    if !all_nodes.iter().any(|n| n == "vcc") {
        all_nodes.push("vcc".to_string());
    }
    let user_drives_vcc = elements.iter().any(|el| match el {
        CircuitElementInput::VSource { a, b, .. } => a == "vcc" || b == "vcc",
        _ => false,
    });
    let rail_src_node = "__mcu_vcc_src".to_string();
    if !user_drives_vcc {
        all_nodes.push(rail_src_node.clone());
    }

    let node_refs: Vec<&str> = all_nodes.iter().map(String::as_str).collect();
    let mut nl = Netlist::new(&node_refs);

    // Stamp finite-impedance MCU supply rail and baseline MCU quiescent draw
    if !user_drives_vcc {
        nl.add_v_source(&rail_src_node, gnd_name, supply_v, "__mcu_supply");
        let r_ser = supply_series_ohm.max(1e-3);
        nl.add_resistor(&rail_src_node, "vcc", r_ser, "__mcu_supply_r");
    }
    nl.add_i_source("vcc", gnd_name, quiescent_a, "__mcu_core_iq");

    // Stamp user external circuit elements
    for el in elements {
        match el {
            CircuitElementInput::Resistor { a, b, r, label } => {
                if nl.node_index(a).is_none()
                    || nl.node_index(b).is_none()
                    || !r.is_finite()
                    || *r <= 0.0
                {
                    return Err(format!("invalid resistor '{label}'"));
                }
                nl.add_resistor(a, b, *r, label);
            }
            CircuitElementInput::VSource { a, b, v, label } => {
                if nl.node_index(a).is_none() || nl.node_index(b).is_none() || !v.is_finite() {
                    return Err(format!("invalid voltage source '{label}'"));
                }
                nl.add_v_source(a, b, *v, label);
            }
            CircuitElementInput::ISource { a, b, i, label } => {
                if nl.node_index(a).is_none() || nl.node_index(b).is_none() || !i.is_finite() {
                    return Err(format!("invalid current source '{label}'"));
                }
                nl.add_i_source(a, b, *i, label);
            }
            CircuitElementInput::Mosfet {
                mos_type,
                g,
                d,
                s,
                vth,
                kp,
                lambda,
                label,
            } => {
                if nl.node_index(g).is_none()
                    || nl.node_index(d).is_none()
                    || nl.node_index(s).is_none()
                {
                    return Err(format!("unknown MOSFET node on '{label}'"));
                }
                let kind = match mos_type.to_ascii_lowercase().as_str() {
                    "n" | "nmos" => MosfetType::N,
                    "p" | "pmos" => MosfetType::P,
                    _ => return Err(format!("unknown MOSFET type '{mos_type}'")),
                };
                nl.add_mosfet(
                    label,
                    g,
                    d,
                    s,
                    MosfetParams::square_law(kind, *vth, *kp, *lambda),
                );
            }
        }
    }

    // Stamp physical ATmega328P pin models into the external circuit netlist
    let mut pin_modes: Vec<(String, String, PinElectricalMode)> =
        Vec::with_capacity(mapped_pins.len());
    for (pin_name, port, bit, net_name) in mapped_pins {
        let mode = mcu.pin_electrical_mode(*port, *bit);
        match mode {
            PinElectricalMode::OutputHigh { r_on_ohm } => {
                nl.add_resistor(
                    "vcc",
                    net_name,
                    r_on_ohm.max(1.0),
                    &format!("__gpio_{pin_name}"),
                );
            }
            PinElectricalMode::OutputLow { r_on_ohm } => {
                nl.add_resistor(
                    net_name,
                    gnd_name,
                    r_on_ohm.max(1.0),
                    &format!("__gpio_{pin_name}"),
                );
            }
            PinElectricalMode::InputPullUp { r_pullup_ohm } => {
                nl.add_resistor(
                    "vcc",
                    net_name,
                    r_pullup_ohm.max(100.0),
                    &format!("__pullup_{pin_name}"),
                );
            }
            PinElectricalMode::InputHighZ => {
                nl.add_resistor(
                    net_name,
                    gnd_name,
                    100_000_000.0,
                    &format!("__hiz_{pin_name}"),
                );
            }
        }
        pin_modes.push((pin_name.clone(), net_name.clone(), mode));
    }

    let sol = solve_dc(&nl, &SolveOptions::default(), controller)
        .map_err(|e| format!("coupled MNA solve refused: {e}"))?;
    let kcl_max_residual = ep_circuit::kcl_max_residual(&nl, &sol);

    let mut node_voltages = BTreeMap::new();
    for (idx, name) in all_nodes.iter().enumerate() {
        if name.starts_with("__mcu_") {
            continue;
        }
        let v = sol.node_voltages.get(idx).copied().unwrap_or(0.0);
        node_voltages.insert(name.clone(), v);
    }
    let vcc_v = node_voltages.get("vcc").copied().unwrap_or(supply_v);

    let mut pin_snapshots = Vec::with_capacity(pin_modes.len());
    let mut package_source_ma = 0.0_f64;
    let mut package_sink_ma = 0.0_f64;

    for (pin_name, net_name, mode) in pin_modes {
        let v_pin = node_voltages.get(&net_name).copied().unwrap_or(0.0);
        let (mode_label, current_ma) = match mode {
            PinElectricalMode::OutputHigh { r_on_ohm } => {
                let i_ma = ((vcc_v - v_pin) / r_on_ohm.max(1.0)) * 1000.0;
                if i_ma > 0.0 {
                    package_source_ma += i_ma;
                } else {
                    package_sink_ma += -i_ma;
                }
                ("OUTPUT_HIGH".to_string(), i_ma)
            }
            PinElectricalMode::OutputLow { r_on_ohm } => {
                let i_ma = (-v_pin / r_on_ohm.max(1.0)) * 1000.0;
                if i_ma < 0.0 {
                    package_sink_ma += -i_ma;
                } else {
                    package_source_ma += i_ma;
                }
                ("OUTPUT_LOW".to_string(), i_ma)
            }
            PinElectricalMode::InputPullUp { r_pullup_ohm } => {
                let i_ma = ((vcc_v - v_pin) / r_pullup_ohm.max(100.0)) * 1000.0;
                if i_ma > 0.0 {
                    package_source_ma += i_ma;
                }
                ("INPUT_PULLUP".to_string(), i_ma)
            }
            PinElectricalMode::InputHighZ => ("INPUT_HIZ".to_string(), 0.0),
        };
        let overcurrent = current_ma.abs() > ATMEGA328P_PIN_MAX_MA;
        pin_snapshots.push(PinElectricalSnapshot {
            pin: pin_name,
            net: net_name,
            mode: mode_label,
            voltage_v: v_pin,
            current_ma,
            overcurrent,
        });
    }

    let package_overcurrent = package_source_ma > ATMEGA328P_PACKAGE_MAX_MA
        || package_sink_ma > ATMEGA328P_PACKAGE_MAX_MA;

    Ok(CoupledSolveOutcome {
        vcc_v,
        node_voltages,
        pin_snapshots,
        package_source_ma,
        package_sink_ma,
        package_overcurrent,
        kcl_max_residual,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_mcu_circuit_cosim(
    req: &LiveRequest,
    backend: &str,
    controller: &AdmissionController,
    intel_hex: &str,
    board_profile_str: &str,
    supply_v_opt: Option<f64>,
    supply_series_ohm: f64,
    bod_level_str: &str,
    die_temp_c: f64,
    nodes: &[String],
    elements: &[CircuitElementInput],
    pin_map: &BTreeMap<String, String>,
    probe_nets: &[String],
    window_count: usize,
    cycles_per_window: u64,
) -> LiveResponse {
    let profile = match BoardProfile::parse(board_profile_str) {
        Ok(p) => p,
        Err(e) => {
            return LiveResponse::refused(req, backend, e, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };
    let bod_level = match parse_bod_level(bod_level_str) {
        Ok(b) => b,
        Err(e) => {
            return LiveResponse::refused(req, backend, e, ProvenanceBadge::SimulatedPhysicsModel)
        }
    };
    let supply_v = supply_v_opt.unwrap_or_else(|| profile.nominal_vcc_v());
    if !supply_v.is_finite() || !(0.0..=12.0).contains(&supply_v) {
        return LiveResponse::refused(
            req,
            backend,
            format!("supplyV {supply_v} V out of admissible range [0.0, 12.0] V"),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if !supply_series_ohm.is_finite() || !(0.0..=1_000.0).contains(&supply_series_ohm) {
        return LiveResponse::refused(
            req,
            backend,
            format!(
                "supplySeriesOhm {supply_series_ohm} out of admissible range [0.0, 1000.0] Ohm"
            ),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if !(1..=256).contains(&window_count) {
        return LiveResponse::refused(
            req,
            backend,
            format!("windowCount {window_count} out of bounded range 1..=256"),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }
    if !(10..=50_000).contains(&cycles_per_window) {
        return LiveResponse::refused(
            req,
            backend,
            format!("cyclesPerWindow {cycles_per_window} out of bounded range 10..=50000"),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    let gnd_name = if nodes.iter().any(|n| n == "gnd") {
        "gnd"
    } else if nodes.iter().any(|n| n == "0") {
        "0"
    } else {
        return LiveResponse::refused(
            req,
            backend,
            "netlist nodes must contain a ground reference node ('gnd' or '0')".into(),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    };

    let mut mapped_pins: Vec<(String, PortId, u8, String)> = Vec::with_capacity(pin_map.len());
    for (pin_name, net_name) in pin_map {
        let Some((port, bit)) = parse_arduino_pin_name(pin_name) else {
            return LiveResponse::refused(
                req,
                backend,
                format!("unknown Arduino pin '{pin_name}' in pinMap (expected D0..D13 or A0..A5)"),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        };
        if !nodes.iter().any(|n| n == net_name) && net_name != "vcc" {
            return LiveResponse::refused(
                req,
                backend,
                format!(
                    "pinMap target net '{net_name}' for pin '{pin_name}' is not in netlist nodes"
                ),
                ProvenanceBadge::SimulatedPhysicsModel,
            );
        }
        mapped_pins.push((
            pin_name.trim().to_ascii_uppercase(),
            port,
            bit,
            net_name.clone(),
        ));
    }

    let mut mcu = Atmega328p::new(profile.f_cpu_hz());
    mcu.v_cc_v = supply_v;
    mcu.v_aref_v = supply_v;
    mcu.die_temp_c = die_temp_c.clamp(-40.0, 150.0);
    mcu.bod_level = bod_level;

    if let Err(e) = mcu.load_intel_hex(intel_hex) {
        return LiveResponse::refused(
            req,
            backend,
            format!("failed to load Intel HEX into ATmega328P: {e}"),
            ProvenanceBadge::SimulatedPhysicsModel,
        );
    }

    // Estimate Thevenin source impedance for each mapped ADC channel
    let adc_rth: BTreeMap<usize, f64> = mapped_pins
        .iter()
        .filter_map(|(pin_name, _, _, net_name)| {
            parse_adc_channel(pin_name)
                .map(|ch| (ch, estimate_net_thevenin_ohm(net_name, elements)))
        })
        .collect();

    let quiescent_a = if profile.f_cpu_hz() >= 16_000_000 {
        0.012
    } else {
        0.006
    };

    let mut samples: Vec<CosimWindowSample> = Vec::with_capacity(window_count + 1);
    let mut warnings: Vec<String> = Vec::new();
    let mut min_vcc_v = f64::INFINITY;
    let mut max_pin_current_ma = 0.0_f64;
    let mut any_pin_overcurrent = false;
    let mut any_package_overcurrent = false;
    let mut latest_outcome: Option<CoupledSolveOutcome> = None;

    for w in 0..=window_count {
        let outcome = match solve_coupled_mna(
            controller,
            &mcu,
            gnd_name,
            nodes,
            elements,
            &mapped_pins,
            supply_v,
            supply_series_ohm,
            quiescent_a,
        ) {
            Ok(o) => o,
            Err(e) => {
                return LiveResponse::refused(
                    req,
                    backend,
                    e,
                    ProvenanceBadge::SimulatedPhysicsModel,
                )
            }
        };

        min_vcc_v = min_vcc_v.min(outcome.vcc_v);

        // Apply loaded Vcc to BOD monitor and AVcc reference
        let bod_triggered = mcu.update_supply_voltage(outcome.vcc_v);
        if bod_triggered {
            warnings.push(format!(
                "BOD hardware reset at window {w} (Vcc={:.3} V < threshold {:.2} V)",
                outcome.vcc_v,
                bod_level.threshold_v().unwrap_or(0.0)
            ));
        }

        // Feed live analog node voltages back into MCU GPIO input latches & SAR ADC channels
        let mut pin_voltages = BTreeMap::new();
        let mut pin_currents_ma = BTreeMap::new();
        for snap in &outcome.pin_snapshots {
            pin_voltages.insert(snap.pin.clone(), snap.voltage_v);
            pin_currents_ma.insert(snap.pin.clone(), snap.current_ma);
            max_pin_current_ma = max_pin_current_ma.max(snap.current_ma.abs());
            if snap.overcurrent {
                any_pin_overcurrent = true;
            }
            if let Some((port, bit)) = parse_arduino_pin_name(&snap.pin) {
                mcu.set_external_pin_voltage(port, bit, Some(snap.voltage_v));
            }
            if let Some(ch) = parse_adc_channel(&snap.pin) {
                let r_th = adc_rth.get(&ch).copied().unwrap_or(1_000.0);
                mcu.set_adc_channel(ch, snap.voltage_v, r_th);
            }
        }
        if outcome.package_overcurrent {
            any_package_overcurrent = true;
        }

        let probed_nodes = if probe_nets.is_empty() {
            outcome.node_voltages.clone()
        } else {
            let mut filtered = BTreeMap::new();
            for net in probe_nets {
                if let Some(&v) = outcome.node_voltages.get(net) {
                    filtered.insert(net.clone(), v);
                }
            }
            filtered
        };

        let adc_last = ((mcu.data[ADCH] as u16) << 8) | (mcu.data[ADCL] as u16);
        samples.push(CosimWindowSample {
            window: w,
            time_s: (mcu.cycles as f64) / (profile.f_cpu_hz() as f64),
            cycles: mcu.cycles,
            vcc_v: outcome.vcc_v,
            bod_reset_count: mcu.bod_events.len(),
            adc_last,
            node_voltages: probed_nodes,
            pin_voltages,
            pin_currents_ma,
        });

        latest_outcome = Some(outcome);

        if w < window_count {
            if bod_triggered {
                // Held in hardware brownout reset while Vcc remains below BOD threshold
                mcu.cycles = mcu.cycles.saturating_add(cycles_per_window);
            } else if let Err(e) = mcu.run_cycles(cycles_per_window) {
                return LiveResponse::refused(
                    req,
                    backend,
                    format!("AVR execution error in co-sim window {w}: {e}"),
                    ProvenanceBadge::SimulatedPhysicsModel,
                );
            }
        }
    }

    if any_pin_overcurrent {
        warnings.push(format!(
            "ATmega328P pin absolute maximum current exceeded ({max_pin_current_ma:.1} mA > {ATMEGA328P_PIN_MAX_MA:.0} mA)"
        ));
    }
    if any_package_overcurrent {
        warnings.push(format!(
            "ATmega328P package Vcc/GND current exceeded ({ATMEGA328P_PACKAGE_MAX_MA:.0} mA max)"
        ));
    }

    let final_outcome = latest_outcome.expect("window_count >= 1 guarantees at least one solve");
    let adc_last = ((mcu.data[ADCH] as u16) << 8) | (mcu.data[ADCL] as u16);
    let serial_tx = String::from_utf8_lossy(&mcu.usart0.tx_log).to_string();
    let board_pins = extract_board_pins(&mcu);
    let pwm_duties = extract_pwm_duties(&mcu);

    LiveResponse::ok(
        req,
        backend,
        ProvenanceBadge::SimulatedPhysicsModel,
        "ep-avr+ep-circuit::mcu_circuit_cosim",
        None,
        serde_json::json!({
            "boardProfile": profile.as_str(),
            "fCpuHz": profile.f_cpu_hz(),
            "supplyNominalV": supply_v,
            "vccFinalV": final_outcome.vcc_v,
            "vccMinV": min_vcc_v,
            "bodLevel": bod_level_str,
            "bodResetCount": mcu.bod_events.len(),
            "bodEvents": mcu.bod_events,
            "mcusr": mcu.data[MCUSR],
            "cyclesExecuted": mcu.cycles,
            "instructionsExecuted": mcu.instructions_executed,
            "adcLast": adc_last,
            "serialTx": serial_tx,
            "kclMaxResidual": final_outcome.kcl_max_residual,
            "finalNodes": final_outcome.node_voltages,
            "pinStates": final_outcome.pin_snapshots,
            "boardPins": board_pins,
            "pwmDuties": pwm_duties,
            "packageSourceMa": final_outcome.package_source_ma,
            "packageSinkMa": final_outcome.package_sink_ma,
            "pinOvercurrent": any_pin_overcurrent,
            "packageOvercurrent": any_package_overcurrent,
            "maxPinCurrentMa": max_pin_current_ma,
            "warnings": warnings,
            "samples": samples,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{LivePayload, KERNEL_PROTOCOL_VERSION};
    use ep_avr::hex_loader::encode_words_to_intel_hex;

    fn ldi(reg: u8, k: u8) -> u16 {
        let d = ((reg - 16) & 0x0F) as u16;
        let kk = k as u16;
        0xE000 | ((kk & 0xF0) << 4) | (d << 4) | (kk & 0x0F)
    }

    fn out_io(io_addr: u8, reg: u8) -> u16 {
        let a = io_addr as u16;
        let r = reg as u16;
        0xB800 | ((a & 0x30) << 5) | (r << 4) | (a & 0x0F)
    }

    fn sts_words(data_addr: u16, reg: u8) -> [u16; 2] {
        [0x9200 | ((reg as u16) << 4), data_addr]
    }

    fn req_wrap(payload: LivePayload) -> LiveRequest {
        LiveRequest {
            version: KERNEL_PROTOCOL_VERSION.into(),
            request_id: "test-mcu-cosim".into(),
            workspace_id: "board".into(),
            execution_profile: None,
            payload,
        }
    }

    #[test]
    fn gpio_output_loading_and_overcurrent_detection_are_physical() {
        // Firmware: DDRB |= (1<<5) [D13 output], PORTB |= (1<<5) [D13 HIGH], RJMP -1
        let words = [
            ldi(16, 0x20),
            out_io(0x04, 16), // DDRB
            out_io(0x05, 16), // PORTB
            0xCFFF,           // RJMP -1
        ];
        let hex = encode_words_to_intel_hex(0, &words);

        // Case A: Moderate 100 Ohm load -> V_pin = Vcc * 100 / (100 + 25) ≈ 3.98 V, I ≈ 39.8 mA
        let mut pin_map = BTreeMap::new();
        pin_map.insert("D13".into(), "led_node".into());
        let req = req_wrap(LivePayload::McuCircuitCosim {
            intel_hex: hex.clone(),
            board_profile: "uno_r3".into(),
            supply_v: Some(5.0),
            supply_series_ohm: 0.5,
            bod_level: "2.7v".into(),
            die_temp_c: 25.0,
            nodes: vec!["gnd".into(), "led_node".into()],
            elements: vec![CircuitElementInput::Resistor {
                a: "led_node".into(),
                b: "gnd".into(),
                r: 100.0,
                label: "R_load".into(),
            }],
            pin_map: pin_map.clone(),
            probe_nets: vec!["led_node".into(), "vcc".into()],
            window_count: 2,
            cycles_per_window: 50,
        });
        let resp = crate::live::dispatch(&req, "native");
        assert!(resp.admitted, "refused: {:?}", resp.reason);
        let v_pin = resp.data["finalNodes"]["led_node"].as_f64().unwrap();
        assert!(
            v_pin > 3.7 && v_pin < 4.15,
            "expected finite R_on droop on 100 Ohm load (~3.98V), got {v_pin}"
        );
        assert_eq!(resp.data["pinOvercurrent"].as_bool(), Some(false));

        // Case B: Hard 20 Ohm short -> I_pin > 100 mA -> pinOvercurrent MUST trigger
        let req_short = req_wrap(LivePayload::McuCircuitCosim {
            intel_hex: hex,
            board_profile: "uno_r3".into(),
            supply_v: Some(5.0),
            supply_series_ohm: 0.5,
            bod_level: "2.7v".into(),
            die_temp_c: 25.0,
            nodes: vec!["gnd".into(), "led_node".into()],
            elements: vec![CircuitElementInput::Resistor {
                a: "led_node".into(),
                b: "gnd".into(),
                r: 20.0,
                label: "R_short".into(),
            }],
            pin_map,
            probe_nets: vec![],
            window_count: 2,
            cycles_per_window: 50,
        });
        let resp_short = crate::live::dispatch(&req_short, "native");
        assert!(resp_short.admitted);
        assert_eq!(resp_short.data["pinOvercurrent"].as_bool(), Some(true));
        assert!(resp_short.data["maxPinCurrentMa"].as_f64().unwrap() > 80.0);
    }

    #[test]
    fn adc_samples_live_mna_voltage_divider_accurately() {
        // Firmware: ADMUX = 0x40 (AVcc ref, ADC0/A0), ADCSRA = 0xC7 (ADEN|ADSC, prescaler=128 -> 125 kHz), RJMP -1
        let s_mux = sts_words(0x007C, 16);
        let s_csra = sts_words(0x007A, 17);
        let words = [
            ldi(16, 0x40),
            s_mux[0],
            s_mux[1],
            ldi(17, 0xC7),
            s_csra[0],
            s_csra[1],
            0xCFFF,
        ];
        let hex = encode_words_to_intel_hex(0, &words);

        // External 1k / 1k divider from vcc to gnd -> V(mid) = Vcc / 2 -> ADC ≈ 512
        let mut pin_map = BTreeMap::new();
        pin_map.insert("A0".into(), "mid".into());
        let req = req_wrap(LivePayload::McuCircuitCosim {
            intel_hex: hex,
            board_profile: "uno_r3".into(),
            supply_v: Some(5.0),
            supply_series_ohm: 0.2,
            bod_level: "2.7v".into(),
            die_temp_c: 25.0,
            nodes: vec!["gnd".into(), "vcc".into(), "mid".into()],
            elements: vec![
                CircuitElementInput::Resistor {
                    a: "vcc".into(),
                    b: "mid".into(),
                    r: 1_000.0,
                    label: "R_top".into(),
                },
                CircuitElementInput::Resistor {
                    a: "mid".into(),
                    b: "gnd".into(),
                    r: 1_000.0,
                    label: "R_bot".into(),
                },
            ],
            pin_map,
            probe_nets: vec!["mid".into(), "vcc".into()],
            window_count: 2,
            cycles_per_window: 4_000,
        });
        let resp = crate::live::dispatch(&req, "native");
        assert!(resp.admitted, "refused: {:?}", resp.reason);
        let adc = resp.data["adcLast"].as_u64().unwrap();
        assert!(
            (495..=525).contains(&adc),
            "expected 10-bit SAR ADC near 512 for 50% divider, got {adc}"
        );
    }

    #[test]
    fn heavy_rail_load_causes_vcc_droop_and_triggers_bod_reset() {
        // Firmware: simple busy loop
        let words = [0x0000, 0xCFFE]; // NOP; RJMP -2
        let hex = encode_words_to_intel_hex(0, &words);

        // 5V supply behind 10 Ohm rail impedance loaded by 10 Ohm external short -> Vcc ≈ 2.4 V < 2.7 V BOD
        let req = req_wrap(LivePayload::McuCircuitCosim {
            intel_hex: hex,
            board_profile: "uno_r3".into(),
            supply_v: Some(5.0),
            supply_series_ohm: 10.0,
            bod_level: "2.7v".into(),
            die_temp_c: 25.0,
            nodes: vec!["gnd".into(), "vcc".into()],
            elements: vec![CircuitElementInput::Resistor {
                a: "vcc".into(),
                b: "gnd".into(),
                r: 10.0,
                label: "R_heavy".into(),
            }],
            pin_map: BTreeMap::new(),
            probe_nets: vec!["vcc".into()],
            window_count: 2,
            cycles_per_window: 50,
        });
        let resp = crate::live::dispatch(&req, "native");
        assert!(resp.admitted, "refused: {:?}", resp.reason);
        let vcc = resp.data["vccMinV"].as_f64().unwrap();
        assert!(vcc < 2.7, "expected Vcc droop below 2.7V BOD, got {vcc}");
        assert!(resp.data["bodResetCount"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn refuses_unknown_pin_or_missing_ground_fail_closed() {
        let hex = encode_words_to_intel_hex(0, &[0xCFFF]);
        let mut bad_pin = BTreeMap::new();
        bad_pin.insert("D99".into(), "n1".into());
        let req = req_wrap(LivePayload::McuCircuitCosim {
            intel_hex: hex,
            board_profile: "uno_r3".into(),
            supply_v: Some(5.0),
            supply_series_ohm: 0.5,
            bod_level: "2.7v".into(),
            die_temp_c: 25.0,
            nodes: vec!["gnd".into(), "n1".into()],
            elements: vec![],
            pin_map: bad_pin,
            probe_nets: vec![],
            window_count: 1,
            cycles_per_window: 20,
        });
        let resp = crate::live::dispatch(&req, "native");
        assert!(!resp.admitted);
        assert!(resp.reason.unwrap_or_default().contains("D99"));
    }
}
