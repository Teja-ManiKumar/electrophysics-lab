//! TODO V2-3.3 — Pure-Rust GDB Remote Serial Protocol (RSP) Debug Stub & Native TCP Bridge.
//!
//! Wraps `RvfiCpu` (production `ep_chip::Cpu` + RVFI + PMP) and an optional
//! `OnChipTraceBuffer`, supporting standard GDB RSP commands (`?`, `qSupported`,
//! `g`/`G`, `p`/`P`, `m`/`M`, `s`, `c`, `Z0`/`z0`, `Z1`/`z1`, `Z2`/`z2`, `Z3`/`z3`,
//! `qRcmd`, `k`/`D`) with verified RSP packet checksum framing and a native TCP bridge.

use crate::cpu::CpuIsa;
use crate::isa::encode;
use crate::logic_capture::{CaptureReport, OnChipTraceBuffer, SignalProbe, TriggerCondition};
use crate::rvfi_pmp::{PmpUnit, PrivilegeMode, RvfiCpu, RvfiRecord, RvfiStepOutcome};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Compute standard 8-bit modular GDB RSP packet checksum.
pub fn rsp_checksum(payload: &str) -> u8 {
    payload
        .as_bytes()
        .iter()
        .fold(0u8, |acc, &b| acc.wrapping_add(b))
}

/// Frame a GDB RSP reply payload as `$<payload>#<hh>`.
pub fn frame_rsp_packet(payload: &str) -> String {
    format!("${payload}#{:02x}", rsp_checksum(payload))
}

/// Validate and unwrap a framed GDB RSP packet `$<payload>#<hh>` (optional leading `+`/`-`).
pub fn parse_rsp_packet(frame: &str) -> Result<&str, String> {
    let trimmed = frame.trim_start_matches(['+', '-']);
    let Some(rest) = trimmed.strip_prefix('$') else {
        return Err("missing '$' start delimiter in RSP packet".into());
    };
    let Some(hash_idx) = rest.rfind('#') else {
        return Err("missing '#' checksum delimiter in RSP packet".into());
    };
    let payload = &rest[..hash_idx];
    let csum_hex = rest
        .get(hash_idx + 1..hash_idx + 3)
        .ok_or_else(|| "truncated 2-hex checksum at end of RSP packet".to_string())?;
    let expected = u8::from_str_radix(csum_hex, 16)
        .map_err(|_| format!("invalid hex checksum '{csum_hex}'"))?;
    let actual = rsp_checksum(payload);
    if actual != expected {
        return Err(format!(
            "RSP checksum mismatch: expected {expected:02x}, computed {actual:02x}"
        ));
    }
    Ok(payload)
}

fn encode_u32_le_hex(val: u32) -> String {
    let b = val.to_le_bytes();
    format!("{:02x}{:02x}{:02x}{:02x}", b[0], b[1], b[2], b[3])
}

fn decode_u32_le_hex(hex: &str) -> Result<u32, String> {
    if hex.len() != 8 {
        return Err(format!("expected 8 hex chars for u32, got '{}'", hex));
    }
    let mut bytes = [0u8; 4];
    for (i, slot) in bytes.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
            .map_err(|_| format!("invalid hex byte in '{hex}'"))?;
    }
    Ok(u32::from_le_bytes(bytes))
}

fn decode_hex_bytes(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err("odd-length hex payload".into());
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for i in (0..hex.len()).step_by(2) {
        let b = u8::from_str_radix(&hex[i..i + 2], 16)
            .map_err(|_| format!("invalid hex byte '{}'", &hex[i..i + 2]))?;
        out.push(b);
    }
    Ok(out)
}

