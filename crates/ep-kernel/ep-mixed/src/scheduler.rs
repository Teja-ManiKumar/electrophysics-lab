//! Picosecond (`u64`) lockstep mixed-signal coordinator bridging discrete digital
//! logic islands and continuous `ep-circuit` transient MNA with secant rollback.

use crate::adc_bridge::{AdcPinConfig, AdcPinState};
use crate::dac_bridge::{DacPinConfig, DacPinState, MixedLogicLevel, RadixProfile};
use crate::soa_guard::{SoaGuard, SoaPinLimits, SoaViolation};
use ep_circuit::{
    admission, ClampDiode, RailNortonStamp, TransientCircuit, TransientError, TransientOptions,
    TransientState,
};
use ep_core::TrialFailureFlag;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MixedEvent {
    SetDac {
        dac_idx: usize,
        level: MixedLogicLevel,
    },
    SetGateInput {
        gate_idx: usize,
        input_idx: usize,
        level: MixedLogicLevel,
    },
    CommitGateOutput {
        gate_idx: usize,
        level: MixedLogicLevel,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct QueueItem {
    time_ps: u64,
    seq: u64,
    event: MixedEvent,
}

impl Ord for QueueItem {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.time_ps, self.seq).cmp(&(other.time_ps, other.seq))
    }
}

impl PartialOrd for QueueItem {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Deterministic `(time_ps, seq)` priority queue matching `ep-logic`'s ordering contract.
#[derive(Debug, Default)]
pub struct MixedEventQueue {
    heap: BinaryHeap<Reverse<QueueItem>>,
    seq: u64,
}

impl MixedEventQueue {
    pub fn push(&mut self, time_ps: u64, event: MixedEvent) {
        self.seq += 1;
        self.heap.push(Reverse(QueueItem {
            time_ps,
            seq: self.seq,
            event,
        }));
    }

    pub fn peek_time(&self) -> Option<u64> {
        self.heap.peek().map(|Reverse(i)| i.time_ps)
    }

