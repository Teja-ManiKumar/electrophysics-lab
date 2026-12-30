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

/// Transaction classification for `VirtualHostBridge` audit trail (TODO V3-056).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeTxnKind {
    CsrWrite,
    CsrRead,
    UartHostTx,
    UartHostRx,
    SpiTransfer,
}

/// Single deterministic audit entry emitted by `VirtualHostBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeTxnRecord {
    pub cycle: u64,
    pub kind: BridgeTxnKind,
    pub addr: u32,
    pub data: u32,
}

#[derive(Debug, Clone)]
struct BridgeCsrEntry {
    _name: String,
    value: u32,
    policy: crate::bus_fabric::CsrAccessPolicy,
}

/// Virtual host bridge wrapping `OnChipTraceBuffer`, policy-enforced CSRs,
/// UART/SPI byte tunnels, and VCD export for FPGA prototyping & debug (TODO V3-056).
#[derive(Debug, Clone)]
pub struct VirtualHostBridge {
    trace: OnChipTraceBuffer,
    csrs: BTreeMap<u32, BridgeCsrEntry>,
    uart_host_to_soc: VecDeque<u8>,
    uart_soc_to_host: VecDeque<u8>,
    spi_miso_queue: VecDeque<u8>,
    audit_log: Vec<BridgeTxnRecord>,
    cycle: u64,
}

impl VirtualHostBridge {
    pub fn new(trace: OnChipTraceBuffer) -> Self {
        Self {
            trace,
            csrs: BTreeMap::new(),
            uart_host_to_soc: VecDeque::new(),
            uart_soc_to_host: VecDeque::new(),
            spi_miso_queue: VecDeque::new(),
            audit_log: Vec::new(),
            cycle: 0,
        }
    }

    pub fn register_csr(
        &mut self,
        addr: u32,
        name: impl Into<String>,
        reset_val: u32,
        policy: crate::bus_fabric::CsrAccessPolicy,
    ) {
        self.csrs.insert(
            addr,
            BridgeCsrEntry {
                _name: name.into(),
                value: reset_val,
                policy,
            },
        );
    }

    pub fn arm_capture(&mut self) {
        self.trace.arm();
    }

    /// Write a CSR while enforcing `ReadOnly`, `ReadWrite`, and `WriteOneToClear` policy.
    pub fn poke_csr(&mut self, addr: u32, val: u32) -> Result<u32, String> {
        let entry = self
            .csrs
            .get_mut(&addr)
            .ok_or_else(|| format!("unmapped CSR address 0x{addr:08x}"))?;
        let next = match entry.policy {
            crate::bus_fabric::CsrAccessPolicy::ReadOnly => {
                return Err(format!("CSR 0x{addr:08x} is read-only"));
            }
            crate::bus_fabric::CsrAccessPolicy::ReadWrite => val,
            crate::bus_fabric::CsrAccessPolicy::WriteOneToClear => entry.value & !val,
        };
        entry.value = next;
        let cyc = self.cycle;
        self.cycle = self.cycle.wrapping_add(1);
        self.audit_log.push(BridgeTxnRecord {
            cycle: cyc,
            kind: BridgeTxnKind::CsrWrite,
            addr,
            data: val,
        });
        Ok(next)
    }

    /// Read a mapped CSR and record the transaction in the audit log.
    pub fn peek_csr(&mut self, addr: u32) -> Result<u32, String> {
        let val = self
            .csrs
            .get(&addr)
            .ok_or_else(|| format!("unmapped CSR address 0x{addr:08x}"))?
            .value;
        let cyc = self.cycle;
        self.cycle = self.cycle.wrapping_add(1);
        self.audit_log.push(BridgeTxnRecord {
            cycle: cyc,
            kind: BridgeTxnKind::CsrRead,
            addr,
            data: val,
        });
        Ok(val)
    }

    pub fn uart_tx_host_to_soc(&mut self, byte: u8) {
        let cyc = self.cycle;
        self.cycle = self.cycle.wrapping_add(1);
        self.uart_host_to_soc.push_back(byte);
        self.audit_log.push(BridgeTxnRecord {
            cycle: cyc,
            kind: BridgeTxnKind::UartHostTx,
            addr: 0,
            data: u32::from(byte),
        });
    }

    pub fn uart_pop_for_soc(&mut self) -> Option<u8> {
        self.uart_host_to_soc.pop_front()
    }

    pub fn uart_push_from_soc(&mut self, byte: u8) {
        self.uart_soc_to_host.push_back(byte);
    }

    pub fn uart_rx_soc_to_host(&mut self) -> Option<u8> {
        let byte = self.uart_soc_to_host.pop_front()?;
        let cyc = self.cycle;
        self.cycle = self.cycle.wrapping_add(1);
        self.audit_log.push(BridgeTxnRecord {
            cycle: cyc,
            kind: BridgeTxnKind::UartHostRx,
            addr: 0,
            data: u32::from(byte),
        });
        Some(byte)
    }

    pub fn spi_queue_miso(&mut self, byte: u8) {
        self.spi_miso_queue.push_back(byte);
    }

    pub fn spi_transfer(&mut self, mosi: u8) -> u8 {
        let miso = self.spi_miso_queue.pop_front().unwrap_or(0xFF);
        let cyc = self.cycle;
        self.cycle = self.cycle.wrapping_add(1);
        self.audit_log.push(BridgeTxnRecord {
            cycle: cyc,
            kind: BridgeTxnKind::SpiTransfer,
            addr: u32::from(mosi),
            data: u32::from(miso),
        });
        miso
    }

    /// Sample standard internal SoC bus probes into the wrapped trace buffer.
    pub fn step_probe(
        &mut self,
        pc: u32,
        bus_valid: bool,
        bus_addr: u32,
        bus_wdata: u32,
        uart_tx: u8,
        spi_mosi: u8,
    ) {
        let mut vals = BTreeMap::new();
        vals.insert("pc".to_string(), u64::from(pc));
        vals.insert("bus_valid".to_string(), u64::from(bus_valid));
        vals.insert("bus_addr".to_string(), u64::from(bus_addr));
        vals.insert("bus_wdata".to_string(), u64::from(bus_wdata));
        vals.insert("uart_tx".to_string(), u64::from(uart_tx));
        vals.insert("spi_mosi".to_string(), u64::from(spi_mosi));
        self.sample_probe_map(&vals);
    }

    pub fn sample_probe_map(&mut self, values: &BTreeMap<String, u64>) {
        self.trace.sample(self.cycle, values);
        self.cycle = self.cycle.wrapping_add(1);
    }

    pub fn cycle(&self) -> u64 {
        self.cycle
    }

    pub fn audit_log(&self) -> &[BridgeTxnRecord] {
        &self.audit_log
    }

    pub fn capture_report(&self) -> CaptureReport {
        self.trace.report()
    }

    pub fn trace_samples(&self) -> &[CapturedSample] {
        self.trace.samples()
    }

    pub fn export_vcd(&self, module_name: &str) -> String {
        self.trace.export_vcd(module_name)
    }
}
