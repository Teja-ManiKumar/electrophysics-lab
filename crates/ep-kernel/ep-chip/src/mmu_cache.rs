//! TODO V3-051 — Sv32/Sv39 Hardware MMU (PTW + ASID ITLB/DTLB + `SFENCE.VMA`),
//! 64-bit Physical Memory Protection (`Pmp64Unit`), Coherent MESI L1/L2 Cache
//! Hierarchy, BTB + Gshare Branch Predictor, CLINT, and PLIC.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, deterministic (`BTreeMap`/flat arrays),
//! and `wasm32-unknown-unknown`-compatible.

#![forbid(unsafe_code)]

use crate::rvfi_pmp::{PmpAccessKind, PmpAddrMode, PrivilegeMode};
use serde::{Deserialize, Serialize};

pub const PAGE_SIZE: u64 = 4096;

/// Translation mode selected by `satp.MODE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MmuMode {
    Bare,
    Sv32,
    Sv39,
}

/// Memory access kind for MMU/PMP translation checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MmuAccessKind {
    Fetch,
    Load,
    Store,
}

impl MmuAccessKind {
    pub fn to_pmp(self) -> PmpAccessKind {
        match self {
            Self::Fetch => PmpAccessKind::Execute,
            Self::Load => PmpAccessKind::Load,
            Self::Store => PmpAccessKind::Store,
        }
    }
}

/// Architectural fault kind raised by page-table walk or PMP check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MmuFaultKind {
    InstructionAccessFault,
    LoadAccessFault,
    StoreAccessFault,
    InstructionPageFault,
    LoadPageFault,
    StorePageFault,
}

impl MmuFaultKind {
    pub const fn mcause_code(self) -> u64 {
        match self {
            Self::InstructionAccessFault => 1,
            Self::LoadAccessFault => 5,
            Self::StoreAccessFault => 7,
            Self::InstructionPageFault => 12,
            Self::LoadPageFault => 13,
            Self::StorePageFault => 15,
        }
    }
}

/// Detailed MMU or PMP translation fault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MmuFault {
    pub kind: MmuFaultKind,
    pub vaddr: u64,
    pub paddr: Option<u64>,
    pub detail: String,
}

// ---------------------------------------------------------------------------
// 64-bit PMP Unit (RV32 / RV64 unified physical address checking)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pmp64Entry {
    pub mode: PmpAddrMode,
    pub r: bool,
    pub w: bool,
    pub x: bool,
    pub locked: bool,
    /// Physical address >> 2 (supports full RV64 56-bit PA space).
    pub pmpaddr: u64,
}

impl Pmp64Entry {
    pub const fn off() -> Self {
        Self {
            mode: PmpAddrMode::Off,
            r: false,
            w: false,
            x: false,
            locked: false,
            pmpaddr: 0,
        }
    }

    pub fn to_cfg_byte(&self) -> u8 {
        u8::from(self.r)
            | (u8::from(self.w) << 1)
            | (u8::from(self.x) << 2)
            | ((self.mode as u8) << 3)
            | (u8::from(self.locked) << 7)
    }

    pub fn from_csr(cfg_byte: u8, pmpaddr: u64) -> Self {
        let r = (cfg_byte & 0x01) != 0;
        let w = (cfg_byte & 0x02) != 0;
        let x = (cfg_byte & 0x04) != 0;
        let locked = (cfg_byte & 0x80) != 0;
        let mode = match (cfg_byte >> 3) & 0x03 {
            0 => PmpAddrMode::Off,
            1 => PmpAddrMode::Tor,
            2 => PmpAddrMode::Na4,
            _ => PmpAddrMode::Napot,
        };
        // Reserved W=1, R=0 is cleared per Privileged Spec WARL behavior.
        let (r, w) = if w && !r { (false, false) } else { (r, w) };
        Self {
            mode,
            r,
            w,
            x,
            locked,
            pmpaddr: pmpaddr & ((1u64 << 54) - 1),
        }
    }
}

/// 16-region 64-bit Physical Memory Protection unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pmp64Unit {
    pub entries: Vec<Pmp64Entry>,
}

impl Default for Pmp64Unit {
    fn default() -> Self {
        Self::new()
    }
}

impl Pmp64Unit {
    pub const MAX_REGIONS: usize = 16;

    pub fn new() -> Self {
        Self {
            entries: vec![Pmp64Entry::off(); Self::MAX_REGIONS],
        }
    }

    pub fn set_entry(&mut self, index: usize, entry: Pmp64Entry) -> Result<(), String> {
        if index >= Self::MAX_REGIONS {
            return Err(format!("PMP64 region index {index} out of range 0..16"));
        }
        if self.entries[index].locked {
            return Err(format!("PMP64 region {index} is locked"));
        }
        if index + 1 < Self::MAX_REGIONS
            && self.entries[index + 1].locked
            && self.entries[index + 1].mode == PmpAddrMode::Tor
        {
            return Err(format!(
                "PMP64 region {index} locked by TOR region {}",
                index + 1
            ));
        }
        if entry.w && !entry.r {
            return Err("PMP64 reserved permission W=1 with R=0".into());
        }
        self.entries[index] = entry;
        Ok(())
    }