    pub fn pop(&mut self) -> Option<(u64, MixedEvent)> {
        self.heap.pop().map(|Reverse(i)| (i.time_ps, i.event))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GateKind {
    Buf,
    Not,
    And,
    Or,
    Nand,
    Nor,
    Xor,
}

#[derive(Debug, Clone)]
pub struct DigitalGate {
    pub id: String,
    pub kind: GateKind,
    pub radix: RadixProfile,
    pub delay_ps: u64,
    pub inputs: Vec<MixedLogicLevel>,
    pub output: MixedLogicLevel,
    pending_output: Option<MixedLogicLevel>,
}

impl DigitalGate {
    pub fn new(id: impl Into<String>, kind: GateKind, radix: RadixProfile, delay_ps: u64) -> Self {
        let arity = match kind {
            GateKind::Buf | GateKind::Not => 1,
            _ => 2,
        };
        Self {
            id: id.into(),
            kind,
            radix,
            delay_ps,
            inputs: vec![MixedLogicLevel::Digit(0); arity],
            output: MixedLogicLevel::Digit(0),
            pending_output: None,
        }
    }

    pub fn eval(&self) -> MixedLogicLevel {
        let r = self.radix.levels();
        let max_d = r - 1;
        let get = |idx: usize| -> Option<u8> {
            match self
                .inputs
                .get(idx)
                .copied()
                .unwrap_or(MixedLogicLevel::HighZ)
            {
                MixedLogicLevel::Digit(d) => Some(d.min(max_d)),
                MixedLogicLevel::HighZ | MixedLogicLevel::MetastableX => None,
            }
        };
        match self.kind {
            GateKind::Buf => match get(0) {
                Some(a) => MixedLogicLevel::Digit(a),
                None => MixedLogicLevel::HighZ,
            },
            GateKind::Not => match get(0) {
                Some(a) => MixedLogicLevel::Digit(max_d - a),
                None => MixedLogicLevel::HighZ,
            },
            GateKind::And => match (get(0), get(1)) {
                (Some(a), Some(b)) => MixedLogicLevel::Digit(a.min(b)),
                _ => MixedLogicLevel::HighZ,
            },
            GateKind::Or => match (get(0), get(1)) {
                (Some(a), Some(b)) => MixedLogicLevel::Digit(a.max(b)),
                _ => MixedLogicLevel::HighZ,
            },
            GateKind::Nand => match (get(0), get(1)) {
                (Some(a), Some(b)) => MixedLogicLevel::Digit(max_d - a.min(b)),
                _ => MixedLogicLevel::HighZ,
            },
            GateKind::Nor => match (get(0), get(1)) {
                (Some(a), Some(b)) => MixedLogicLevel::Digit(max_d - a.max(b)),
                _ => MixedLogicLevel::HighZ,
            },
            GateKind::Xor => match (get(0), get(1)) {
                (Some(a), Some(b)) => MixedLogicLevel::Digit((a + b) % r),
                _ => MixedLogicLevel::HighZ,
            },
        }
    }
}

#[derive(Debug, Clone)]
enum FanoutTarget {
    GateInput { gate_idx: usize, input_idx: usize },
    Dac { dac_idx: usize },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveformSample {
    pub time_ps: u64,
    pub node_voltages: Vec<f64>,
    pub dac_currents_a: Vec<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MixedRunSummary {
    pub end_ps: u64,
    pub analog_steps: u64,
    pub digital_events: u64,
    pub threshold_rollbacks: u64,
    pub waveform_sha256: String,
    pub soa_violations: Vec<SoaViolation>,
    pub thermal_flags: Vec<TrialFailureFlag>,
    pub samples: Vec<WaveformSample>,
}

#[derive(Debug, Clone)]
pub enum MixedError {
    Circuit(TransientError),
    UnknownId(String),
    NotInitialized,
    StepBudgetExceeded(u64),
    Cancelled,
}

impl std::fmt::Display for MixedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MixedError::Circuit(e) => write!(f, "analog solver error: {e}"),
            MixedError::UnknownId(id) => write!(f, "unknown mixed-signal endpoint: {id}"),
            MixedError::NotInitialized => write!(f, "scheduler not initialized"),
            MixedError::StepBudgetExceeded(n) => write!(f, "step budget exceeded ({n} steps)"),
            MixedError::Cancelled => write!(f, "mixed-signal simulation cancelled"),
        }
    }
}

impl std::error::Error for MixedError {}

pub struct MixedScheduler {
    pub circuit: TransientCircuit,
    pub opts: TransientOptions,
    pub state: Option<TransientState>,
    pub dac_pins: Vec<DacPinState>,
    pub adc_pins: Vec<AdcPinState>,
    pub gates: Vec<DigitalGate>,
    pub soa: SoaGuard,
    pub max_analog_step_ps: u64,
    pub max_total_steps: u64,
    pub now_ps: u64,
    suggested_step_ps: u64,
    queue: MixedEventQueue,
    adc_fanout: Vec<Vec<FanoutTarget>>,
    gate_fanout: Vec<Vec<FanoutTarget>>,
    dac_index: BTreeMap<String, usize>,
    adc_index: BTreeMap<String, usize>,
    gate_index: BTreeMap<String, usize>,
    pub samples: Vec<WaveformSample>,
    pub adc_transitions: Vec<(u64, String, MixedLogicLevel)>,
    analog_steps: u64,
    digital_events: u64,
    threshold_rollbacks: u64,
    cancel_flag: Option<Arc<AtomicBool>>,
}

impl MixedScheduler {
    pub fn new(
        circuit: TransientCircuit,
        opts: TransientOptions,
        soa_limits: SoaPinLimits,
    ) -> Self {
        Self {
            circuit,
            opts,
            state: None,
            dac_pins: Vec::new(),
            adc_pins: Vec::new(),
            gates: Vec::new(),
            soa: SoaGuard::new(soa_limits),
            max_analog_step_ps: 2_000, // 2 ns default ceiling
            max_total_steps: 500_000,
            now_ps: 0,
            suggested_step_ps: u64::MAX,
            queue: MixedEventQueue::default(),
            adc_fanout: Vec::new(),
            gate_fanout: Vec::new(),
            dac_index: BTreeMap::new(),
            adc_index: BTreeMap::new(),
            gate_index: BTreeMap::new(),
            samples: Vec::new(),
            adc_transitions: Vec::new(),
            analog_steps: 0,
            digital_events: 0,
            threshold_rollbacks: 0,
            cancel_flag: None,
        }
    }

