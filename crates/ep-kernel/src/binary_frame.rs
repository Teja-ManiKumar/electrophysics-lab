//! Phase 3A — Zero-JSON binary waveform framing (`EPWF`) for native Tauri IPC and `ep-kernel-wasm`.
//!
//! Layout (all little-endian):
//! - bytes 0..4:   magic = 0x4550_5746 ("EPWF")
//! - bytes 4..8:   version = 1 (u32)
//! - bytes 8..12:  num_channels (u32)
//! - bytes 12..16: num_samples (u32)
//! - next 8 * num_samples bytes: timestamps_ps as IEEE-754 f64
//! - for each channel 0..num_channels: 4 * num_samples bytes as IEEE-754 f32

#![forbid(unsafe_code)]

use ep_circuit::{Netlist, TransientCircuit, TransientOptions};
use ep_mixed::{
    AdcPinConfig, DacPinConfig, DigitalGate, GateKind, MixedLogicLevel, MixedScheduler,
    RadixProfile, SoaPinLimits, WaveformSample,
};
use serde_json::Value;

pub const EPWF_MAGIC: u32 = 0x4550_5746;
pub const EPWF_VERSION: u32 = 1;
pub const EPWF_HEADER_BYTES: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct EpwfFrame {
    pub timestamps_ps: Vec<f64>,
    pub channels: Vec<Vec<f32>>,
}

/// Encode timestamp and channel arrays into a deterministic little-endian `EPWF` binary buffer.
pub fn encode_epwf(timestamps_ps: &[f64], channels: &[Vec<f32>]) -> Result<Vec<u8>, String> {
    let n_samples = timestamps_ps.len();
    let n_channels = channels.len();
    for (idx, ch) in channels.iter().enumerate() {
        if ch.len() != n_samples {
            return Err(format!(
                "channel {idx} length {} != timestamps length {n_samples}",
                ch.len()
            ));
        }
    }
    let ts_bytes = n_samples
        .checked_mul(8)
        .ok_or_else(|| "timestamp byte count overflow".to_string())?;
    let ch_bytes = n_channels
        .checked_mul(n_samples)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| "channel byte count overflow".to_string())?;
    let total_bytes = EPWF_HEADER_BYTES
        .checked_add(ts_bytes)
        .and_then(|v| v.checked_add(ch_bytes))
        .ok_or_else(|| "frame size overflow".to_string())?;

    let mut out = Vec::with_capacity(total_bytes);
    out.extend_from_slice(&EPWF_MAGIC.to_le_bytes());
    out.extend_from_slice(&EPWF_VERSION.to_le_bytes());
    out.extend_from_slice(&(n_channels as u32).to_le_bytes());
    out.extend_from_slice(&(n_samples as u32).to_le_bytes());
    for &t in timestamps_ps {
        let norm = if t == 0.0 { 0.0_f64 } else { t };
        out.extend_from_slice(&norm.to_le_bytes());
    }
    for ch in channels {
        for &v in ch {
            let norm = if v == 0.0 { 0.0_f32 } else { v };
            out.extend_from_slice(&norm.to_le_bytes());
        }
    }
    Ok(out)
}

/// Decode and validate a little-endian `EPWF` binary buffer fail-closed.
pub fn decode_epwf(bytes: &[u8]) -> Result<EpwfFrame, String> {
    if bytes.len() < EPWF_HEADER_BYTES {
        return Err("EPWF buffer shorter than 16-byte header".to_string());
    }
    let magic = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
    if magic != EPWF_MAGIC {
        return Err(format!("invalid EPWF magic 0x{magic:08X}"));
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if version != EPWF_VERSION {
        return Err(format!("unsupported EPWF version {version}"));
    }
    let n_channels = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let n_samples = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;

    let expected = EPWF_HEADER_BYTES
        .checked_add(n_samples.checked_mul(8).ok_or("overflow")?)
        .and_then(|v| {
            v.checked_add(
                n_channels
                    .checked_mul(n_samples)
                    .and_then(|c| c.checked_mul(4))?,
            )
        })
        .ok_or("EPWF byte size overflow")?;
    if bytes.len() != expected {
        return Err(format!(
            "EPWF length mismatch: got {} bytes, expected {expected}",
            bytes.len()
        ));
    }

    let mut offset = EPWF_HEADER_BYTES;
    let mut timestamps_ps = Vec::with_capacity(n_samples);
    for _ in 0..n_samples {
        let t = f64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap());
        timestamps_ps.push(t);
        offset += 8;
    }

    let mut channels = Vec::with_capacity(n_channels);
    for _ in 0..n_channels {
        let mut ch = Vec::with_capacity(n_samples);
        for _ in 0..n_samples {
            let v = f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
            ch.push(v);
            offset += 4;
        }
        channels.push(ch);
    }

    Ok(EpwfFrame {
        timestamps_ps,
        channels,
    })
}