fn encode_hex_bytes(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WatchKind {
    Write,
    Read,
    Access,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WatchpointEntry {
    addr: u32,
    len: u32,
    kind: WatchKind,
}

/// Interactive GDB Remote Serial Protocol (RSP) debug stub over `RvfiCpu`.
pub struct GdbRspStub {
    cpu: RvfiCpu,
    isa: CpuIsa,
    mode: PrivilegeMode,
    pmp: PmpUnit,
    breakpoints: BTreeSet<u32>,
    watchpoints: Vec<WatchpointEntry>,
    last_stop_reply: String,
    capture: Option<OnChipTraceBuffer>,
    detached: bool,
    max_continue_steps: u64,
}

impl GdbRspStub {
    pub fn new(
        program: &[u32],
        memory_bytes: usize,
        base: u32,
        start_pc: u32,
        isa: CpuIsa,
        mode: PrivilegeMode,
        pmp: PmpUnit,
    ) -> Result<Self, String> {
        let cpu = RvfiCpu::new(
            program,
            memory_bytes,
            base,
            start_pc,
            isa,
            mode,
            pmp.clone(),
        )
        .map_err(|e| e.to_string())?;
        Ok(Self {
            cpu,
            isa,
            mode,
            pmp,
            breakpoints: BTreeSet::new(),
            watchpoints: Vec::new(),
            last_stop_reply: "S05".into(),
            capture: None,
            detached: false,
            max_continue_steps: 100_000,
        })
    }

    pub fn attach_trace_buffer(&mut self, mut buf: OnChipTraceBuffer) {
        buf.arm();
        self.capture = Some(buf);
    }

    pub fn trace_buffer(&self) -> Option<&OnChipTraceBuffer> {
        self.capture.as_ref()
    }

    pub fn is_detached(&self) -> bool {
        self.detached
    }

    pub fn cpu(&self) -> &RvfiCpu {
        &self.cpu
    }

    fn feed_capture(&mut self, rec: &RvfiRecord) {
        if let Some(ref mut buf) = self.capture {
            let mut vals = BTreeMap::new();
            vals.insert("pc".into(), u64::from(rec.pc_rdata));
            vals.insert("insn".into(), u64::from(rec.insn));
            vals.insert("rd_addr".into(), u64::from(rec.rd_addr));
            vals.insert("rd_wdata".into(), u64::from(rec.rd_wdata));
            vals.insert("mem_addr".into(), u64::from(rec.mem_addr));
            vals.insert("mem_wmask".into(), u64::from(rec.mem_wmask));
            vals.insert("mem_wdata".into(), u64::from(rec.mem_wdata));
            vals.insert("trap".into(), u64::from(rec.trap));
            buf.sample(rec.order, &vals);
        }
    }

    fn check_watchpoint_hit(&self, rec: &RvfiRecord) -> Option<String> {
        if rec.mem_rmask == 0 && rec.mem_wmask == 0 {
            return None;
        }
        let is_write = rec.mem_wmask != 0;
        let is_read = rec.mem_rmask != 0;
        for wp in &self.watchpoints {
            let wp_lo = u64::from(wp.addr);
            let wp_hi = wp_lo + u64::from(wp.len.max(1));
            let acc_lo = u64::from(rec.mem_addr);
            let acc_hi = acc_lo + 4;
            if acc_lo < wp_hi && wp_lo < acc_hi {
                match (wp.kind, is_write, is_read) {
                    (WatchKind::Write, true, _) | (WatchKind::Access, true, _) => {
                        return Some(format!("T05watch:{:x};", wp.addr));
                    }
                    (WatchKind::Read, _, true) | (WatchKind::Access, _, true) => {
                        return Some(format!("T05rwatch:{:x};", wp.addr));
                    }
                    _ => {}
                }
            }
        }
        None
    }

    fn rebuild_cpu_with_pc(&mut self, new_pc: u32) -> Result<(), String> {
        let base = self.cpu.base();
        let mem = self.cpu.mem().to_vec();
        let regs = self.cpu.regs_u32();
        let words: Vec<u32> = mem
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect();
        let mut new_cpu = RvfiCpu::new(
            &words,
            mem.len(),
            base,
            new_pc,
            self.isa,
            self.mode,
            self.pmp.clone(),
        )
        .map_err(|e| e.to_string())?;
        for (i, &val) in regs.iter().enumerate().skip(1) {
            new_cpu.regs_set(i, val as i32);
        }
        self.cpu = new_cpu;
        Ok(())
    }

    /// Handle one raw unframed RSP command payload and return the unframed reply payload.
    pub fn handle_command(&mut self, cmd: &str) -> String {
        if cmd == "?" {
            return self.last_stop_reply.clone();
        }
        if cmd.starts_with("qSupported") {
            return "PacketSize=1000;swbreak+;hwbreak+;vContSupported-".into();
        }
        if cmd == "qAttached" {
            return "1".into();
        }
        if cmd == "qfThreadInfo" {
            return "m1".into();
        }
        if cmd == "qsThreadInfo" {
            return "l".into();
        }
        if cmd == "qC" {
            return "QC1".into();
        }
        if cmd.starts_with("Hg") || cmd.starts_with("Hc") {
            return "OK".into();
        }
        if cmd == "k" || cmd == "D" {
            self.detached = true;
            return "OK".into();
        }
        if cmd == "g" {
            let regs = self.cpu.regs_u32();
            let mut out = String::with_capacity(33 * 8);
            for &r in &regs {
                out.push_str(&encode_u32_le_hex(r));
            }
            out.push_str(&encode_u32_le_hex(self.cpu.pc()));
            return out;
        }
        if let Some(hex) = cmd.strip_prefix('G') {
            if hex.len() < 33 * 8 {
                return "E01".into();
            }
            for i in 0..32 {
                let Ok(val) = decode_u32_le_hex(&hex[i * 8..(i + 1) * 8]) else {
                    return "E01".into();
                };
                if i > 0 {
                    self.cpu.regs_set(i, val as i32);
                }
            }
            let Ok(new_pc) = decode_u32_le_hex(&hex[32 * 8..33 * 8]) else {
                return "E01".into();
            };
            if new_pc != self.cpu.pc() && self.rebuild_cpu_with_pc(new_pc).is_err() {
                return "E02".into();
            }
            return "OK".into();
        }
        if let Some(reg_hex) = cmd.strip_prefix('p') {
            let Ok(idx) = usize::from_str_radix(reg_hex, 16) else {
                return "E01".into();
            };
            let regs = self.cpu.regs_u32();
            return if idx < 32 {
                encode_u32_le_hex(regs[idx])
            } else if idx == 32 {
                encode_u32_le_hex(self.cpu.pc())
            } else {
                "E01".into()
            };
        }
        if let Some(rest) = cmd.strip_prefix('P') {
            let Some((reg_hex, val_hex)) = rest.split_once('=') else {
                return "E01".into();
            };
            let (Ok(idx), Ok(val)) = (
                usize::from_str_radix(reg_hex, 16),
                decode_u32_le_hex(val_hex),
            ) else {
                return "E01".into();
            };
            if idx < 32 {
                if idx > 0 {
                    self.cpu.regs_set(idx, val as i32);
                }
                return "OK".into();
            } else if idx == 32 {
                return if self.rebuild_cpu_with_pc(val).is_ok() {
                    "OK".into()
                } else {
                    "E02".into()
                };
            }
            return "E01".into();
        }
        if let Some(rest) = cmd.strip_prefix('m') {
            let Some((addr_hex, len_hex)) = rest.split_once(',') else {
                return "E01".into();
            };
            let (Ok(addr), Ok(len)) = (
                u32::from_str_radix(addr_hex, 16),
                usize::from_str_radix(len_hex, 16),
            ) else {
                return "E01".into();
            };
            let Some(off) = addr.checked_sub(self.cpu.base()).map(|o| o as usize) else {
                return "E14".into();
            };
            let mem = self.cpu.mem();
            if off.saturating_add(len) > mem.len() {
                return "E14".into();
            }
            return encode_hex_bytes(&mem[off..off + len]);
        }
        if let Some(rest) = cmd.strip_prefix('M') {
            let Some((head, data_hex)) = rest.split_once(':') else {
                return "E01".into();
            };
            let Some((addr_hex, len_hex)) = head.split_once(',') else {
                return "E01".into();
            };
            let (Ok(addr), Ok(len), Ok(bytes)) = (
                u32::from_str_radix(addr_hex, 16),
                usize::from_str_radix(len_hex, 16),
                decode_hex_bytes(data_hex),
            ) else {
                return "E01".into();
            };
            if bytes.len() != len {
                return "E01".into();
            }
            let Some(off) = addr.checked_sub(self.cpu.base()).map(|o| o as usize) else {
                return "E14".into();
            };
            let mem = self.cpu.mem_mut();
            if off.saturating_add(len) > mem.len() {
                return "E14".into();
            }
            mem[off..off + len].copy_from_slice(&bytes);
            return "OK".into();
        }
        if cmd.starts_with('Z') || cmd.starts_with('z') {
            let insert = cmd.starts_with('Z');
            let parts: Vec<&str> = cmd[1..].split(',').collect();
            if parts.len() < 3 {
                return "E01".into();
            }
            let (Ok(kind), Ok(addr), Ok(len)) = (
                u8::from_str_radix(parts[0], 16),
                u32::from_str_radix(parts[1], 16),
                u32::from_str_radix(parts[2], 16),
            ) else {
                return "E01".into();
            };
            match kind {
                0 | 1 => {
                    if insert {
                        self.breakpoints.insert(addr);
                    } else {
                        self.breakpoints.remove(&addr);
                    }
                    return "OK".into();
                }
                2..=4 => {
                    let wk = match kind {
                        2 => WatchKind::Write,
                        3 => WatchKind::Read,
                        _ => WatchKind::Access,
                    };
                    let entry = WatchpointEntry {
                        addr,
                        len,
                        kind: wk,
                    };
                    if insert {
                        if !self.watchpoints.contains(&entry) {
                            self.watchpoints.push(entry);
                        }
                    } else {
                        self.watchpoints.retain(|w| w != &entry);
                    }
                    return "OK".into();
                }
                _ => return String::new(),
            }
        }
        if cmd == "s" {
            return self.exec_single_step();
        }
        if cmd == "c" {
            return self.exec_continue();
        }
        if let Some(hex_cmd) = cmd.strip_prefix("qRcmd,") {
            let Ok(bytes) = decode_hex_bytes(hex_cmd) else {
                return "E01".into();
            };
            let text = String::from_utf8_lossy(&bytes);
            let msg = match text.trim() {
                "info" => format!(
                    "ep-chip RV32IM pc=0x{:08x} retired={} bp={} wp={}\n",
                    self.cpu.pc(),
                    self.cpu.records().len(),
                    self.breakpoints.len(),
                    self.watchpoints.len()
                ),
                "capture" => {
                    if let Some(buf) = &self.capture {
                        let rep = buf.report();
                        format!(
                            "capture state={:?} triggered={} samples={}\n",
                            rep.state, rep.triggered, rep.captured_samples
                        )
                    } else {
                        "no trace buffer attached\n".into()
                    }
                }
                other => format!("unknown monitor command '{other}'\n"),
            };
            return encode_hex_bytes(msg.as_bytes());
        }
        // Unsupported optional RSP queries return empty reply per GDB spec
        String::new()
    }

    fn exec_single_step(&mut self) -> String {
        match self.cpu.step() {
            Ok(RvfiStepOutcome::Retired(rec)) => {
                self.feed_capture(&rec);
                let reply = self
                    .check_watchpoint_hit(&rec)
                    .unwrap_or_else(|| "S05".into());
                self.last_stop_reply = reply.clone();
                reply
            }
            Ok(RvfiStepOutcome::Stopped(rec, _)) => {
                self.feed_capture(&rec);
                let reply = if rec.trap { "S04" } else { "S05" }.to_string();
                self.last_stop_reply = reply.clone();
                reply
            }
            Ok(RvfiStepOutcome::PmpTrap(rec, _)) => {
                self.feed_capture(&rec);
                self.last_stop_reply = "S0b".into(); // SIGSEGV on PMP fault
                "S0b".into()
            }
            Err(_) => {
                self.last_stop_reply = "S0b".into();
                "S0b".into()
            }
        }
    }

    fn exec_continue(&mut self) -> String {
        for step_idx in 0..self.max_continue_steps {
            if step_idx > 0 && self.breakpoints.contains(&self.cpu.pc()) {
                self.last_stop_reply = "T05swbreak:;".into();
                return self.last_stop_reply.clone();
            }
            match self.cpu.step() {
                Ok(RvfiStepOutcome::Retired(rec)) => {
                    self.feed_capture(&rec);
                    if let Some(wp_reply) = self.check_watchpoint_hit(&rec) {
                        self.last_stop_reply = wp_reply.clone();
                        return wp_reply;
                    }
                    if self.breakpoints.contains(&self.cpu.pc()) {
                        self.last_stop_reply = "T05swbreak:;".into();
                        return self.last_stop_reply.clone();
                    }
                }
                Ok(RvfiStepOutcome::Stopped(rec, _)) => {
                    self.feed_capture(&rec);
                    let reply = if rec.trap { "S04" } else { "S05" }.to_string();
                    self.last_stop_reply = reply.clone();
                    return reply;
                }
                Ok(RvfiStepOutcome::PmpTrap(rec, _)) => {
                    self.feed_capture(&rec);
                    self.last_stop_reply = "S0b".into();
                    return "S0b".into();
                }
                Err(_) => {
                    self.last_stop_reply = "S0b".into();
                    return "S0b".into();
                }
            }
        }
        self.last_stop_reply = "S05".into();
        "S05".into()
    }

    /// Process a full framed GDB RSP packet `$<cmd>#<hh>` and return `+$<reply>#<hh>` (or `-` on bad checksum).
    pub fn handle_framed_packet(&mut self, frame: &str) -> String {
        match parse_rsp_packet(frame) {
            Ok(cmd) => {
                let reply = self.handle_command(cmd);
                format!("+{}", frame_rsp_packet(&reply))
            }
            Err(_) => "-".into(),
        }
    }
}

/// Native TCP GDB RSP transport bridge (excluded on `wasm32`).
#[cfg(not(target_arch = "wasm32"))]
pub fn serve_gdb_rsp_tcp_once(
    listener: &std::net::TcpListener,
    stub: &mut GdbRspStub,
) -> Result<usize, String> {
    use std::io::{Read, Write};

    let (mut stream, _) = listener.accept().map_err(|e| e.to_string())?;
    let mut handled = 0usize;
    let mut buf = [0u8; 1024];
    let mut pending = String::new();

    loop {
        let n = stream.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if b == 0x03 {
                // Ctrl-C interrupt -> report SIGINT
                let pkt = frame_rsp_packet("S02");
                stream
                    .write_all(pkt.as_bytes())
                    .map_err(|e| e.to_string())?;
                continue;
            }
            pending.push(b as char);
        }

        while let Some(dollar) = pending.find('$') {
            if dollar > 0 {
                pending.drain(..dollar);
            }
            let Some(hash) = pending.find('#') else {
                break;
            };
            if pending.len() < hash + 3 {
                break;
            }
            let frame: String = pending.drain(..hash + 3).collect();
            let resp = stub.handle_framed_packet(&frame);
            stream
                .write_all(resp.as_bytes())
                .map_err(|e| e.to_string())?;
            stream.flush().map_err(|e| e.to_string())?;
            handled += 1;
            if stub.is_detached() {
                return Ok(handled);
            }
        }
    }
    Ok(handled)
}

/// Built-in RV32IM demo program for GDB RSP debugging and on-chip logic capture:
/// sums `1..=5` into `x2` (15), writes `x2` to `0x100`, then hits `ebreak`.
pub fn gdb_demo_program() -> Vec<u32> {
    vec![
        encode::op_imm(0, 1, 0, 5),             // 0x00: x1 = 5
        encode::op_imm(0, 2, 0, 0),             // 0x04: x2 = 0
        encode::r_type(0x00, 1, 2, 0, 2, 0x33), // 0x08: x2 += x1
        encode::op_imm(0, 1, 1, -1),            // 0x0C: x1 -= 1
        encode::b_type(-8, 0, 1, 1, 0x63),      // 0x10: bne x1, x0, 0x08
        encode::op_imm(0, 3, 0, 0x100),         // 0x14: x3 = 0x100
        encode::s_type(0, 2, 3, 2, 0x23),       // 0x18: sw x2, 0(x3) (mem[0x100] = 15)
        encode::ebreak(),                       // 0x1C: ebreak
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GdbSessionSummary {
    pub packets_processed: usize,
    pub final_pc: u32,
    pub x2_sum: u32,
    pub mem_0x100_word: u32,
    pub watchpoint_triggered: bool,
    pub breakpoint_hit: bool,
    pub capture_report: CaptureReport,
    pub vcd_line_count: usize,
}

/// Run a self-contained framed GDB RSP + On-Chip Logic Capture verification session.
pub fn run_gdb_rsp_demo_session() -> Result<GdbSessionSummary, String> {
    let prog = gdb_demo_program();
    let mut stub = GdbRspStub::new(
        &prog,
        2048,
        0,
        0,
        CpuIsa::Rv32im,
        PrivilegeMode::Machine,
        PmpUnit::new(),
    )?;

    let trace = OnChipTraceBuffer::new(
        vec![
            SignalProbe {
                name: "pc".into(),
                width: 16,
            },
            SignalProbe {
                name: "rd_addr".into(),
                width: 5,
            },
            SignalProbe {
                name: "rd_wdata".into(),
                width: 32,
            },
            SignalProbe {
                name: "mem_addr".into(),
                width: 16,
            },
            SignalProbe {
                name: "mem_wmask".into(),
                width: 4,
            },
        ],
        16,
        4,
        TriggerCondition::Equals {
            signal: "mem_addr".into(),
            value: 0x100,
        },
    )?;
    stub.attach_trace_buffer(trace);

    let cmds = [
        "qSupported",
        "?",
        "Z0,14,4",        // software breakpoint at 0x14 (after loop finishes)
        "Z2,100,4",       // write watchpoint at 0x100
        "c",              // run to breakpoint at 0x14
        "p2",             // read x2 (must be 15 = 0x0f000000 LE)
        "z0,14,4",        // remove breakpoint at 0x14
        "c",              // continue -> hits write watchpoint at 0x100!
        "m100,4",         // read memory at 0x100 (must be 0f000000)
        "s",              // step onto ebreak
        "qRcmd,696e666f", // monitor "info"
        "k",              // kill/detach
    ];

    let mut bp_hit = false;
    let mut wp_hit = false;
    let mut x2_val = 0u32;
    let mut mem_val = 0u32;

    for (idx, cmd) in cmds.iter().enumerate() {
        let framed = frame_rsp_packet(cmd);
        let reply_framed = stub.handle_framed_packet(&framed);
        let payload = parse_rsp_packet(&reply_framed)?;
        if idx == 4 && payload.contains("swbreak") {
            bp_hit = true;
        }
        if idx == 5 {
            x2_val = decode_u32_le_hex(payload)?;
        }
        if idx == 7 && payload.contains("watch:100") {
            wp_hit = true;
        }
        if idx == 8 {
            mem_val = decode_u32_le_hex(payload)?;
        }
    }

    let buf = stub
        .trace_buffer()
        .ok_or_else(|| "missing trace buffer".to_string())?;
    let vcd = buf.export_vcd("rv32_debug_capture");
    Ok(GdbSessionSummary {
        packets_processed: cmds.len(),
        final_pc: stub.cpu().pc(),
        x2_sum: x2_val,
        mem_0x100_word: mem_val,
        watchpoint_triggered: wp_hit,
        breakpoint_hit: bp_hit,
        capture_report: buf.report(),
        vcd_line_count: vcd.lines().count(),
    })
}

/// Encode a 64-bit register value as 16 lowercase little-endian hex characters (RV64 GDB RSP).
pub fn encode_u64_le_hex(val: u64) -> String {
    let b = val.to_le_bytes();
    let mut s = String::with_capacity(16);
    for &byte in &b {
        s.push_str(&format!("{byte:02x}"));
    }
    s
}

/// Decode 16 little-endian hex characters into a 64-bit register value (RV64 GDB RSP).
pub fn decode_u64_le_hex(hex: &str) -> Result<u64, String> {
    if hex.len() != 16 {
        return Err(format!("expected 16 hex chars for u64, got '{}'", hex));
    }
    let mut b = [0u8; 8];
    for (i, slot) in b.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
            .map_err(|_| format!("invalid hex byte in '{hex}'"))?;
    }
    Ok(u64::from_le_bytes(b))
}

/// 64-bit GDB Remote Serial Protocol (RSP) debug stub over [`crate::rv64gc::Rv64GcCore`].
pub struct GdbRspStub64 {
    pub core: crate::rv64gc::Rv64GcCore,
    breakpoints: BTreeSet<u64>,
    last_stop_reply: String,
}

impl GdbRspStub64 {
    pub fn new(core: crate::rv64gc::Rv64GcCore) -> Self {
        Self {
            core,
            breakpoints: BTreeSet::new(),
            last_stop_reply: "S05".into(),
        }
    }

    /// Handle one raw unframed RSP command payload for RV64 (`g`/`G`/`p`/`P`/`s`/`c`/`Z0`/`z0`/`?`).
    pub fn handle_command(&mut self, cmd: &str) -> String {
        if cmd == "?" {
            return self.last_stop_reply.clone();
        }
        if cmd.starts_with("qSupported") {
            return "PacketSize=1000;swbreak+;hwbreak+".into();
        }
        if cmd == "g" {
            let mut out = String::with_capacity(33 * 16);
            for r in &self.core.x {
                out.push_str(&encode_u64_le_hex(*r));
            }
            out.push_str(&encode_u64_le_hex(self.core.pc));
            return out;
        }
        if let Some(hex) = cmd.strip_prefix('p') {
            let Ok(idx) = usize::from_str_radix(hex, 16) else {
                return "E01".into();
            };
            if idx < 32 {
                return encode_u64_le_hex(self.core.x[idx]);
            }
            if idx == 32 {
                return encode_u64_le_hex(self.core.pc);
            }
            return "E02".into();
        }
        if let Some(rest) = cmd.strip_prefix('P') {
            let Some((idx_h, val_h)) = rest.split_once('=') else {
                return "E01".into();
            };
            let (Ok(idx), Ok(val)) = (usize::from_str_radix(idx_h, 16), decode_u64_le_hex(val_h))
            else {
                return "E01".into();
            };
            if idx == 0 {
                return "OK".into();
            }
            if idx < 32 {
                self.core.x[idx] = val;
                return "OK".into();
            }
            if idx == 32 {
                self.core.pc = val;
                return "OK".into();
            }
            return "E02".into();
        }
        if let Some(rest) = cmd.strip_prefix("Z0,") {
            if let Some(addr_h) = rest.split(',').next() {
                if let Ok(addr) = u64::from_str_radix(addr_h, 16) {
                    self.breakpoints.insert(addr);
                    return "OK".into();
                }
            }
            return "E01".into();
        }
        if let Some(rest) = cmd.strip_prefix("z0,") {
            if let Some(addr_h) = rest.split(',').next() {
                if let Ok(addr) = u64::from_str_radix(addr_h, 16) {
                    self.breakpoints.remove(&addr);
                    return "OK".into();
                }
            }
            return "E01".into();
        }
        if cmd == "s" {
            let reply: String = match self.core.step() {
                crate::rv64gc::CoreStepOutcome::Breakpoint { .. } => "T05swbreak:;".into(),
                crate::rv64gc::CoreStepOutcome::Trapped(_) => "S04".into(),
                _ => "S05".into(),
            };
            self.last_stop_reply = reply.clone();
            return reply;
        }
        if cmd == "c" {
            for _ in 0..100_000 {
                match self.core.step() {
                    crate::rv64gc::CoreStepOutcome::Breakpoint { .. } => {
                        self.last_stop_reply = "T05swbreak:;".into();
                        return self.last_stop_reply.clone();
                    }
                    crate::rv64gc::CoreStepOutcome::Trapped(_) => {
                        self.last_stop_reply = "S04".into();
                        return "S04".into();
                    }
                    _ => {
                        if self.breakpoints.contains(&self.core.pc) {
                            self.last_stop_reply = "T05swbreak:;".into();
                            return self.last_stop_reply.clone();
                        }
                    }
                }
            }
            self.last_stop_reply = "S05".into();
            return "S05".into();
        }
        String::new()
    }

    pub fn handle_framed_packet(&mut self, frame: &str) -> String {
        match parse_rsp_packet(frame) {
            Ok(cmd) => format!("+{}", frame_rsp_packet(&self.handle_command(cmd))),
            Err(_) => "-".into(),
        }
    }
}