    pub fn set_cancel_flag(&mut self, flag: Arc<AtomicBool>) {
        self.cancel_flag = Some(flag);
    }

    pub fn add_dac_pin(
        &mut self,
        cfg: DacPinConfig,
        initial: MixedLogicLevel,
    ) -> Result<usize, MixedError> {
        let idx = self.dac_pins.len();
        if cfg.c_pin_f > 0.0 {
            self.circuit
                .add_capacitor_by_index(
                    cfg.pin_node,
                    cfg.vss_node,
                    cfg.c_pin_f,
                    None,
                    &format!("C_pin_{}", cfg.id),
                )
                .map_err(MixedError::Circuit)?;
        }
        if cfg.esd_clamps_enabled {
            self.circuit
                .add_clamp_diode(ClampDiode::esd_default(
                    format!("D_esd_hi_{}", cfg.id),
                    cfg.pin_node,
                    cfg.vdd_node,
                ))
                .map_err(MixedError::Circuit)?;
            self.circuit
                .add_clamp_diode(ClampDiode::esd_default(
                    format!("D_esd_lo_{}", cfg.id),
                    cfg.vss_node,
                    cfg.pin_node,
                ))
                .map_err(MixedError::Circuit)?;
        }
        self.dac_index.insert(cfg.id.clone(), idx);
        self.dac_pins.push(DacPinState::new(cfg, initial));
        Ok(idx)
    }

    pub fn add_adc_pin(&mut self, cfg: AdcPinConfig) -> Result<usize, MixedError> {
        let idx = self.adc_pins.len();
        if cfg.c_in_f > 0.0 {
            self.circuit
                .add_capacitor_by_index(
                    cfg.pin_node,
                    cfg.vss_node,
                    cfg.c_in_f,
                    None,
                    &format!("C_in_{}", cfg.id),
                )
                .map_err(MixedError::Circuit)?;
        }
        self.adc_index.insert(cfg.id.clone(), idx);
        self.adc_pins.push(AdcPinState::new(cfg));
        self.adc_fanout.push(Vec::new());
        Ok(idx)
    }

    pub fn add_gate(&mut self, gate: DigitalGate) -> usize {
        let idx = self.gates.len();
        self.gate_index.insert(gate.id.clone(), idx);
        self.gates.push(gate);
        self.gate_fanout.push(Vec::new());
        idx
    }

    pub fn connect_adc_to_gate(
        &mut self,
        adc_id: &str,
        gate_id: &str,
        input_idx: usize,
    ) -> Result<(), MixedError> {
        let a = *self
            .adc_index
            .get(adc_id)
            .ok_or_else(|| MixedError::UnknownId(adc_id.to_string()))?;
        let g = *self
            .gate_index
            .get(gate_id)
            .ok_or_else(|| MixedError::UnknownId(gate_id.to_string()))?;
        self.adc_fanout[a].push(FanoutTarget::GateInput {
            gate_idx: g,
            input_idx,
        });
        Ok(())
    }

    pub fn connect_gate_to_gate(
        &mut self,
        from_gate_id: &str,
        to_gate_id: &str,
        input_idx: usize,
    ) -> Result<(), MixedError> {
        let from = *self
            .gate_index
            .get(from_gate_id)
            .ok_or_else(|| MixedError::UnknownId(from_gate_id.to_string()))?;
        let to = *self
            .gate_index
            .get(to_gate_id)
            .ok_or_else(|| MixedError::UnknownId(to_gate_id.to_string()))?;
        self.gate_fanout[from].push(FanoutTarget::GateInput {
            gate_idx: to,
            input_idx,
        });
        Ok(())
    }

    pub fn connect_gate_to_dac(&mut self, gate_id: &str, dac_id: &str) -> Result<(), MixedError> {
        let g = *self
            .gate_index
            .get(gate_id)
            .ok_or_else(|| MixedError::UnknownId(gate_id.to_string()))?;
        let d = *self
            .dac_index
            .get(dac_id)
            .ok_or_else(|| MixedError::UnknownId(dac_id.to_string()))?;
        self.gate_fanout[g].push(FanoutTarget::Dac { dac_idx: d });
        Ok(())
    }