/// Pack `ep_mixed::WaveformSample` rows directly into flat `EPWF` bytes without JSON serialization.
/// Channel layout: `[node_voltages[0..N], dac_currents_a[0..D]]`.
pub fn pack_mixed_samples(samples: &[WaveformSample]) -> Result<Vec<u8>, String> {
    if samples.is_empty() {
        return encode_epwf(&[], &[]);
    }
    let n_nodes = samples[0].node_voltages.len();
    let n_dacs = samples[0].dac_currents_a.len();
    let n_channels = n_nodes + n_dacs;
    let n_samples = samples.len();

    let mut timestamps_ps = Vec::with_capacity(n_samples);
    let mut channels = vec![Vec::with_capacity(n_samples); n_channels];

    for s in samples {
        if s.node_voltages.len() != n_nodes || s.dac_currents_a.len() != n_dacs {
            return Err("inconsistent mixed-signal sample channel width".to_string());
        }
        timestamps_ps.push(s.time_ps as f64);
        for (i, &v) in s.node_voltages.iter().enumerate() {
            channels[i].push(v as f32);
        }
        for (j, &i_a) in s.dac_currents_a.iter().enumerate() {
            channels[n_nodes + j].push(i_a as f32);
        }
    }
    encode_epwf(&timestamps_ps, &channels)
}

