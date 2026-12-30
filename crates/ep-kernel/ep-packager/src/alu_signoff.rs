//! Fail-closed SKY130 6-ALU Physical Signoff Ledger (Magic DRC + Netgen LVS + R+C PEX + MC_MM_SWITCH).

use crate::package_rlgc::DieToBallPortMap;
use serde::{Deserialize, Serialize};

pub const SIX_SKY130_ALUS: [&str; 6] = [
    "alu_binary_8b",
    "alu_ternary_4t",
    "alu_q4_2d",
    "alu_q4_4d",
    "alu_mixed_radix",
    "alu_rv32_exec",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AluSignoffStatus {
    UnqualifiedNoGo,
    DrcLvsPexVerifiedSoftwareEda,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AluPhysicalReceipt {
    pub alu_id: String,
    pub magic_drc_count: Option<u32>,
    pub netgen_lvs_unique_exact_pins: bool,
    pub magic_pex_extresist_on: bool,
    pub pex_extracted_resistors: usize,
    pub pex_extracted_caps: usize,
    pub sky130_mc_mm_switch_active: bool,
    pub gds_sha256: Option<String>,
    pub pex_spice_sha256: Option<String>,
}

impl AluPhysicalReceipt {
    pub fn unverified(alu_id: impl Into<String>) -> Self {
        Self {
            alu_id: alu_id.into(),
            magic_drc_count: None,
            netgen_lvs_unique_exact_pins: false,
            magic_pex_extresist_on: false,
            pex_extracted_resistors: 0,
            pex_extracted_caps: 0,
            sky130_mc_mm_switch_active: false,
            gds_sha256: None,
            pex_spice_sha256: None,
        }
    }

    pub fn evaluate(&self) -> (AluSignoffStatus, Vec<String>) {
        let mut blockers = Vec::new();
        match self.magic_drc_count {
            Some(0) => {}
            Some(n) => blockers.push(format!("Magic DRC failed with {n} violation(s)")),
            None => blockers.push("Magic DRC receipt missing".to_string()),
        }
        if !self.netgen_lvs_unique_exact_pins {
            blockers.push("Netgen root-level terminal LVS not uniquely matched".to_string());
        }
        if !self.magic_pex_extresist_on
            || self.pex_extracted_resistors == 0
            || self.pex_extracted_caps == 0
        {
            blockers
                .push("Full R+C Magic PEX (ext2spice extresist on) missing or C-only".to_string());
        }
        if !self.sky130_mc_mm_switch_active {
            blockers
                .push("SKY130 MC_MM_SWITCH statistical mismatch expressions inactive".to_string());
        }
        if !is_valid_sha256(self.gds_sha256.as_deref()) {
            blockers.push("GDSII SHA-256 receipt missing or malformed".to_string());
        }
        if !is_valid_sha256(self.pex_spice_sha256.as_deref()) {
            blockers.push("PEX SPICE SHA-256 receipt missing or malformed".to_string());
        }

        if blockers.is_empty() {
            (AluSignoffStatus::DrcLvsPexVerifiedSoftwareEda, blockers)
        } else {
            (AluSignoffStatus::UnqualifiedNoGo, blockers)
        }
    }

    /// Evaluate die-level physical signoff together with exact 1-to-1 die-pad-to-package-ball mapping.
    pub fn evaluate_with_die_to_ball_map(
        &self,
        port_map: &DieToBallPortMap,
    ) -> (AluSignoffStatus, Vec<String>) {
        let (mut status, mut blockers) = self.evaluate();
        if let Err(err) = port_map.validate() {
            blockers.push(format!("DieToBallPortMap validation failed: {err}"));
            status = AluSignoffStatus::UnqualifiedNoGo;
        }
        (status, blockers)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AluCampaignSummary {
    pub total_alus: usize,
    pub verified_alus: usize,
    pub all_six_passed: bool,
    pub blockers_by_alu: Vec<(String, Vec<String>)>,
}

pub fn audit_six_alu_campaign(receipts: &[AluPhysicalReceipt]) -> AluCampaignSummary {
    let mut verified = 0usize;
    let mut blockers_by_alu = Vec::new();

    for &alu in &SIX_SKY130_ALUS {
        let rec = receipts
            .iter()
            .find(|r| r.alu_id == alu)
            .cloned()
            .unwrap_or_else(|| AluPhysicalReceipt::unverified(alu));
        let (status, blockers) = rec.evaluate();
        if status == AluSignoffStatus::DrcLvsPexVerifiedSoftwareEda {
            verified += 1;
        }
        blockers_by_alu.push((alu.to_string(), blockers));
    }

    AluCampaignSummary {
        total_alus: SIX_SKY130_ALUS.len(),
        verified_alus: verified,
        all_six_passed: verified == SIX_SKY130_ALUS.len(),
        blockers_by_alu,
    }
}

fn is_valid_sha256(s: Option<&str>) -> bool {
    match s {
        Some(h) => h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()),
        None => false,
    }
}