    pub fn schedule_dac_level(
        &mut self,
        time_ps: u64,
        dac_id: &str,
        level: MixedLogicLevel,
    ) -> Result<(), MixedError> {
        let d = *self
            .dac_index
            .get(dac_id)
            .ok_or_else(|| MixedError::UnknownId(dac_id.to_string()))?;
        self.queue
            .push(time_ps, MixedEvent::SetDac { dac_idx: d, level });
        Ok(())
    }

    pub fn initialize(&mut self) -> Result<(), MixedError> {
        let stamps = self.stamps_at(0);
        let st = self
            .circuit
            .initialize(&stamps, &self.opts, admission())
            .map_err(MixedError::Circuit)?;

        for a_idx in 0..self.adc_pins.len() {
            let cfg = &self.adc_pins[a_idx].config;
            let vp = TransientCircuit::node_voltage(&st, cfg.pin_node);
            let vdd = TransientCircuit::node_voltage(&st, cfg.vdd_node);
            let vss = TransientCircuit::node_voltage(&st, cfg.vss_node);
            if let Some(level) = self.adc_pins[a_idx].sample(0, vp, vdd, vss, true) {
                for tgt in self.adc_fanout[a_idx].clone() {
                    self.enqueue_target(0, tgt, level);
                }
            }
        }

        for g_idx in 0..self.gates.len() {
            let out = self.gates[g_idx].eval();
            let delay = self.gates[g_idx].delay_ps;
            self.gates[g_idx].pending_output = Some(out);
            self.queue.push(
                delay,
                MixedEvent::CommitGateOutput {
                    gate_idx: g_idx,
                    level: out,
                },
            );
        }

        self.state = Some(st);
        self.record_sample(0, 0.0);
        Ok(())
    }