/// Execute a `mixedSignalRun` request (bare payload or `LiveRequest` envelope) and emit raw `EPWF` bytes.
pub fn dispatch_mixed_binary(req_json: &str) -> Result<Vec<u8>, String> {
    let root: Value = serde_json::from_str(req_json).map_err(|e| format!("invalid JSON: {e}"))?;
    let p = root.get("payload").unwrap_or(&root);

    let preset = p
        .get("preset")
        .and_then(Value::as_str)
        .unwrap_or("ring_oscillator");
    let end_ps = p.get("endPs").and_then(Value::as_u64).unwrap_or(500_000);
    let vdd_v = p.get("vddV").and_then(Value::as_f64).unwrap_or(5.0);
    let r_ohm = p.get("rOhm").and_then(Value::as_f64).unwrap_or(1_000.0);
    let c_f = p.get("cF").and_then(Value::as_f64).unwrap_or(100e-12);
    let max_pin_current_a = p
        .get("maxPinCurrentA")
        .and_then(Value::as_f64)
        .unwrap_or(0.040);

    if end_ps == 0 || end_ps > 10_000_000 {
        return Err(format!(
            "endPs={end_ps} outside interactive [1, 10_000_000] ps budget"
        ));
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
        return Err("non-physical mixed-signal parameters refused fail-closed".to_string());
    }

    let soa = SoaPinLimits {
        max_pin_current_a,
        ..SoaPinLimits::default()
    };

    let mut sched = match preset {
        "ring_oscillator" => {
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
            let mut s = MixedScheduler::new(tc, TransientOptions::default(), soa);
            s.max_analog_step_ps = 1_000;
            let mut dac = DacPinConfig::cmos_5v("dac_ring", rc_in, vdd, gnd);
            dac.c_pin_f = 0.0;
            dac.tau_rise_ps = 400;
            s.add_dac_pin(dac, MixedLogicLevel::Digit(1))
                .map_err(|e| e.to_string())?;
            let mut adc = AdcPinConfig::cmos_binary("adc_fb", rc_out, vdd, gnd);
            adc.c_in_f = 0.0;
            s.add_adc_pin(adc).map_err(|e| e.to_string())?;
            s.add_gate(DigitalGate::new(
                "inv1",
                GateKind::Not,
                RadixProfile::Binary,
                5_000,
            ));
            s.add_gate(DigitalGate::new(
                "inv2",
                GateKind::Not,
                RadixProfile::Binary,
                5_000,
            ));
            s.add_gate(DigitalGate::new(
                "inv3",
                GateKind::Not,
                RadixProfile::Binary,
                5_000,
            ));
            s.connect_adc_to_gate("adc_fb", "inv1", 0)
                .map_err(|e| e.to_string())?;
            s.connect_gate_to_gate("inv1", "inv2", 0)
                .map_err(|e| e.to_string())?;
            s.connect_gate_to_gate("inv2", "inv3", 0)
                .map_err(|e| e.to_string())?;
            s.connect_gate_to_dac("inv3", "dac_ring")
                .map_err(|e| e.to_string())?;
            s.initialize().map_err(|e| e.to_string())?;
            s
        }
        "bus_contention" => {
            let mut nl = Netlist::new(&["gnd", "vdd", "bus"]);
            nl.add_v_source("vdd", "gnd", vdd_v, "Vdd");
            let tc = TransientCircuit::new(nl);
            let (vdd, gnd, bus) = (
                tc.node_index("vdd").unwrap(),
                tc.node_index("gnd").unwrap(),
                tc.node_index("bus").unwrap(),
            );
            let mut s = MixedScheduler::new(tc, TransientOptions::default(), soa);
            s.add_dac_pin(
                DacPinConfig::cmos_5v("pin_hi", bus, vdd, gnd),
                MixedLogicLevel::Digit(1),
            )
            .map_err(|e| e.to_string())?;
            s.add_dac_pin(
                DacPinConfig::cmos_5v("pin_lo", bus, vdd, gnd),
                MixedLogicLevel::Digit(0),
            )
            .map_err(|e| e.to_string())?;
            s.initialize().map_err(|e| e.to_string())?;
            s
        }
        "q4_staircase" => {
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
            let mut s = MixedScheduler::new(tc, TransientOptions::default(), soa);
            let mut dac = DacPinConfig::cmos_5v("q4_dac", q4_net, vdd, gnd);
            dac.radix = RadixProfile::QuaternaryQ4;
            dac.tau_rise_ps = 500;
            s.add_dac_pin(dac, MixedLogicLevel::Digit(0))
                .map_err(|e| e.to_string())?;
            s.add_adc_pin(AdcPinConfig::multi_radix(
                "q4_adc",
                q4_net,
                vdd,
                gnd,
                RadixProfile::QuaternaryQ4,
            ))
            .map_err(|e| e.to_string())?;
            s.initialize().map_err(|e| e.to_string())?;
            let step = (end_ps / 4).max(1_000);
            s.schedule_dac_level(step, "q4_dac", MixedLogicLevel::Digit(1))
                .map_err(|e| e.to_string())?;
            s.schedule_dac_level(2 * step, "q4_dac", MixedLogicLevel::Digit(2))
                .map_err(|e| e.to_string())?;
            s.schedule_dac_level(3 * step, "q4_dac", MixedLogicLevel::Digit(3))
                .map_err(|e| e.to_string())?;
            s
        }
        "inductive_flyback" => {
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
            let mut s = MixedScheduler::new(tc, TransientOptions::default(), soa);
            s.max_analog_step_ps = 500;
            s.add_dac_pin(
                DacPinConfig::cmos_5v("coil_drv", pin, vdd, gnd),
                MixedLogicLevel::Digit(0),
            )
            .map_err(|e| e.to_string())?;
            s.initialize().map_err(|e| e.to_string())?;
            s.schedule_dac_level(2_000.min(end_ps / 2), "coil_drv", MixedLogicLevel::HighZ)
                .map_err(|e| e.to_string())?;
            s
        }
        other => return Err(format!("unknown mixed-signal preset '{other}'")),
    };

    let summary = sched.run_until(end_ps).map_err(|e| e.to_string())?;
    pack_mixed_samples(&summary.samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epwf_round_trip_and_tamper_refusal() {
        let ts = vec![0.0_f64, 1_000.0, 2_000.0];
        let ch = vec![vec![0.0_f32, 2.5, 5.0], vec![0.0_f32, 0.05, 0.10]];
        let bytes = encode_epwf(&ts, &ch).unwrap();
        assert_eq!(bytes.len(), 16 + 3 * 8 + 2 * 3 * 4);
        let decoded = decode_epwf(&bytes).unwrap();
        assert_eq!(decoded.timestamps_ps, ts);
        assert_eq!(decoded.channels, ch);

        // Truncated or bad-magic frames fail closed
        assert!(decode_epwf(&bytes[..bytes.len() - 4]).is_err());
        let mut bad_magic = bytes;
        bad_magic[0] ^= 0xFF;
        assert!(decode_epwf(&bad_magic).is_err());
    }

    #[test]
    fn dispatch_mixed_binary_packs_bus_contention_with_exact_voltages_and_currents() {
        let req = r#"{"preset":"bus_contention","endPs":20000,"vddV":5.0}"#;
        let bytes = dispatch_mixed_binary(req).unwrap();
        let frame = decode_epwf(&bytes).unwrap();
        // 3 nodes (gnd, vdd, bus) + 2 DAC currents = 5 channels
        assert_eq!(frame.channels.len(), 5);
        assert!(frame.timestamps_ps.len() >= 10);
        let last_bus_v = *frame.channels[2].last().unwrap();
        let last_i_hi = *frame.channels[3].last().unwrap();
        assert!((last_bus_v - 2.50_f32).abs() < 1e-2, "got {last_bus_v}");
        assert!((last_i_hi - 0.100_f32).abs() < 1e-3, "got {last_i_hi}");
    }
}