    pub fn read_cfg_word(&self, cfg_idx: usize, xlen: u8) -> u64 {
        if xlen == 64 {
            let start = if cfg_idx == 2 { 8 } else { 0 };
            let mut val = 0u64;
            for i in 0..8 {
                val |= u64::from(self.entries[start + i].to_cfg_byte()) << (i * 8);
            }
            val
        } else {
            let start = cfg_idx * 4;
            let mut val = 0u64;
            for i in 0..4 {
                if start + i < Self::MAX_REGIONS {
                    val |= u64::from(self.entries[start + i].to_cfg_byte()) << (i * 8);
                }
            }
            val
        }
    }

    pub fn write_cfg_word(&mut self, cfg_idx: usize, val: u64, xlen: u8) {
        let (start, count) = if xlen == 64 {
            (if cfg_idx == 2 { 8 } else { 0 }, 8)
        } else {
            (cfg_idx * 4, 4)
        };
        for i in 0..count {
            let idx = start + i;
            if idx >= Self::MAX_REGIONS || self.entries[idx].locked {
                continue;
            }
            let byte = ((val >> (i * 8)) & 0xFF) as u8;
            let prev_addr = self.entries[idx].pmpaddr;
            self.entries[idx] = Pmp64Entry::from_csr(byte, prev_addr);
        }
    }

    pub fn write_addr(&mut self, idx: usize, val: u64) {
        if idx >= Self::MAX_REGIONS || self.entries[idx].locked {
            return;
        }
        if idx + 1 < Self::MAX_REGIONS
            && self.entries[idx + 1].locked
            && self.entries[idx + 1].mode == PmpAddrMode::Tor
        {
            return;
        }
        self.entries[idx].pmpaddr = val & ((1u64 << 54) - 1);
    }

    pub fn region_range(&self, idx: usize) -> Option<(u64, u64)> {
        let e = &self.entries[idx];
        match e.mode {
            PmpAddrMode::Off => None,
            PmpAddrMode::Tor => {
                let lo = if idx == 0 {
                    0u64
                } else {
                    self.entries[idx - 1].pmpaddr.saturating_mul(4)
                };
                let hi = e.pmpaddr.saturating_mul(4);
                (lo < hi).then_some((lo, hi))
            }
            PmpAddrMode::Na4 => {
                let base = e.pmpaddr.saturating_mul(4);
                Some((base, base.saturating_add(4)))
            }
            PmpAddrMode::Napot => {
                let tz = (!e.pmpaddr).trailing_zeros();
                if tz >= 60 {
                    return Some((0, u64::MAX));
                }
                let size = 1u64 << (tz + 3);
                let mask = !((1u64 << tz) - 1);
                let base = (e.pmpaddr & mask).saturating_mul(4);
                Some((base, base.saturating_add(size)))
            }
        }
    }

    pub fn check_access(
        &self,
        addr: u64,
        size: u64,
        access: PmpAccessKind,
        mode: PrivilegeMode,
    ) -> Result<(), String> {
        let end = addr.saturating_add(size.max(1));
        let mut cursor = addr;
        while cursor < end {
            let mut matched = false;
            for (idx, entry) in self.entries.iter().enumerate() {
                if let Some((lo, hi)) = self.region_range(idx) {
                    if cursor >= lo && cursor < hi {
                        matched = true;
                        if mode == PrivilegeMode::Machine && !entry.locked {
                            break;
                        }
                        let ok = match access {
                            PmpAccessKind::Load => entry.r,
                            PmpAccessKind::Store => entry.w,
                            PmpAccessKind::Execute => entry.x,
                        };
                        if !ok {
                            return Err(format!(
                                "PMP {access:?} fault at PA 0x{cursor:016x} (region {idx}, mode={mode:?})"
                            ));
                        }
                        // Advance past the checked contiguous region slice.
                        cursor = hi.min(end);
                        break;
                    }
                }
            }
            if !matched {
                if mode == PrivilegeMode::Machine {
                    cursor = cursor.saturating_add(1).min(end);
                    // Fast exit when no entries are active at all.
                    if self.entries.iter().all(|e| e.mode == PmpAddrMode::Off) {
                        return Ok(());
                    }
                } else {
                    return Err(format!(
                        "PMP {access:?} default-deny fault at PA 0x{cursor:016x} (mode={mode:?})"
                    ));
                }
            } else if cursor == addr {
                // M-mode unlocked match didn't advance cursor.
                return Ok(());
            }
        }
        Ok(())
    }

    /// True if all 16 regions are `Off` (fast-path bypass in M-mode / hot loops).
    #[inline]
    pub fn all_off(&self) -> bool {
        self.entries.iter().all(|e| e.mode == PmpAddrMode::Off)
    }
}