    pub fn run_until(&mut self, end_ps: u64) -> Result<MixedRunSummary, MixedError> {
        if self.state.is_none() {
            return Err(MixedError::NotInitialized);
        }

        let mut loop_steps = 0u64;
        while self.now_ps < end_ps {
            if (loop_steps & 63) == 0 {
                if let Some(flag) = &self.cancel_flag {
                    if flag.load(Ordering::Relaxed) {
                        return Err(MixedError::Cancelled);
                    }
                }
            }
            loop_steps += 1;
            if loop_steps > self.max_total_steps {
                return Err(MixedError::StepBudgetExceeded(self.max_total_steps));
            }

            // 1. Drain all digital events at `<= now_ps`.
            self.drain_events_at(self.now_ps);

            // 2. Choose next analog target timestamp.
            let step_cap_ps = self.suggested_step_ps.clamp(1, self.max_analog_step_ps);
            let mut target_ps = end_ps.min(self.now_ps.saturating_add(step_cap_ps));
            if let Some(ev_t) = self.queue.peek_time() {
                if ev_t > self.now_ps {
                    target_ps = target_ps.min(ev_t);
                }
            }
            for dac in &self.dac_pins {
                if let Some(ramp_end) = dac.next_ramp_end_ps(self.now_ps) {
                    let fine_step = (dac.config.tau_rise_ps / 16).max(1);
                    target_ps = target_ps
                        .min(ramp_end)
                        .min(self.now_ps.saturating_add(fine_step));
                }
            }
            if target_ps <= self.now_ps {
                target_ps = (self.now_ps + 1).min(end_ps);
            }

            // 3. Tentative analog step from `now_ps` to `target_ps`.
            let prev_state = self.state.as_ref().unwrap().clone();
            let dt_ps = target_ps - self.now_ps;
            let start_ps = self.now_ps as f64;
            let mut cand_state = prev_state.clone();
            let step_report = self
                .circuit
                .step_with_stamps(
                    &mut cand_state,
                    (dt_ps as f64) * 1e-12,
                    |offset_s| self.stamps_at_f64(start_ps + offset_s * 1e12),
                    &self.opts,
                )
                .map_err(MixedError::Circuit)?;

            // 4. Exact < 1 ps Brent/secant threshold-crossing check across all ADC bridges.
            let mut crossing_candidate: Option<(usize, f64, f64, f64)> = None;
            for (a_idx, adc) in self.adc_pins.iter().enumerate() {
                let c = &adc.config;
                let v_prev = TransientCircuit::node_voltage(&prev_state, c.pin_node)
                    - TransientCircuit::node_voltage(&prev_state, c.vss_node);
                let v_curr = TransientCircuit::node_voltage(&cand_state, c.pin_node)
                    - TransientCircuit::node_voltage(&cand_state, c.vss_node);
                let span = TransientCircuit::node_voltage(&cand_state, c.vdd_node)
                    - TransientCircuit::node_voltage(&cand_state, c.vss_node);
                if let Some(u) = adc.crossing_fraction(v_prev, v_curr, span) {
                    let (up, dn) = adc.active_thresholds(span);
                    let th = if v_curr > v_prev { up } else { dn };
                    let better = match crossing_candidate {
                        Some((_, cur_u, _, _)) => u < cur_u,
                        None => true,
                    };
                    if better {
                        if let Some(th_v) = th {
                            let sign = if v_curr > v_prev { 1.0 } else { -1.0 };
                            crossing_candidate = Some((a_idx, u, th_v, sign));
                        }
                    }
                }
            }

            // Roll back and converge onto exact crossing `t* in (t_n, t_{n+1})` to < 1 ps via Brent/secant.
            let (final_ps, rolled_back) = if let Some((a_idx, _u, th_v, sign)) = crossing_candidate
            {
                if dt_ps > 1 {
                    let adc_cfg = self.adc_pins[a_idx].config.clone();
                    let eval_crossing =
                        |offset_ps: f64| -> Result<(f64, TransientState), MixedError> {
                            let clamped_s = (offset_ps * 1e-12).max(1e-15);
                            let mut st_try = prev_state.clone();
                            self.circuit
                                .step_with_stamps(
                                    &mut st_try,
                                    clamped_s,
                                    |os| self.stamps_at_f64(start_ps + os * 1e12),
                                    &self.opts,
                                )
                                .map_err(MixedError::Circuit)?;
                            let v_rel = TransientCircuit::node_voltage(&st_try, adc_cfg.pin_node)
                                - TransientCircuit::node_voltage(&st_try, adc_cfg.vss_node);
                            Ok((sign * (v_rel - th_v), st_try))
                        };

                    let f_a = sign
                        * (TransientCircuit::node_voltage(&prev_state, adc_cfg.pin_node)
                            - TransientCircuit::node_voltage(&prev_state, adc_cfg.vss_node)
                            - th_v);
                    let f_b = sign
                        * (TransientCircuit::node_voltage(&cand_state, adc_cfg.pin_node)
                            - TransientCircuit::node_voltage(&cand_state, adc_cfg.vss_node)
                            - th_v);

                    let root_res = if f_a * f_b <= 0.0 {
                        find_threshold_crossing_brent_ps_with_eval(
                            0.0,
                            dt_ps as f64,
                            f_a,
                            f_b,
                            |off_ps| eval_crossing(off_ps).ok().map(|(val, _)| val),
                        )
                    } else {
                        Err("no sign change".into())
                    };

                    let t_cross_off = match root_res {
                        Ok(xc) => (xc.t_cross_f64_ps.ceil() as u64).clamp(1, dt_ps),
                        Err(_) => ((_u * (dt_ps as f64)).ceil() as u64).clamp(1, dt_ps),
                    };
                    let t_cross = self.now_ps + t_cross_off;
                    if t_cross < target_ps {
                        let (_, exact_state) = eval_crossing(t_cross_off as f64)?;
                        self.threshold_rollbacks += 1;
                        cand_state = exact_state;
                        (t_cross, true)
                    } else {
                        (target_ps, false)
                    }
                } else {
                    (target_ps, false)
                }
            } else {
                (target_ps, false)
            };

            if !rolled_back {
                let next_ps = (step_report.suggested_next_dt_s * 1e12).round();
                if next_ps.is_finite() && next_ps >= 1.0 {
                    self.suggested_step_ps = (next_ps as u64).clamp(1, self.max_analog_step_ps);
                }
            }

            let step_dt_s = ((final_ps - self.now_ps) as f64) * 1e-12;
            self.now_ps = final_ps;
            self.analog_steps += 1;

            // 5. Sample ADC bridges at `final_ps` and enqueue any triggered digital transitions.
            for a_idx in 0..self.adc_pins.len() {
                let c = &self.adc_pins[a_idx].config;
                let vp = TransientCircuit::node_voltage(&cand_state, c.pin_node);
                let vdd = TransientCircuit::node_voltage(&cand_state, c.vdd_node);
                let vss = TransientCircuit::node_voltage(&cand_state, c.vss_node);
                if let Some(new_lvl) = self.adc_pins[a_idx].sample(final_ps, vp, vdd, vss, false) {
                    self.adc_transitions.push((
                        final_ps,
                        self.adc_pins[a_idx].config.id.clone(),
                        new_lvl,
                    ));
                    for tgt in self.adc_fanout[a_idx].clone() {
                        self.enqueue_target(final_ps, tgt, new_lvl);
                    }
                }
            }

            self.state = Some(cand_state);
            self.record_sample(final_ps, step_dt_s);
        }

        self.drain_events_at(end_ps);

        let max_junction_c = self
            .state
            .as_ref()
            .and_then(|s| s.thermal_c.values().copied().reduce(f64::max));
        let thermal_flags = ep_thermal::evaluate_multidomain_thermal_flags(
            None,
            "pcb_trace",
            None,
            "pcb_fr4",
            max_junction_c,
            "analog_device",
            None,
            "cryo_stage",
            "TT",
        )
        .unwrap_or_default();

        Ok(MixedRunSummary {
            end_ps: self.now_ps,
            analog_steps: self.analog_steps,
            digital_events: self.digital_events,
            threshold_rollbacks: self.threshold_rollbacks,
            waveform_sha256: waveform_sha256_hex(&self.samples),
            soa_violations: self.soa.violations.clone(),
            thermal_flags,
            samples: self.samples.clone(),
        })
    }

