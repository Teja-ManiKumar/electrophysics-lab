//! TODO V2-3.3 — Triggerable On-Chip Logic Capture Trace Buffer & IEEE 1364 VCD Exporter.
//!
//! Captures cycle-accurate hardware probe vectors into a pre/post-trigger ring buffer
//! and exports standard VCD waveforms for bus transactions and RVFI retirement traces.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignalProbe {
    pub name: String,
    pub width: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerCondition {
    Always,
    Equals {
        signal: String,
        value: u64,
    },
    NotEquals {
        signal: String,
        value: u64,
    },
    MaskMatch {
        signal: String,
        mask: u64,
        expected: u64,
    },
    RisingEdge {
        signal: String,
        bit: u8,
    },
    FallingEdge {
        signal: String,
        bit: u8,
    },
    AllOf {
        conditions: Vec<TriggerCondition>,
    },
    AnyOf {
        conditions: Vec<TriggerCondition>,
    },
}

impl TriggerCondition {
    pub fn matches(
        &self,
        cur: &BTreeMap<String, u64>,
        prev: Option<&BTreeMap<String, u64>>,
    ) -> bool {
        match self {
            Self::Always => true,
            Self::Equals { signal, value } => cur.get(signal).copied() == Some(*value),
            Self::NotEquals { signal, value } => cur.get(signal).copied() != Some(*value),
            Self::MaskMatch {
                signal,
                mask,
                expected,
            } => cur
                .get(signal)
                .is_some_and(|&v| (v & *mask) == (*expected & *mask)),
            Self::RisingEdge { signal, bit } => {
                let c = (cur.get(signal).copied().unwrap_or(0) >> *bit) & 1;
                let p = (prev.and_then(|m| m.get(signal)).copied().unwrap_or(0) >> *bit) & 1;
                p == 0 && c == 1
            }
            Self::FallingEdge { signal, bit } => {
                let c = (cur.get(signal).copied().unwrap_or(0) >> *bit) & 1;
                let p = (prev.and_then(|m| m.get(signal)).copied().unwrap_or(0) >> *bit) & 1;
                p == 1 && c == 0
            }
            Self::AllOf { conditions } => conditions.iter().all(|c| c.matches(cur, prev)),
            Self::AnyOf { conditions } => conditions.iter().any(|c| c.matches(cur, prev)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturedSample {
    pub cycle: u64,
    pub values: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureState {
    Idle,
    Armed,
    Triggered,
    Captured,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureReport {
    pub state: CaptureState,
    pub depth: usize,
    pub pre_trigger_window: usize,
    pub triggered: bool,
    pub trigger_cycle: Option<u64>,
    pub captured_samples: usize,
    pub probes: Vec<SignalProbe>,
}

#[derive(Debug, Clone)]
pub struct OnChipTraceBuffer {
    probes: Vec<SignalProbe>,
    depth: usize,
    pre_trigger: usize,
    trigger: TriggerCondition,
    state: CaptureState,
    ring: VecDeque<CapturedSample>,
    captured: Vec<CapturedSample>,
    prev_values: Option<BTreeMap<String, u64>>,
    trigger_cycle: Option<u64>,
    post_remaining: usize,
}

impl OnChipTraceBuffer {
    pub fn new(
        probes: Vec<SignalProbe>,
        depth: usize,
        pre_trigger: usize,
        trigger: TriggerCondition,
    ) -> Result<Self, String> {
        if probes.is_empty() {
            return Err("trace buffer requires at least one signal probe".into());
        }
        if !(2..=4096).contains(&depth) {
            return Err(format!("trace buffer depth {depth} out of range 2..=4096"));
        }
        if pre_trigger >= depth {
            return Err(format!(
                "pre_trigger ({pre_trigger}) must be < depth ({depth})"
            ));
        }
        for p in &probes {
            if !(1..=64).contains(&p.width) {
                return Err(format!(
                    "probe '{}' width {} out of range 1..=64",
                    p.name, p.width
                ));
            }
        }
        Ok(Self {
            probes,
            depth,
            pre_trigger,
            trigger,
            state: CaptureState::Idle,
            ring: VecDeque::with_capacity(pre_trigger + 1),
            captured: Vec::with_capacity(depth),
            prev_values: None,
            trigger_cycle: None,
            post_remaining: 0,
        })
    }

    pub fn arm(&mut self) {
        self.state = CaptureState::Armed;
        self.ring.clear();
        self.captured.clear();
        self.prev_values = None;
        self.trigger_cycle = None;
        self.post_remaining = 0;
    }

    pub fn state(&self) -> CaptureState {
        self.state
    }

    pub fn samples(&self) -> &[CapturedSample] {
        &self.captured
    }

    /// Record one clock cycle sample into the on-chip logic capture buffer.
    pub fn sample(&mut self, cycle: u64, raw_values: &BTreeMap<String, u64>) {
        if matches!(self.state, CaptureState::Idle | CaptureState::Captured) {
            return;
        }
        let mut masked = BTreeMap::new();
        for p in &self.probes {
            let mask = if p.width >= 64 {
                u64::MAX
            } else {
                (1u64 << p.width) - 1
            };
            let v = raw_values.get(&p.name).copied().unwrap_or(0) & mask;
            masked.insert(p.name.clone(), v);
        }

        match self.state {
            CaptureState::Armed => {
                if self.trigger.matches(&masked, self.prev_values.as_ref()) {
                    self.state = CaptureState::Triggered;
                    self.trigger_cycle = Some(cycle);
                    while let Some(pre) = self.ring.pop_front() {
                        self.captured.push(pre);
                    }
                    self.captured.push(CapturedSample {
                        cycle,
                        values: masked.clone(),
                    });
                    self.post_remaining = self.depth.saturating_sub(self.captured.len());
                    if self.post_remaining == 0 {
                        self.state = CaptureState::Captured;
                    }
                } else if self.pre_trigger > 0 {
                    if self.ring.len() == self.pre_trigger {
                        self.ring.pop_front();
                    }
                    self.ring.push_back(CapturedSample {
                        cycle,
                        values: masked.clone(),
                    });
                }
            }
            CaptureState::Triggered => {
                self.captured.push(CapturedSample {
                    cycle,
                    values: masked.clone(),
                });
                self.post_remaining = self.post_remaining.saturating_sub(1);
                if self.post_remaining == 0 {
                    self.state = CaptureState::Captured;
                }
            }
            CaptureState::Idle | CaptureState::Captured => {}
        }

        self.prev_values = Some(masked);
    }

    pub fn report(&self) -> CaptureReport {
        CaptureReport {
            state: self.state,
            depth: self.depth,
            pre_trigger_window: self.pre_trigger,
            triggered: self.trigger_cycle.is_some(),
            trigger_cycle: self.trigger_cycle,
            captured_samples: self.captured.len(),
            probes: self.probes.clone(),
        }
    }

    /// Export captured trace window to standard IEEE 1364 VCD text.
    pub fn export_vcd(&self, module_name: &str) -> String {
        let mut s = String::from(
            "$version electrophysics-lab On-Chip Logic Capture (TODO V2-3.3) $end\n\
             $timescale 1ns $end\n",
        );
        s.push_str(&format!("$scope module {module_name} $end\n"));
        for (idx, p) in self.probes.iter().enumerate() {
            let sym = ((33 + (idx % 90)) as u8) as char;
            s.push_str(&format!("$var wire {} {} {} $end\n", p.width, sym, p.name));
        }
        s.push_str("$upscope $end\n$enddefinitions $end\n");

        for sample in &self.captured {
            s.push_str(&format!("#{}\n", sample.cycle));
            for (idx, p) in self.probes.iter().enumerate() {
                let sym = ((33 + (idx % 90)) as u8) as char;
                let val = sample.values.get(&p.name).copied().unwrap_or(0);
                if p.width == 1 {
                    s.push_str(&format!("{}{}\n", val & 1, sym));
                } else {
                    let mut bits = String::with_capacity(p.width as usize);
                    for b in (0..p.width).rev() {
                        bits.push(if ((val >> b) & 1) != 0 { '1' } else { '0' });
                    }
                    s.push_str(&format!("b{bits} {sym}\n"));
                }
            }
        }
        s
    }
}