// ---------------------------------------------------------------------------
// ASID-Tagged TLB & Sv32 / Sv39 Page-Table Walker
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TlbEntry {
    pub vpn_tag: u64,
    pub page_mask: u64,
    pub ppn_base: u64,
    pub asid: u16,
    pub global: bool,
    pub r: bool,
    pub w: bool,
    pub x: bool,
    pub u: bool,
    pub a: bool,
    pub d: bool,
    pub lru_stamp: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MmuStats {
    pub itlb_hits: u64,
    pub itlb_misses: u64,
    pub dtlb_hits: u64,
    pub dtlb_misses: u64,
    pub ptw_walks: u64,
    pub tlb_flushes: u64,
    pub page_faults: u64,
    pub superpage_hits: u64,
}

#[derive(Debug, Clone)]
pub struct TlbSet {
    entries: Vec<Option<TlbEntry>>,
    clock: u64,
}

impl TlbSet {
    pub fn new(capacity: usize) -> Result<Self, String> {
        if capacity == 0 {
            return Err("TLB capacity must be >= 1".into());
        }
        Ok(Self {
            entries: vec![None; capacity],
            clock: 0,
        })
    }

    pub fn lookup(&mut self, vaddr: u64, asid: u16) -> Option<TlbEntry> {
        self.clock += 1;
        for slot in self.entries.iter_mut().flatten() {
            let masked = vaddr & slot.page_mask;
            if masked == slot.vpn_tag && (slot.global || slot.asid == asid) {
                slot.lru_stamp = self.clock;
                return Some(*slot);
            }
        }
        None
    }

    pub fn insert(&mut self, mut entry: TlbEntry) {
        self.clock += 1;
        entry.lru_stamp = self.clock;
        // Replace matching entry first.
        for slot in &mut self.entries {
            if let Some(existing) = slot {
                if existing.vpn_tag == entry.vpn_tag
                    && existing.page_mask == entry.page_mask
                    && existing.asid == entry.asid
                {
                    *slot = Some(entry);
                    return;
                }
            }
        }
        // Empty slot.
        for slot in &mut self.entries {
            if slot.is_none() {
                *slot = Some(entry);
                return;
            }
        }
        // LRU eviction.
        if let Some(victim) = self
            .entries
            .iter_mut()
            .min_by_key(|s| s.map(|e| e.lru_stamp).unwrap_or(0))
        {
            *victim = Some(entry);
        }
    }

    /// Execute `SFENCE.VMA` invalidation semantics:
    /// - `(None, None)`: flush entire TLB
    /// - `(None, Some(asid))`: flush all non-global entries with `asid`
    /// - `(Some(va), None)`: flush entries matching `va` across all ASIDs
    /// - `(Some(va), Some(asid))`: flush non-global entries matching `va` and `asid`
    pub fn flush(&mut self, vaddr: Option<u64>, asid: Option<u16>) {
        for slot in &mut self.entries {
            let Some(e) = *slot else { continue };
            let match_asid = match asid {
                None => true,
                Some(target) => !e.global && e.asid == target,
            };
            let match_va = match vaddr {
                None => true,
                Some(va) => (va & e.page_mask) == e.vpn_tag,
            };
            if match_asid && match_va {
                *slot = None;
            }
        }
    }
}

/// Complete ITLB + DTLB + Sv32/Sv39 hardware page-table walker.
#[derive(Debug, Clone, Copy)]
pub struct MmuTransCtx<'a> {
    pub vaddr: u64,
    pub access_size: u64,
    pub kind: MmuAccessKind,
    pub eff_mode: PrivilegeMode,
    pub satp: u64,
    pub xlen: u8,
    pub sum: bool,
    pub mxr: bool,
    pub pmp: &'a Pmp64Unit,
}

#[derive(Debug, Clone)]
pub struct MmuUnit {
    pub itlb: TlbSet,
    pub dtlb: TlbSet,
    pub hardware_ad_update: bool,
    pub stats: MmuStats,
}

impl MmuUnit {
    pub fn new(tlb_entries: usize) -> Result<Self, String> {
        Ok(Self {
            itlb: TlbSet::new(tlb_entries)?,
            dtlb: TlbSet::new(tlb_entries)?,
            hardware_ad_update: true,
            stats: MmuStats::default(),
        })
    }

    pub fn sfence_vma(&mut self, vaddr: Option<u64>, asid: Option<u16>) {
        self.itlb.flush(vaddr, asid);
        self.dtlb.flush(vaddr, asid);
        self.stats.tlb_flushes += 1;
    }

    /// Decode `satp` into `(MmuMode, asid, root_ppn)`.
    pub fn decode_satp(satp: u64, xlen: u8) -> (MmuMode, u16, u64) {
        if xlen == 32 {
            let mode = if (satp & 0x8000_0000) != 0 {
                MmuMode::Sv32
            } else {
                MmuMode::Bare
            };
            let asid = ((satp >> 22) & 0x1FF) as u16;
            let ppn = satp & 0x003F_FFFF;
            (mode, asid, ppn)
        } else {
            let mode_bits = (satp >> 60) & 0xF;
            let mode = match mode_bits {
                8 => MmuMode::Sv39,
                _ => MmuMode::Bare,
            };
            let asid = ((satp >> 44) & 0xFFFF) as u16;
            let ppn = satp & ((1u64 << 44) - 1);
            (mode, asid, ppn)
        }
    }

    #[inline]
    pub fn is_canonical_sv39(va: u64) -> bool {
        let sign = (va >> 38) & 1;
        let upper = va >> 39;
        if sign == 0 {
            upper == 0
        } else {
            upper == ((1u64 << 25) - 1)
        }
    }

    fn access_fault(kind: MmuAccessKind, vaddr: u64, paddr: Option<u64>, msg: String) -> MmuFault {
        let fk = match kind {
            MmuAccessKind::Fetch => MmuFaultKind::InstructionAccessFault,
            MmuAccessKind::Load => MmuFaultKind::LoadAccessFault,
            MmuAccessKind::Store => MmuFaultKind::StoreAccessFault,
        };
        MmuFault {
            kind: fk,
            vaddr,
            paddr,
            detail: msg,
        }
    }

    fn page_fault(kind: MmuAccessKind, vaddr: u64, msg: String) -> MmuFault {
        let fk = match kind {
            MmuAccessKind::Fetch => MmuFaultKind::InstructionPageFault,
            MmuAccessKind::Load => MmuFaultKind::LoadPageFault,
            MmuAccessKind::Store => MmuFaultKind::StorePageFault,
        };
        MmuFault {
            kind: fk,
            vaddr,
            paddr: None,
            detail: msg,
        }
    }