    fn drain_events_at(&mut self, time_ps: u64) {
        while let Some(next_t) = self.queue.peek_time() {
            if next_t > time_ps {
                break;
            }
            let (_, ev) = self.queue.pop().unwrap();
            self.digital_events += 1;
            match ev {
                MixedEvent::SetDac { dac_idx, level } => {
                    if self.dac_pins[dac_idx].set_level(time_ps, level)
                        && !self.dac_pins[dac_idx].is_ramping(time_ps)
                    {
                        if let Some(st) = self.state.as_mut() {
                            st.damping_steps_remaining = 2;
                        }
                        self.suggested_step_ps = self
                            .suggested_step_ps
                            .min((self.max_analog_step_ps / 8).max(1));
                    }
                }
                MixedEvent::SetGateInput {
                    gate_idx,
                    input_idx,
                    level,
                } => {
                    if input_idx < self.gates[gate_idx].inputs.len()
                        && self.gates[gate_idx].inputs[input_idx] != level
                    {
                        self.gates[gate_idx].inputs[input_idx] = level;
                        let next_out = self.gates[gate_idx].eval();
                        if next_out != self.gates[gate_idx].output
                            && self.gates[gate_idx].pending_output != Some(next_out)
                        {
                            self.gates[gate_idx].pending_output = Some(next_out);
                            let fire_t = time_ps.saturating_add(self.gates[gate_idx].delay_ps);
                            self.queue.push(
                                fire_t,
                                MixedEvent::CommitGateOutput {
                                    gate_idx,
                                    level: next_out,
                                },
                            );
                        }
                    }
                }
                MixedEvent::CommitGateOutput { gate_idx, level } => {
                    let current_eval = self.gates[gate_idx].eval();
                    self.gates[gate_idx].pending_output = None;
                    if current_eval == level && self.gates[gate_idx].output != level {
                        self.gates[gate_idx].output = level;
                        for tgt in self.gate_fanout[gate_idx].clone() {
                            self.enqueue_target(time_ps, tgt, level);
                        }
                    }
                }
            }
        }
    }

