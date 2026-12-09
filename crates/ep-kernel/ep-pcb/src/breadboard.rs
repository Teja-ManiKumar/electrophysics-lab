//! Solderless Breadboard Parasitics Profile (adjacent strip capacitance, spring contact R, jumper L).

use ep_circuit::{TransientCircuit, TransientError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BreadboardProfile {
    /// Stray capacitance between adjacent 5-hole metal contact strips (F, typical 2-4 pF).
    pub strip_to_strip_c_f: f64,
    /// Spring-clip insertion contact resistance per tie-point (Ohm, typical 0.1-0.5 Ohm).
    pub contact_r_ohm: f64,
    /// Inductance of a typical 50-100 mm breadboard jumper wire loop (H, typical 15-30 nH).
    pub jumper_l_h: f64,
}

impl Default for BreadboardProfile {
    fn default() -> Self {
        Self {
            strip_to_strip_c_f: 2.5e-12,
            contact_r_ohm: 0.15,
            jumper_l_h: 15e-9,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BreadboardNetParasitics {
    pub total_contact_r_ohm: f64,
    pub total_stray_c_f: f64,
    pub total_jumper_l_h: f64,
    pub self_resonant_freq_hz: f64,
}

impl BreadboardProfile {
    /// Compute total parasitics for a breadboard net with `insertions` clips, `adjacent_rows`
    /// neighboring active strips, and `jumper_count` wire jumpers.
    pub fn evaluate_net(
        &self,
        insertions: usize,
        adjacent_rows: usize,
        jumper_count: usize,
    ) -> BreadboardNetParasitics {
        let total_contact_r_ohm = (insertions.max(1) as f64) * self.contact_r_ohm;
        let total_stray_c_f = (adjacent_rows.max(1) as f64) * self.strip_to_strip_c_f;
        let total_jumper_l_h = (jumper_count.max(1) as f64) * self.jumper_l_h;
        let f_res: f64 = 1.0
            / (2.0 * std::f64::consts::PI * (total_jumper_l_h * total_stray_c_f).sqrt().max(1e-18));
        BreadboardNetParasitics {
            total_contact_r_ohm,
            total_stray_c_f,
            total_jumper_l_h,
            self_resonant_freq_hz: f_res,
        }
    }

    /// Stamp a solderless breadboard jumper connection into a `TransientCircuit`.
    pub fn stamp_jumper(
        &self,
        tc: &mut TransientCircuit,
        src_node: &str,
        dst_node: &str,
        gnd_node: &str,
        label: &str,
    ) -> Result<(), TransientError> {
        // Two spring-clip contacts (source + destination) + jumper wire inductance + adjacent strip C
        tc.add_inductor(
            src_node,
            dst_node,
            self.jumper_l_h,
            2.0 * self.contact_r_ohm,
            Some(0.0),
            &format!("L_bb_{label}"),
        )?;
        tc.add_capacitor(
            dst_node,
            gnd_node,
            self.strip_to_strip_c_f,
            Some(0.0),
            &format!("C_bb_{label}"),
        )?;
        Ok(())
    }
}