    fn check_leaf_perms(
        entry: &TlbEntry,
        kind: MmuAccessKind,
        eff_mode: PrivilegeMode,
        sum: bool,
        mxr: bool,
    ) -> Result<(), String> {
        // User/Supervisor isolation.
        if eff_mode == PrivilegeMode::User && !entry.u {
            return Err("U-mode access to supervisor-only page".into());
        }
        if eff_mode == PrivilegeMode::Supervisor && entry.u {
            if kind == MmuAccessKind::Fetch {
                return Err("S-mode instruction fetch from U-mode page".into());
            }
            if !sum {
                return Err("S-mode access to U-mode page with sstatus.SUM=0".into());
            }
        }
        match kind {
            MmuAccessKind::Fetch => {
                if !entry.x {
                    return Err("page not executable".into());
                }
            }
            MmuAccessKind::Load => {
                if !(entry.r || (mxr && entry.x)) {
                    return Err("page not readable".into());
                }
            }
            MmuAccessKind::Store => {
                if !entry.w {
                    return Err("page not writable".into());
                }
            }
        }
        Ok(())
    }

    /// Translate `ctx.vaddr` to physical address `pa` using Sv32/Sv39 page tables,
    /// enforcing PMP on every PTE read and the final physical address.
    /// `phys_rw(pa, size, None)` reads a PTE; `phys_rw(pa, size, Some(val))` updates A/D bits.
    pub fn translate<F>(&mut self, ctx: MmuTransCtx<'_>, mut phys_rw: F) -> Result<u64, MmuFault>
    where
        F: FnMut(u64, usize, Option<u64>) -> Result<u64, String>,
    {
        let MmuTransCtx {
            vaddr,
            access_size,
            kind,
            eff_mode,
            satp,
            xlen,
            sum,
            mxr,
            pmp,
        } = ctx;
        let (mode, asid, root_ppn) = Self::decode_satp(satp, xlen);
        // M-mode bypasses virtual translation.
        if eff_mode == PrivilegeMode::Machine || mode == MmuMode::Bare {
            let pa = if xlen == 32 {
                vaddr & 0xFFFF_FFFF
            } else {
                vaddr
            };
            pmp.check_access(pa, access_size, kind.to_pmp(), eff_mode)
                .map_err(|msg| Self::access_fault(kind, vaddr, Some(pa), msg))?;
            return Ok(pa);
        }

        if mode == MmuMode::Sv39 && !Self::is_canonical_sv39(vaddr) {
            self.stats.page_faults += 1;
            return Err(Self::page_fault(
                kind,
                vaddr,
                format!("non-canonical Sv39 virtual address 0x{vaddr:016x}"),
            ));
        }

        let tlb = if kind == MmuAccessKind::Fetch {
            &mut self.itlb
        } else {
            &mut self.dtlb
        };
        if let Some(hit) = tlb.lookup(vaddr, asid) {
            if kind == MmuAccessKind::Fetch {
                self.stats.itlb_hits += 1;
            } else {
                self.stats.dtlb_hits += 1;
            }
            if hit.page_mask != !0xFFF {
                self.stats.superpage_hits += 1;
            }
            if let Err(msg) = Self::check_leaf_perms(&hit, kind, eff_mode, sum, mxr) {
                self.stats.page_faults += 1;
                return Err(Self::page_fault(kind, vaddr, msg));
            }
            if !hit.a || (kind == MmuAccessKind::Store && !hit.d) {
                // Fall through to PTW to update A/D bits or raise page fault.
            } else {
                let pa = hit.ppn_base | (vaddr & !hit.page_mask);
                pmp.check_access(pa, access_size, kind.to_pmp(), eff_mode)
                    .map_err(|msg| Self::access_fault(kind, vaddr, Some(pa), msg))?;
                return Ok(pa);
            }
        } else if kind == MmuAccessKind::Fetch {
            self.stats.itlb_misses += 1;
        } else {
            self.stats.dtlb_misses += 1;
        }

        // Hardware Page-Table Walk (Sv32: 2 levels, 4B PTE; Sv39: 3 levels, 8B PTE).
        self.stats.ptw_walks += 1;
        let (levels, pte_size, vpns): (usize, usize, [u64; 3]) = match mode {
            MmuMode::Sv32 => (2, 4, [(vaddr >> 12) & 0x3FF, (vaddr >> 22) & 0x3FF, 0]),
            MmuMode::Sv39 => (
                3,
                8,
                [
                    (vaddr >> 12) & 0x1FF,
                    (vaddr >> 21) & 0x1FF,
                    (vaddr >> 30) & 0x1FF,
                ],
            ),
            MmuMode::Bare => unreachable!(),
        };

        let mut a = root_ppn << 12;
        for level in (0..levels).rev() {
            let pte_addr = a + vpns[level] * (pte_size as u64);
            // PMP check on PTE physical fetch (uses M-mode or effective mode; spec says
            // implicit PTW accesses check PMP against effective privilege mode).
            pmp.check_access(pte_addr, pte_size as u64, PmpAccessKind::Load, eff_mode)
                .map_err(|msg| {
                    Self::access_fault(
                        kind,
                        vaddr,
                        Some(pte_addr),
                        format!("PMP fault on PTE read: {msg}"),
                    )
                })?;
            let pte = phys_rw(pte_addr, pte_size, None).map_err(|msg| {
                Self::access_fault(
                    kind,
                    vaddr,
                    Some(pte_addr),
                    format!("PTE read fault: {msg}"),
                )
            })?;

            let v_bit = (pte & 1) != 0;
            let r_bit = (pte & 2) != 0;
            let w_bit = (pte & 4) != 0;
            let x_bit = (pte & 8) != 0;
            let u_bit = (pte & 16) != 0;
            let g_bit = (pte & 32) != 0;
            let a_bit = (pte & 64) != 0;
            let d_bit = (pte & 128) != 0;

            if !v_bit || (!r_bit && w_bit) {
                self.stats.page_faults += 1;
                return Err(Self::page_fault(
                    kind,
                    vaddr,
                    format!("invalid PTE 0x{pte:x} at level {level} for VA 0x{vaddr:016x}"),
                ));
            }

            let ppn = match mode {
                MmuMode::Sv32 => (pte >> 10) & 0x003F_FFFF,
                MmuMode::Sv39 => (pte >> 10) & ((1u64 << 44) - 1),
                MmuMode::Bare => unreachable!(),
            };

            if !r_bit && !x_bit {
                // Non-leaf pointer PTE.
                if level == 0 {
                    self.stats.page_faults += 1;
                    return Err(Self::page_fault(
                        kind,
                        vaddr,
                        "non-leaf PTE at level 0".into(),
                    ));
                }
                a = ppn << 12;
                continue;
            }

            // Leaf PTE found — verify superpage PPN alignment.
            let page_shift = match (mode, level) {
                (MmuMode::Sv32, 0) | (MmuMode::Sv39, 0) => 12u32,
                (MmuMode::Sv32, 1) => 22u32,
                (MmuMode::Sv39, 1) => 21u32,
                (MmuMode::Sv39, 2) => 30u32,
                _ => unreachable!(),
            };
            let super_mask = (1u64 << (page_shift - 12)) - 1;
            if (ppn & super_mask) != 0 {
                self.stats.page_faults += 1;
                return Err(Self::page_fault(
                    kind,
                    vaddr,
                    format!("misaligned superpage PTE ppn=0x{ppn:x} at level {level}"),
                ));
            }

            let page_mask = !((1u64 << page_shift) - 1);
            let mut entry = TlbEntry {
                vpn_tag: vaddr & page_mask,
                page_mask,
                ppn_base: ppn << 12,
                asid,
                global: g_bit,
                r: r_bit,
                w: w_bit,
                x: x_bit,
                u: u_bit,
                a: a_bit,
                d: d_bit,
                lru_stamp: 0,
            };

            if let Err(msg) = Self::check_leaf_perms(&entry, kind, eff_mode, sum, mxr) {
                self.stats.page_faults += 1;
                return Err(Self::page_fault(kind, vaddr, msg));
            }

            let need_a = !entry.a;
            let need_d = kind == MmuAccessKind::Store && !entry.d;
            if need_a || need_d {
                if !self.hardware_ad_update {
                    self.stats.page_faults += 1;
                    return Err(Self::page_fault(
                        kind,
                        vaddr,
                        "PTE A/D bit clear (software A/D fault)".into(),
                    ));
                }
                let updated = pte | 64 | if need_d { 128 } else { 0 };
                pmp.check_access(pte_addr, pte_size as u64, PmpAccessKind::Store, eff_mode)
                    .map_err(|msg| Self::access_fault(kind, vaddr, Some(pte_addr), msg))?;
                phys_rw(pte_addr, pte_size, Some(updated))
                    .map_err(|msg| Self::access_fault(kind, vaddr, Some(pte_addr), msg))?;
                entry.a = true;
                if need_d {
                    entry.d = true;
                }
            }

            let pa = entry.ppn_base | (vaddr & !entry.page_mask);
            pmp.check_access(pa, access_size, kind.to_pmp(), eff_mode)
                .map_err(|msg| Self::access_fault(kind, vaddr, Some(pa), msg))?;
            if level > 0 {
                self.stats.superpage_hits += 1;
            }
            if kind == MmuAccessKind::Fetch {
                self.itlb.insert(entry);
            } else {
                self.dtlb.insert(entry);
            }
            return Ok(pa);
        }

        self.stats.page_faults += 1;
        Err(Self::page_fault(
            kind,
            vaddr,
            "page table walk exhausted".into(),
        ))
    }
}

// ---------------------------------------------------------------------------
// Set-Associative Cache Hierarchy with Explicit MESI Coherence Protocol
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MesiState {
    Invalid,
    Shared,
    Exclusive,
    Modified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheConfig {
    pub sets: usize,
    pub ways: usize,
    pub line_bytes: usize,
}

impl CacheConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.sets == 0 || !self.sets.is_power_of_two() {
            return Err(format!(
                "cache sets {} must be a power of 2 >= 1",
                self.sets
            ));
        }
        if self.ways == 0 {
            return Err("cache ways must be >= 1".into());
        }
        if self.line_bytes < 8 || !self.line_bytes.is_power_of_two() {
            return Err(format!(
                "cache line_bytes {} must be a power of 2 >= 8",
                self.line_bytes
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CacheLine {
    tag: u64,
    state: MesiState,
    lru_stamp: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub writebacks: u64,
    pub coherence_invalidations: u64,
    pub snoop_downgrades: u64,
}

#[derive(Debug, Clone)]
pub struct SetAssocCache {
    pub config: CacheConfig,
    sets: Vec<Vec<CacheLine>>,
    line_shift: u32,
    set_mask: u64,
    clock: u64,
    pub stats: CacheStats,
}

impl SetAssocCache {
    pub fn new(config: CacheConfig) -> Result<Self, String> {
        config.validate()?;
        let line_shift = config.line_bytes.trailing_zeros();
        let set_mask = (config.sets - 1) as u64;
        let sets = vec![
            vec![
                CacheLine {
                    tag: 0,
                    state: MesiState::Invalid,
                    lru_stamp: 0,
                };
                config.ways
            ];
            config.sets
        ];
        Ok(Self {
            config,
            sets,
            line_shift,
            set_mask,
            clock: 0,
            stats: CacheStats::default(),
        })
    }

    #[inline]
    fn decompose(&self, paddr: u64) -> (usize, u64) {
        let line_idx = paddr >> self.line_shift;
        let set_idx = (line_idx & self.set_mask) as usize;
        let tag = line_idx >> self.set_mask.count_ones();
        (set_idx, tag)
    }

    pub fn line_state(&self, paddr: u64) -> MesiState {
        let (set_idx, tag) = self.decompose(paddr);
        self.sets[set_idx]
            .iter()
            .find(|l| l.state != MesiState::Invalid && l.tag == tag)
            .map(|l| l.state)
            .unwrap_or(MesiState::Invalid)
    }

    /// Access line (`is_write`), returning `(hit, evicted_dirty_line_paddr)`.
    pub fn access(
        &mut self,
        paddr: u64,
        is_write: bool,
        shared_in_peer: bool,
    ) -> (bool, Option<u64>) {
        self.clock += 1;
        let (set_idx, tag) = self.decompose(paddr);
        let set = &mut self.sets[set_idx];
        if let Some(line) = set
            .iter_mut()
            .find(|l| l.state != MesiState::Invalid && l.tag == tag)
        {
            self.stats.hits += 1;
            line.lru_stamp = self.clock;
            if is_write {
                line.state = MesiState::Modified;
            }
            return (true, None);
        }

        self.stats.misses += 1;
        // Find invalid way first, otherwise LRU victim.
        let victim_idx = set
            .iter()
            .position(|l| l.state == MesiState::Invalid)
            .unwrap_or_else(|| {
                set.iter()
                    .enumerate()
                    .min_by_key(|(_, l)| l.lru_stamp)
                    .map(|(i, _)| i)
                    .unwrap_or(0)
            });
        let old = set[victim_idx];
        let mut wb_addr = None;
        if old.state != MesiState::Invalid {
            self.stats.evictions += 1;
            if old.state == MesiState::Modified {
                self.stats.writebacks += 1;
                let line_idx = (old.tag << self.set_mask.count_ones()) | (set_idx as u64);
                wb_addr = Some(line_idx << self.line_shift);
            }
        }
        let next_state = if is_write {
            MesiState::Modified
        } else if shared_in_peer {
            MesiState::Shared
        } else {
            MesiState::Exclusive
        };
        set[victim_idx] = CacheLine {
            tag,
            state: next_state,
            lru_stamp: self.clock,
        };
        (false, wb_addr)
    }

    /// Process peer snoop read: downgrade `M/E -> S`, returning `true` if line was present (and whether dirty).
    pub fn snoop_read(&mut self, paddr: u64) -> (bool, bool) {
        let (set_idx, tag) = self.decompose(paddr);
        if let Some(line) = self.sets[set_idx]
            .iter_mut()
            .find(|l| l.state != MesiState::Invalid && l.tag == tag)
        {
            let was_dirty = line.state == MesiState::Modified;
            if matches!(line.state, MesiState::Modified | MesiState::Exclusive) {
                line.state = MesiState::Shared;
                self.stats.snoop_downgrades += 1;
                if was_dirty {
                    self.stats.writebacks += 1;
                }
            }
            return (true, was_dirty);
        }
        (false, false)
    }

    /// Process peer snoop write-invalidate: transition any resident copy to `Invalid`.
    pub fn snoop_invalidate(&mut self, paddr: u64) -> bool {
        let (set_idx, tag) = self.decompose(paddr);
        if let Some(line) = self.sets[set_idx]
            .iter_mut()
            .find(|l| l.state != MesiState::Invalid && l.tag == tag)
        {
            let was_dirty = line.state == MesiState::Modified;
            line.state = MesiState::Invalid;
            self.stats.coherence_invalidations += 1;
            if was_dirty {
                self.stats.writebacks += 1;
            }
            return true;
        }
        false
    }

    pub fn flush_all(&mut self) {
        for set in &mut self.sets {
            for line in set {
                if line.state == MesiState::Modified {
                    self.stats.writebacks += 1;
                }
                line.state = MesiState::Invalid;
            }
        }
    }
}

/// Single-core coherent L1I + L1D + shared L2 cache hierarchy.
#[derive(Debug, Clone)]
pub struct CoherentCacheHierarchy {
    pub l1i: SetAssocCache,
    pub l1d: SetAssocCache,
    pub l2: SetAssocCache,
}

impl CoherentCacheHierarchy {
    pub fn new(l1i: CacheConfig, l1d: CacheConfig, l2: CacheConfig) -> Result<Self, String> {
        Ok(Self {
            l1i: SetAssocCache::new(l1i)?,
            l1d: SetAssocCache::new(l1d)?,
            l2: SetAssocCache::new(l2)?,
        })
    }

    pub fn fetch(&mut self, paddr: u64) -> bool {
        let (hit, _) = self.l1i.access(paddr, false, false);
        if !hit {
            let (_, wb) = self.l2.access(paddr, false, false);
            let _ = wb;
        }
        hit
    }

    pub fn data_access(&mut self, paddr: u64, is_write: bool) -> bool {
        let (hit, wb) = self.l1d.access(paddr, is_write, false);
        if let Some(dirty_addr) = wb {
            let _ = self.l2.access(dirty_addr, true, false);
        }
        if !hit {
            let _ = self.l2.access(paddr, is_write, false);
        }
        hit
    }
}

/// Two-core snooping MESI cluster proving cache coherence invalidations & downgrades.
#[derive(Debug, Clone)]
pub struct CoherentMesiCluster {
    pub core0_l1d: SetAssocCache,
    pub core1_l1d: SetAssocCache,
    pub shared_l2: SetAssocCache,
}

impl CoherentMesiCluster {
    pub fn new(l1_cfg: CacheConfig, l2_cfg: CacheConfig) -> Result<Self, String> {
        Ok(Self {
            core0_l1d: SetAssocCache::new(l1_cfg.clone())?,
            core1_l1d: SetAssocCache::new(l1_cfg)?,
            shared_l2: SetAssocCache::new(l2_cfg)?,
        })
    }

    pub fn access(&mut self, core_id: usize, paddr: u64, is_write: bool) -> Result<bool, String> {
        let (me, peer) = match core_id {
            0 => (&mut self.core0_l1d, &mut self.core1_l1d),
            1 => (&mut self.core1_l1d, &mut self.core0_l1d),
            _ => return Err(format!("invalid MESI cluster core_id {core_id}")),
        };
        let was_hit = me.line_state(paddr) != MesiState::Invalid;
        if is_write {
            peer.snoop_invalidate(paddr);
            let (_, wb) = me.access(paddr, true, false);
            if let Some(dirty) = wb {
                let _ = self.shared_l2.access(dirty, true, false);
            }
            if !was_hit {
                let _ = self.shared_l2.access(paddr, false, false);
            }
        } else if !was_hit {
            let (peer_has, peer_dirty) = peer.snoop_read(paddr);
            if peer_dirty {
                let _ = self.shared_l2.access(paddr, true, false);
            }
            let (_, wb) = me.access(paddr, false, peer_has);
            if let Some(dirty) = wb {
                let _ = self.shared_l2.access(dirty, true, false);
            }
            if !peer_has {
                let _ = self.shared_l2.access(paddr, false, false);
            }
        } else {
            let _ = me.access(paddr, false, false);
        }
        Ok(was_hit)
    }
}

// ---------------------------------------------------------------------------
// BTB + Gshare 2-bit Saturating-Counter Branch Predictor
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchPredictorStats {
    pub predictions: u64,
    pub hits: u64,
    pub mispredicts: u64,
    pub accuracy_pct: f64,
}

#[derive(Debug, Clone)]
pub struct BranchPredictor {
    btb: Vec<Option<(u64, u64)>>, // (pc_tag, target_pc)
    pht: Vec<u8>,                 // 2-bit saturating counters (0..=3)
    ghr: usize,
    btb_mask: usize,
    pht_mask: usize,
    pub predictions: u64,
    pub hits: u64,
    pub mispredicts: u64,
}

impl BranchPredictor {
    pub fn new(btb_entries: usize, pht_entries: usize) -> Result<Self, String> {
        if btb_entries == 0 || !btb_entries.is_power_of_two() {
            return Err("BTB entries must be power of 2 >= 1".into());
        }
        if pht_entries == 0 || !pht_entries.is_power_of_two() {
            return Err("PHT entries must be power of 2 >= 1".into());
        }
        Ok(Self {
            btb: vec![None; btb_entries],
            pht: vec![1u8; pht_entries], // Weakly not-taken initial state.
            ghr: 0,
            btb_mask: btb_entries - 1,
            pht_mask: pht_entries - 1,
            predictions: 0,
            hits: 0,
            mispredicts: 0,
        })
    }

    #[inline]
    fn btb_idx(&self, pc: u64) -> usize {
        ((pc >> 1) as usize) & self.btb_mask
    }

    #[inline]
    fn pht_idx(&self, pc: u64) -> usize {
        (((pc >> 1) as usize) ^ self.ghr) & self.pht_mask
    }

    pub fn predict(&self, pc: u64, fallthrough_pc: u64) -> (bool, u64) {
        let taken = self.pht[self.pht_idx(pc)] >= 2;
        if taken {
            if let Some((tag, target)) = self.btb[self.btb_idx(pc)] {
                if tag == pc {
                    return (true, target);
                }
            }
        }
        (false, fallthrough_pc)
    }

    pub fn update(&mut self, pc: u64, fallthrough_pc: u64, actual_taken: bool, actual_target: u64) {
        let (pred_taken, pred_target) = self.predict(pc, fallthrough_pc);
        self.predictions += 1;
        if pred_taken == actual_taken && pred_target == actual_target {
            self.hits += 1;
        } else {
            self.mispredicts += 1;
        }
        let pidx = self.pht_idx(pc);
        if actual_taken {
            self.pht[pidx] = (self.pht[pidx] + 1).min(3);
            let bidx = self.btb_idx(pc);
            self.btb[bidx] = Some((pc, actual_target));
        } else {
            self.pht[pidx] = self.pht[pidx].saturating_sub(1);
        }
        self.ghr = ((self.ghr << 1) | usize::from(actual_taken)) & self.pht_mask;
    }

    pub fn stats(&self) -> BranchPredictorStats {
        let acc = if self.predictions == 0 {
            0.0
        } else {
            (self.hits as f64 / self.predictions as f64) * 100.0
        };
        BranchPredictorStats {
            predictions: self.predictions,
            hits: self.hits,
            mispredicts: self.mispredicts,
            accuracy_pct: acc,
        }
    }
}

// ---------------------------------------------------------------------------
// CLINT (Core-Local Interruptor) & PLIC (Platform-Level Interrupt Controller)
// ---------------------------------------------------------------------------

pub const CLINT_BASE: u64 = 0x0200_0000;
pub const PLIC_BASE: u64 = 0x0C00_0000;
pub const UART0_BASE: u64 = 0x1000_0000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Clint {
    pub msip: u32,
    pub mtime: u64,
    pub mtimecmp: u64,
}

impl Default for Clint {
    fn default() -> Self {
        Self::new()
    }
}

impl Clint {
    pub fn new() -> Self {
        Self {
            msip: 0,
            mtime: 0,
            mtimecmp: u64::MAX,
        }
    }

    pub fn tick(&mut self, cycles: u64) {
        self.mtime = self.mtime.saturating_add(cycles);
    }

    pub fn timer_irq_pending(&self) -> bool {
        self.mtime >= self.mtimecmp
    }

    pub fn sw_irq_pending(&self) -> bool {
        (self.msip & 1) != 0
    }

    pub fn read_u64(&self, offset: u64) -> u64 {
        match offset {
            0x0000 => u64::from(self.msip),
            0x4000 => self.mtimecmp,
            0xBFF8 => self.mtime,
            _ => 0,
        }
    }

    pub fn write_u64(&mut self, offset: u64, val: u64) {
        match offset {
            0x0000 => self.msip = (val & 1) as u32,
            0x4000 => self.mtimecmp = val,
            0xBFF8 => self.mtime = val,
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plic {
    pub priority: [u32; 32],
    pub pending: u32,
    pub enable_m: u32,
    pub enable_s: u32,
    pub threshold_m: u32,
    pub threshold_s: u32,
    pub claimed_m: u32,
    pub claimed_s: u32,
}

impl Default for Plic {
    fn default() -> Self {
        Self::new()
    }
}

impl Plic {
    pub fn new() -> Self {
        Self {
            priority: [0u32; 32],
            pending: 0,
            enable_m: 0,
            enable_s: 0,
            threshold_m: 0,
            threshold_s: 0,
            claimed_m: 0,
            claimed_s: 0,
        }
    }

    pub fn raise_irq(&mut self, irq_id: u32) {
        if (1..32).contains(&irq_id) {
            self.pending |= 1u32 << irq_id;
        }
    }

    fn best_irq(&self, enable: u32, threshold: u32, claimed: u32) -> u32 {
        let mut best_id = 0u32;
        let mut best_prio = threshold;
        let mask = self.pending & enable & !claimed;
        for id in 1..32u32 {
            if (mask & (1u32 << id)) != 0 {
                let p = self.priority[id as usize];
                if p > best_prio {
                    best_prio = p;
                    best_id = id;
                }
            }
        }
        best_id
    }

    pub fn m_ext_irq_pending(&self) -> bool {
        self.best_irq(self.enable_m, self.threshold_m, self.claimed_m) != 0
    }

    pub fn s_ext_irq_pending(&self) -> bool {
        self.best_irq(self.enable_s, self.threshold_s, self.claimed_s) != 0
    }

    pub fn claim(&mut self, supervisor: bool) -> u32 {
        let (enable, threshold, claimed) = if supervisor {
            (self.enable_s, self.threshold_s, self.claimed_s)
        } else {
            (self.enable_m, self.threshold_m, self.claimed_m)
        };
        let id = self.best_irq(enable, threshold, claimed);
        if id != 0 {
            self.pending &= !(1u32 << id);
            if supervisor {
                self.claimed_s |= 1u32 << id;
            } else {
                self.claimed_m |= 1u32 << id;
            }
        }
        id
    }

    pub fn complete(&mut self, supervisor: bool, irq_id: u32) {
        if (1..32).contains(&irq_id) {
            if supervisor {
                self.claimed_s &= !(1u32 << irq_id);
            } else {
                self.claimed_m &= !(1u32 << irq_id);
            }
        }
    }

    pub fn read_u32(&mut self, offset: u64) -> u32 {
        if offset < 0x80 && offset.is_multiple_of(4) {
            let idx = (offset / 4) as usize;
            return self.priority[idx];
        }
        match offset {
            0x1000 => self.pending,
            0x2000 => self.enable_m,
            0x2080 => self.enable_s,
            0x20_0000 => self.threshold_m,
            0x20_0004 => self.claim(false),
            0x20_1000 => self.threshold_s,
            0x20_1004 => self.claim(true),
            _ => 0,
        }
    }

    pub fn write_u32(&mut self, offset: u64, val: u32) {
        if offset < 0x80 && offset.is_multiple_of(4) {
            let idx = (offset / 4) as usize;
            if idx > 0 {
                self.priority[idx] = val;
            }
            return;
        }
        match offset {
            0x2000 => self.enable_m = val & !1,
            0x2080 => self.enable_s = val & !1,
            0x20_0000 => self.threshold_m = val,
            0x20_0004 => self.complete(false, val),
            0x20_1000 => self.threshold_s = val,
            0x20_1004 => self.complete(true, val),
            _ => {}
        }
    }
}