    fn enqueue_target(&mut self, time_ps: u64, target: FanoutTarget, level: MixedLogicLevel) {
        match target {
            FanoutTarget::GateInput {
                gate_idx,
                input_idx,
            } => {
                self.queue.push(
                    time_ps,
                    MixedEvent::SetGateInput {
                        gate_idx,
                        input_idx,
                        level,
                    },
                );
            }
            FanoutTarget::Dac { dac_idx } => {
                self.queue
                    .push(time_ps, MixedEvent::SetDac { dac_idx, level });
            }
        }
    }

    fn stamps_at(&self, time_ps: u64) -> Vec<RailNortonStamp> {
        self.dac_pins.iter().map(|d| d.stamp_at(time_ps)).collect()
    }

    fn stamps_at_f64(&self, time_ps: f64) -> Vec<RailNortonStamp> {
        self.dac_pins
            .iter()
            .map(|d| d.stamp_at_f64(time_ps))
            .collect()
    }

    fn record_sample(&mut self, time_ps: u64, dt_s: f64) {
        let st = match self.state.as_ref() {
            Some(s) => s,
            None => return,
        };
        let n_nodes = self.circuit.n_nodes();
        let mut node_voltages = Vec::with_capacity(n_nodes);
        for idx in 0..n_nodes {
            node_voltages.push(TransientCircuit::node_voltage(st, idx));
        }

        let mut dac_currents_a = Vec::with_capacity(self.dac_pins.len());
        for dac in &self.dac_pins {
            let stamp = dac.stamp_at(time_ps);
            let vp = node_voltages[dac.config.pin_node];
            let vdd = node_voltages[dac.config.vdd_node];
            let vss = node_voltages[dac.config.vss_node];
            let i_out = stamp.output_current(vp, vdd, vss);
            dac_currents_a.push(i_out);
            self.soa
                .observe_pin(time_ps, dt_s, &dac.config.id, i_out, vp, vdd, vss);
        }

        for i in 0..self.dac_pins.len() {
            if self.dac_pins[i].is_high_z() {
                continue;
            }
            for j in (i + 1)..self.dac_pins.len() {
                if self.dac_pins[j].is_high_z() {
                    continue;
                }
                if self.dac_pins[i].config.pin_node == self.dac_pins[j].config.pin_node {
                    let da =
                        (self.dac_pins[i].target_alpha() - self.dac_pins[j].target_alpha()).abs();
                    if da > 0.05 {
                        self.soa
                            .observe_contention(time_ps, &self.dac_pins[i].config.id, da);
                        self.soa
                            .observe_contention(time_ps, &self.dac_pins[j].config.id, da);
                    }
                }
            }
        }

        self.samples.push(WaveformSample {
            time_ps,
            node_voltages,
            dac_currents_a,
        });
    }
}

/// Result of exact `< 1 ps` Brent/secant analog threshold-crossing root finding.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThresholdCrossing {
    pub t_cross_f64_ps: f64,
    pub t_cross_u64_ps: u64,
    pub iterations: usize,
    pub residual: f64,
}

/// Bracketed Brent/secant root finder locating `f(t*) = 0` inside `[t_a_ps, t_b_ps]`
/// to sub-picosecond (`<= 1e-4 ps`) tolerance.
pub fn find_threshold_crossing_brent_ps<F>(
    t_a_ps: f64,
    t_b_ps: f64,
    mut eval_f: F,
) -> Result<ThresholdCrossing, String>
where
    F: FnMut(f64) -> f64,
{
    if !t_a_ps.is_finite() || !t_b_ps.is_finite() || t_b_ps <= t_a_ps {
        return Err("invalid crossing bracket [t_a_ps, t_b_ps]".into());
    }
    let f_a = eval_f(t_a_ps);
    let f_b = eval_f(t_b_ps);
    find_threshold_crossing_brent_ps_with_eval(t_a_ps, t_b_ps, f_a, f_b, |t| Some(eval_f(t)))
}

fn find_threshold_crossing_brent_ps_with_eval<F>(
    t_a_ps: f64,
    t_b_ps: f64,
    fa_in: f64,
    fb_in: f64,
    mut eval_f: F,
) -> Result<ThresholdCrossing, String>
where
    F: FnMut(f64) -> Option<f64>,
{
    if !fa_in.is_finite() || !fb_in.is_finite() {
        return Err("non-finite residual at crossing bracket endpoints".into());
    }
    if fa_in == 0.0 {
        return Ok(ThresholdCrossing {
            t_cross_f64_ps: t_a_ps,
            t_cross_u64_ps: t_a_ps.max(0.0).round() as u64,
            iterations: 0,
            residual: 0.0,
        });
    }
    if fb_in == 0.0 {
        return Ok(ThresholdCrossing {
            t_cross_f64_ps: t_b_ps,
            t_cross_u64_ps: t_b_ps.max(0.0).round() as u64,
            iterations: 0,
            residual: 0.0,
        });
    }
    if fa_in.signum() == fb_in.signum() {
        return Err(format!(
            "crossing bracket does not straddle zero: f({t_a_ps})={fa_in:.4e}, f({t_b_ps})={fb_in:.4e}"
        ));
    }

    let mut a = t_a_ps;
    let mut b = t_b_ps;
    let mut fa = fa_in;
    let mut fb = fb_in;
    if fa.abs() < fb.abs() {
        std::mem::swap(&mut a, &mut b);
        std::mem::swap(&mut fa, &mut fb);
    }
    let mut c = a;
    let mut fc = fa;
    let mut d = b - a;
    let mut mflag = true;

    let tol_ps = 1.0e-4_f64;
    let tol_f = 1.0e-15_f64;

    for iter in 1..=64 {
        if fb.abs() <= tol_f || (b - a).abs() <= tol_ps {
            return Ok(ThresholdCrossing {
                t_cross_f64_ps: b,
                t_cross_u64_ps: b.max(0.0).round() as u64,
                iterations: iter,
                residual: fb,
            });
        }
        let mut s = if (fa - fc).abs() > 1e-30 && (fb - fc).abs() > 1e-30 {
            // Inverse quadratic interpolation.
            a * fb * fc / ((fa - fb) * (fa - fc))
                + b * fa * fc / ((fb - fa) * (fb - fc))
                + c * fa * fb / ((fc - fa) * (fc - fb))
        } else {
            // Secant step.
            b - fb * (b - a) / (fb - fa)
        };

        let lo_bound = (3.0 * a + b) * 0.25;
        let cond1 = !((s > lo_bound.min(b)) && (s < lo_bound.max(b)));
        let cond2 = mflag && (s - b).abs() >= (b - c).abs() * 0.5;
        let cond3 = !mflag && (s - b).abs() >= (c - d).abs() * 0.5;
        let cond4 = mflag && (b - c).abs() < tol_ps;
        let cond5 = !mflag && (c - d).abs() < tol_ps;
        if cond1 || cond2 || cond3 || cond4 || cond5 || !s.is_finite() {
            s = 0.5 * (a + b);
            mflag = true;
        } else {
            mflag = false;
        }

        let fs = eval_f(s).ok_or_else(|| "analog evaluation failed during rollback".to_string())?;
        if !fs.is_finite() {
            return Err("non-finite residual during Brent rollback".into());
        }
        d = c;
        c = b;
        fc = fb;
        if fa.signum() != fs.signum() {
            b = s;
            fb = fs;
        } else {
            a = s;
            fa = fs;
        }
        if fa.abs() < fb.abs() {
            std::mem::swap(&mut a, &mut b);
            std::mem::swap(&mut fa, &mut fb);
        }
    }

    Ok(ThresholdCrossing {
        t_cross_f64_ps: b,
        t_cross_u64_ps: b.max(0.0).round() as u64,
        iterations: 64,
        residual: fb,
    })
}

/// Deterministic SHA-256 fingerprint over canonical IEEE-754 little-endian waveform buffers.
pub fn waveform_sha256_hex(samples: &[WaveformSample]) -> String {
    let mut hasher = Sha256::new();
    for s in samples {
        hasher.update(s.time_ps.to_le_bytes());
        for &v in &s.node_voltages {
            let norm = if v == 0.0 { 0.0_f64 } else { v };
            hasher.update(norm.to_bits().to_le_bytes());
        }
        for &i in &s.dac_currents_a {
            let norm = if i == 0.0 { 0.0_f64 } else { i };
            hasher.update(norm.to_bits().to_le_bytes());
        }
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}
