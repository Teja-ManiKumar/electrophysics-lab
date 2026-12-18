//! Wave 9A (#181 / audit Sec. 8) — Arbitrary Pauli-String Hamiltonian Solver &
//! Physical Superconducting QPU Layout + EM Parameter Extraction + Cryogenic Electrothermal Coupling.

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

const H_PLANCK: f64 = 6.626_070_15e-34; // J*s
const E_CHARGE: f64 = 1.602_176_634e-19; // C
const K_BOLTZMANN: f64 = 1.380_649e-23; // J/K
const PHI0_OVER_2PI: f64 = H_PLANCK / (2.0 * E_CHARGE * 2.0 * PI); // reduced flux quantum (Wb)
const C0_M_PER_S: f64 = 299_792_458.0;

const MAX_HAMILTONIAN_QUBITS: usize = 4;
const MAX_PAULI_TERMS: usize = 64;
const MAX_TIME_STEPS: usize = 4000;

#[derive(Debug, Clone, Copy, Default)]
struct C64 {
    re: f64,
    im: f64,
}

impl C64 {
    const ZERO: Self = Self { re: 0.0, im: 0.0 };
    const ONE: Self = Self { re: 1.0, im: 0.0 };
    fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
    fn scale(self, s: f64) -> Self {
        Self::new(self.re * s, self.im * s)
    }
    fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }
    fn norm_sq(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PauliTermSpec {
    /// Coefficient in GHz (angular frequency = 2 * pi * coeff_ghz).
    pub coeff_ghz: f64,
    /// Pauli string of length `n_qubits`, characters in {'I', 'X', 'Y', 'Z'}.
    pub pauli: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArbitraryHamiltonianRequest {
    pub n_qubits: usize,
    pub terms: Vec<PauliTermSpec>,
    /// Initial computational basis state index (0..2^n).
    #[serde(default)]
    pub initial_basis_state: usize,
    /// Total evolution duration in nanoseconds.
    pub duration_ns: f64,
    /// Integration step count (RK4).
    #[serde(default = "default_steps")]
    pub steps: usize,
}

fn default_steps() -> usize {
    200
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArbitraryHamiltonianReport {
    pub n_qubits: usize,
    pub hilbert_dim: usize,
    pub duration_ns: f64,
    pub steps: usize,
    pub norm_final: f64,
    pub energy_expectation_ghz: f64,
    pub z_expectations: Vec<f64>,
    pub probabilities: Vec<f64>,
    pub trace_times_ns: Vec<f64>,
    pub trace_p0: Vec<f64>,
}

fn apply_hamiltonian(n_qubits: usize, terms: &[PauliTermSpec], psi: &[C64]) -> Vec<C64> {
    let dim = psi.len();
    let mut out = vec![C64::ZERO; dim];
    for term in terms {
        let omega = 2.0 * PI * term.coeff_ghz; // rad/ns
        let bytes = term.pauli.as_bytes();
        for (basis, &amp) in psi.iter().enumerate() {
            if amp.norm_sq() == 0.0 {
                continue;
            }
            let mut target = basis;
            let mut phase = C64::ONE;
            for (q, &ch) in bytes.iter().enumerate() {
                let bit_pos = n_qubits - 1 - q;
                let bit = (basis >> bit_pos) & 1;
                match ch {
                    b'I' => {}
                    b'Z' => {
                        if bit == 1 {
                            phase = phase.scale(-1.0);
                        }
                    }
                    b'X' => {
                        target ^= 1 << bit_pos;
                    }
                    b'Y' => {
                        target ^= 1 << bit_pos;
                        // Y|0> = i|1>, Y|1> = -i|0>
                        let y_phase = if bit == 0 {
                            C64::new(0.0, 1.0)
                        } else {
                            C64::new(0.0, -1.0)
                        };
                        phase = phase.mul(y_phase);
                    }
                    _ => {}
                }
            }
            out[target] = out[target].add(amp.mul(phase).scale(omega));
        }
    }
    out
}

/// Evolve an arbitrary 1..=4 qubit Pauli-string Hamiltonian via 4th-order Runge-Kutta.
pub fn run_arbitrary_hamiltonian(
    req: &ArbitraryHamiltonianRequest,
) -> Result<ArbitraryHamiltonianReport, String> {
    if req.n_qubits == 0 || req.n_qubits > MAX_HAMILTONIAN_QUBITS {
        return Err(format!(
            "nQubits must be in 1..={MAX_HAMILTONIAN_QUBITS} (got {})",
            req.n_qubits
        ));
    }
    if req.terms.is_empty() || req.terms.len() > MAX_PAULI_TERMS {
        return Err(format!(
            "Hamiltonian terms count must be in 1..={MAX_PAULI_TERMS} (got {})",
            req.terms.len()
        ));
    }
    let dim = 1usize << req.n_qubits;
    if req.initial_basis_state >= dim {
        return Err(format!(
            "initialBasisState {} out of bounds for {}-qubit Hilbert space (0..{})",
            req.initial_basis_state, req.n_qubits, dim
        ));
    }
    if !req.duration_ns.is_finite() || req.duration_ns < 0.0 || req.duration_ns > 10_000.0 {
        return Err("durationNs must be finite and in 0..=10000 ns".to_string());
    }
    if req.steps == 0 || req.steps > MAX_TIME_STEPS {
        return Err(format!(
            "steps must be in 1..={MAX_TIME_STEPS} (got {})",
            req.steps
        ));
    }

    let mut clean_terms = Vec::with_capacity(req.terms.len());
    for t in &req.terms {
        if !t.coeff_ghz.is_finite() {
            return Err("Pauli term coeffGhz must be finite".to_string());
        }
        let s = t.pauli.trim().to_ascii_uppercase();
        if s.len() != req.n_qubits || !s.bytes().all(|b| matches!(b, b'I' | b'X' | b'Y' | b'Z')) {
            return Err(format!(
                "invalid Pauli string '{}' for {} qubits (use I/X/Y/Z)",
                t.pauli, req.n_qubits
            ));
        }
        clean_terms.push(PauliTermSpec {
            coeff_ghz: t.coeff_ghz,
            pauli: s,
        });
    }

    let mut psi = vec![C64::ZERO; dim];
    psi[req.initial_basis_state] = C64::ONE;
    let dt = req.duration_ns / req.steps as f64;
    let neg_i = C64::new(0.0, -1.0);

    let deriv = |state: &[C64]| -> Vec<C64> {
        let h_psi = apply_hamiltonian(req.n_qubits, &clean_terms, state);
        h_psi.into_iter().map(|v| v.mul(neg_i)).collect()
    };

    let sample_stride = (req.steps / 40).max(1);
    let mut trace_times_ns = Vec::with_capacity(42);
    let mut trace_p0 = Vec::with_capacity(42);
    trace_times_ns.push(0.0);
    trace_p0.push(psi[0].norm_sq());

    for step in 1..=req.steps {
        let k1 = deriv(&psi);
        let s2: Vec<C64> = psi
            .iter()
            .zip(&k1)
            .map(|(&p, &k)| p.add(k.scale(0.5 * dt)))
            .collect();
        let k2 = deriv(&s2);
        let s3: Vec<C64> = psi
            .iter()
            .zip(&k2)
            .map(|(&p, &k)| p.add(k.scale(0.5 * dt)))
            .collect();
        let k3 = deriv(&s3);
        let s4: Vec<C64> = psi
            .iter()
            .zip(&k3)
            .map(|(&p, &k)| p.add(k.scale(dt)))
            .collect();
        let k4 = deriv(&s4);

        for i in 0..dim {
            let inc = k1[i]
                .add(k2[i].scale(2.0))
                .add(k3[i].scale(2.0))
                .add(k4[i])
                .scale(dt / 6.0);
            psi[i] = psi[i].add(inc);
        }

        if step % sample_stride == 0 || step == req.steps {
            trace_times_ns.push(step as f64 * dt);
            trace_p0.push(psi[0].norm_sq());
        }
    }

    let norm_final: f64 = psi.iter().map(|a| a.norm_sq()).sum();
    let h_psi = apply_hamiltonian(req.n_qubits, &clean_terms, &psi);
    let energy_rad_ns: f64 = psi
        .iter()
        .zip(&h_psi)
        .map(|(&p, &hp)| p.conj().mul(hp).re)
        .sum();
    let energy_expectation_ghz = energy_rad_ns / (2.0 * PI);

    let mut z_expectations = vec![0.0; req.n_qubits];
    let probabilities: Vec<f64> = psi.iter().map(|a| a.norm_sq()).collect();
    for (basis, &prob) in probabilities.iter().enumerate() {
        for (q, z_exp) in z_expectations.iter_mut().enumerate() {
            let bit = (basis >> (req.n_qubits - 1 - q)) & 1;
            *z_exp += if bit == 0 { prob } else { -prob };
        }
    }

    Ok(ArbitraryHamiltonianReport {
        n_qubits: req.n_qubits,
        hilbert_dim: dim,
        duration_ns: req.duration_ns,
        steps: req.steps,
        norm_final,
        energy_expectation_ghz,
        z_expectations,
        probabilities,
        trace_times_ns,
        trace_p0,
    })
}

// ---------------------------------------------------------------------------
// Physical Superconducting QPU Layout + EM Extraction + Cryo Electrothermal
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransmonLayoutSpec {
    pub id: String,
    pub pad_w_um: f64,
    pub pad_h_um: f64,
    pub pad_gap_um: f64,
    pub jj_ic_na: f64,
    #[serde(default = "default_substrate_er")]
    pub substrate_er: f64,
}

fn default_substrate_er() -> f64 {
    11.7 // Silicon at mK
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpwResonatorSpec {
    pub length_mm: f64,
    #[serde(default = "default_z0")]
    pub z0_ohm: f64,
    pub coupling_cap_ff: f64,
    #[serde(default = "default_q_ext")]
    pub q_external: f64,
}

fn default_z0() -> f64 {
    50.0
}
fn default_q_ext() -> f64 {
    8000.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CryoBudgetSpec {
    pub drive_lines: usize,
    pub drive_power_dbm_at_300k: f64,
    pub total_attenuation_db: f64,
    pub mixing_chamber_mk: f64,
    #[serde(default = "default_mxc_cooling_uw")]
    pub mxc_cooling_capacity_uw: f64,
}

fn default_mxc_cooling_uw() -> f64 {
    20.0 // 20 uW @ 15-20 mK typical dilution fridge
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QpuPhysicalDesignRequest {
    pub transmon: TransmonLayoutSpec,
    pub resonator: CpwResonatorSpec,
    #[serde(default = "default_coupler_cap")]
    pub coupler_cap_ff: f64,
    pub cryo: CryoBudgetSpec,
}

fn default_coupler_cap() -> f64 {
    4.5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QpuPhysicalDesignReport {
    pub qubit_id: String,
    pub c_sigma_ff: f64,
    pub ec_mhz: f64,
    pub ej_ghz: f64,
    pub ej_over_ec: f64,
    pub f01_ghz: f64,
    pub anharmonicity_mhz: f64,
    pub f_resonator_ghz: f64,
    pub detuning_ghz: f64,
    pub coupling_g_mhz: f64,
    pub dispersive_chi_mhz: f64,
    pub purcell_t1_us: f64,
    pub zz_crosstalk_khz: f64,
    pub thermal_photons_mxc: f64,
    pub mxc_total_heat_load_uw: f64,
    pub mxc_margin_uw: f64,
    pub transmon_regime_ok: bool,
    pub cryo_budget_ok: bool,
    pub signoff_passed: bool,
    pub warnings: Vec<String>,
    /// Full 2x2 3D Laplace-Poisson Maxwell capacitance matrix in fF (Pad A, Pad B).
    pub maxwell_cap_matrix_ff: Vec<Vec<f64>>,
    pub em_grid_dims: [usize; 3],
    pub em_solver_iterations: usize,
    pub em_solver_residual: f64,
}

/// Extract EM parameters, circuit-QED dispersive coupling, and cryogenic electrothermal budget
/// from physical superconducting transmon + CPW resonator + coupler layout dimensions.
pub fn run_qpu_physical_design(
    req: &QpuPhysicalDesignRequest,
) -> Result<QpuPhysicalDesignReport, String> {
    let t = &req.transmon;
    let r = &req.resonator;
    let c = &req.cryo;

    if t.pad_w_um <= 0.0 || t.pad_h_um <= 0.0 || t.pad_gap_um <= 0.0 || t.jj_ic_na <= 0.0 {
        return Err(
            "transmon geometry (padWUm, padHUm, padGapUm) and jjIcNa must be > 0".to_string(),
        );
    }
    if r.length_mm <= 0.0 || r.z0_ohm <= 0.0 || r.coupling_cap_ff <= 0.0 || r.q_external <= 0.0 {
        return Err(
            "resonator lengthMm, z0Ohm, couplingCapFf, and qExternal must be > 0".to_string(),
        );
    }
    if c.drive_lines == 0 || c.mixing_chamber_mk <= 0.0 || c.mxc_cooling_capacity_uw <= 0.0 {
        return Err(
            "cryo driveLines, mixingChamberMk, and mxcCoolingCapacityUw must be > 0".to_string(),
        );
    }

    // 1. Real 3D sparse Laplace-Poisson Maxwell capacitance extraction (ep-em)
    let eps_eff = 0.5 * (t.substrate_er + 1.0);
    let em_3d = ep_em::extract_transmon_3d_capacitance(&ep_em::Transmon3DEmRequest {
        pad_w_um: t.pad_w_um,
        pad_h_um: t.pad_h_um,
        pad_gap_um: t.pad_gap_um,
        substrate_er: t.substrate_er,
        pocket_margin_um: 120.0,
        substrate_thickness_um: 350.0,
        air_height_um: 350.0,
        grid_nxy: 23,
        grid_nz: 13,
    })?;
    let c_pad_ff = em_3d.c_diff_ff;
    let c_jj_ff = 2.0; // intrinsic AlOx junction capacitance
    let c_sigma_ff = (c_pad_ff + c_jj_ff + r.coupling_cap_ff + req.coupler_cap_ff).max(10.0);
    let c_sigma_f = c_sigma_ff * 1e-15;

    // 2. Charging energy E_C = e^2 / (2 * C_sigma) and Josephson energy E_J = (Phi0 / 2pi) * I_c
    let ec_j = (E_CHARGE * E_CHARGE) / (2.0 * c_sigma_f);
    let ec_mhz = (ec_j / H_PLANCK) * 1e-6;
    let ej_j = PHI0_OVER_2PI * (t.jj_ic_na * 1e-9);
    let ej_ghz = (ej_j / H_PLANCK) * 1e-9;
    let ej_over_ec = (ej_ghz * 1e3) / ec_mhz.max(1e-6);

    // Transmon transition frequency f01 ≈ sqrt(8 E_J E_C) - E_C, anharmonicity α ≈ -E_C
    let ec_ghz = ec_mhz * 1e-3;
    let f01_ghz = (8.0 * ej_ghz * ec_ghz).sqrt() - ec_ghz;
    let anharmonicity_mhz = -ec_mhz;

    // 3. Quarter-wave CPW readout resonator f_r = c / (4 * L * sqrt(eps_eff))
    let f_resonator_ghz = (C0_M_PER_S / (4.0 * (r.length_mm * 1e-3) * eps_eff.sqrt())) * 1e-9;
    let detuning_ghz = f01_ghz - f_resonator_ghz;
    let abs_delta_ghz = detuning_ghz.abs().max(0.05);

    // 4. Capacitive coupling g (MHz) and dispersive shift chi = g^2 * alpha / (Delta * (Delta + alpha))
    let g_mhz = 28.0 * (r.coupling_cap_ff / 5.0) * (f01_ghz * f_resonator_ghz / 30.0).sqrt();
    let g_ghz = g_mhz * 1e-3;
    let alpha_ghz = anharmonicity_mhz * 1e-3;
    let dispersive_chi_mhz =
        (g_ghz * g_ghz * alpha_ghz / (detuning_ghz * (detuning_ghz + alpha_ghz).max(-100.0))) * 1e3;

    // 5. Purcell decay rate Gamma_P = kappa * (g / Delta)^2, kappa = 2*pi*f_r / Q_ext
    let kappa_hz = (2.0 * PI * f_resonator_ghz * 1e9) / r.q_external;
    let gamma_purcell = kappa_hz * (g_ghz / abs_delta_ghz).powi(2);
    let purcell_t1_us = (1.0 / gamma_purcell.max(1e-3)) * 1e6;

    // 6. Inter-qubit static ZZ crosstalk estimate from coupler capacitance
    let j_coup_mhz = 4.0 * (req.coupler_cap_ff / 4.0);
    let zz_crosstalk_khz = (2.0 * j_coup_mhz * j_coup_mhz / (ec_mhz.max(50.0))) * 1e3;

    // 7. Cryogenic electrothermal budget at mixing chamber (passive coax + active microwave dissipation)
    let p_in_w = 1e-3 * 10.0_f64.powf(c.drive_power_dbm_at_300k / 10.0);
    // Final 20 dB attenuator sits at MXC, dissipating ~99% of arriving power after upstream 40 dB
    let upstream_atten_db = (c.total_attenuation_db - 20.0).max(0.0);
    let p_active_mxc_w = p_in_w * 10.0_f64.powf(-upstream_atten_db / 10.0);
    let p_passive_per_line_uw = 0.08; // NbTi superconducting coax passive heat leak at 15 mK
    let mxc_total_heat_load_uw =
        (c.drive_lines as f64) * (p_passive_per_line_uw + p_active_mxc_w * 1e6);
    let mxc_margin_uw = c.mxc_cooling_capacity_uw - mxc_total_heat_load_uw;

    // Bose-Einstein thermal photon population at MXC
    let t_k = c.mixing_chamber_mk * 1e-3;
    let x_be = (H_PLANCK * f01_ghz * 1e9) / (K_BOLTZMANN * t_k);
    let thermal_photons_mxc = if x_be > 200.0 {
        0.0
    } else {
        1.0 / (x_be.exp() - 1.0)
    };

    let mut warnings = Vec::new();
    let transmon_regime_ok = ej_over_ec >= 30.0 && (2.5..=8.5).contains(&f01_ghz);
    if !transmon_regime_ok {
        warnings.push(format!(
            "outside transmon regime (EJ/EC={ej_over_ec:.1}, f01={f01_ghz:.2} GHz)"
        ));
    }
    if abs_delta_ghz < 0.3 {
        warnings.push("qubit-resonator detuning < 300 MHz risks dispersive breakdown".to_string());
    }
    let cryo_budget_ok = mxc_margin_uw >= 0.0 && thermal_photons_mxc < 0.05;
    if !cryo_budget_ok {
        warnings.push(format!(
            "cryo MXC budget exceeded (load={mxc_total_heat_load_uw:.2} uW vs cap={:.2} uW, n_th={thermal_photons_mxc:.3e})",
            c.mxc_cooling_capacity_uw
        ));
    }

    Ok(QpuPhysicalDesignReport {
        qubit_id: t.id.clone(),
        c_sigma_ff,
        ec_mhz,
        ej_ghz,
        ej_over_ec,
        f01_ghz,
        anharmonicity_mhz,
        f_resonator_ghz,
        detuning_ghz,
        coupling_g_mhz: g_mhz,
        dispersive_chi_mhz,
        purcell_t1_us,
        zz_crosstalk_khz,
        thermal_photons_mxc,
        mxc_total_heat_load_uw,
        mxc_margin_uw,
        transmon_regime_ok,
        cryo_budget_ok,
        signoff_passed: transmon_regime_ok && cryo_budget_ok && abs_delta_ghz >= 0.3,
        warnings,
        maxwell_cap_matrix_ff: em_3d.maxwell_cap_matrix_ff,
        em_grid_dims: em_3d.grid_dims,
        em_solver_iterations: em_3d.pcg_iterations,
        em_solver_residual: em_3d.max_rel_residual,
    })
}

/// Builds a parametric integer-nanometer superconducting QPU layout cell
/// (ground-plane pocket, transmon capacitor pads, Josephson junction bridge,
/// folded CPW readout resonator, coupler pad, and labels) compatible with `ep-chip` GDSII.
pub fn build_qpu_layout(
    req: &QpuPhysicalDesignRequest,
) -> Result<ep_chip::layout::LayoutLibrary, String> {
    use ep_chip::layout::{LayoutCell, LayoutLibrary, Sky130Layer};

    let t = &req.transmon;
    let r = &req.resonator;
    if t.pad_w_um <= 0.0 || t.pad_h_um <= 0.0 || t.pad_gap_um <= 0.0 {
        return Err("transmon geometry (padWUm, padHUm, padGapUm) must be > 0".to_string());
    }
    if r.length_mm <= 0.0 || req.coupler_cap_ff <= 0.0 {
        return Err("resonator lengthMm and couplerCapFf must be > 0".to_string());
    }

    let pad_w_nm = (t.pad_w_um * 1000.0).round() as i32;
    let pad_h_nm = (t.pad_h_um * 1000.0).round() as i32;
    let gap_nm = (t.pad_gap_um * 1000.0).round() as i32;
    let pocket_margin_nm = 120_000_i32; // matches 120 um pocket in run_qpu_physical_design

    let sanitized_id: String =
        t.id.chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
            .collect();
    let cell_name = if sanitized_id.is_empty() {
        "QPU_Q0".to_string()
    } else {
        format!("QPU_{sanitized_id}")
    };

    let mut cell = LayoutCell::new(&cell_name);

    // 1. Ground-plane pocket keepout boundary (Nwell layer)
    let half_w = pad_w_nm / 2;
    let half_gap = gap_nm / 2;
    let pocket_x0 = -half_w - pocket_margin_nm;
    let pocket_x1 = half_w + pocket_margin_nm;
    let pocket_y0 = -(half_gap + pad_h_nm + pocket_margin_nm);
    let pocket_y1 = half_gap + pad_h_nm + pocket_margin_nm;
    cell.add_rect(
        Sky130Layer::Nwell,
        pocket_x0,
        pocket_y0,
        pocket_x1,
        pocket_y1,
    );

    // 2. Transmon capacitor Pad A (bottom) and Pad B (top) on Met1
    cell.add_rect(
        Sky130Layer::Met1,
        -half_w,
        -(half_gap + pad_h_nm),
        half_w,
        -half_gap,
    );
    cell.add_rect(
        Sky130Layer::Met1,
        -half_w,
        half_gap,
        half_w,
        half_gap + pad_h_nm,
    );

    // 3. Josephson junction bridge spanning the pad gap (Poly layer, 2 um wide)
    let jj_half_w = 1_000_i32;
    cell.add_rect(
        Sky130Layer::Poly,
        -jj_half_w,
        -half_gap,
        jj_half_w,
        half_gap,
    );

    // 4. Folded CPW readout resonator (Met2) to the right of the pocket
    let cpw_x0 = pocket_x1 + 40_000;
    let seg_len_nm = 400_000_i32; // 400 um horizontal meander legs
    let trace_w_nm = 20_000_i32; // 20 um CPW center conductor
    let pitch_nm = 60_000_i32;
    let total_len_nm = (r.length_mm * 1_000_000.0).round() as i64;
    let n_legs = ((total_len_nm / i64::from(seg_len_nm)).max(2) as i32).min(40);
    for leg in 0..n_legs {
        let y0 = pocket_y0 + leg * pitch_nm;
        cell.add_rect(
            Sky130Layer::Met2,
            cpw_x0,
            y0,
            cpw_x0 + seg_len_nm,
            y0 + trace_w_nm,
        );
        if leg + 1 < n_legs {
            let turn_x = if leg % 2 == 0 {
                cpw_x0 + seg_len_nm - trace_w_nm
            } else {
                cpw_x0
            };
            cell.add_rect(
                Sky130Layer::Met2,
                turn_x,
                y0,
                turn_x + trace_w_nm,
                y0 + pitch_nm + trace_w_nm,
            );
        }
    }

    // 5. Capacitive coupler pad (Met3) to the left of the pocket
    let coupler_h_nm = ((req.coupler_cap_ff * 25_000.0).round() as i32).clamp(40_000, 300_000);
    cell.add_rect(
        Sky130Layer::Met3,
        pocket_x0 - 60_000,
        -coupler_h_nm / 2,
        pocket_x0 - 20_000,
        coupler_h_nm / 2,
    );

    // 6. Canonical layout labels
    cell.add_label(Sky130Layer::Met1Label, 0, half_gap + pad_h_nm / 2, &t.id);
    cell.add_label(Sky130Layer::Met1Label, 0, 0, "JJ_BRIDGE");
    cell.add_label(
        Sky130Layer::Met1Label,
        cpw_x0 + seg_len_nm / 2,
        pocket_y0 + trace_w_nm / 2,
        "CPW_RES",
    );
    cell.add_label(Sky130Layer::Met1Label, pocket_x0 - 40_000, 0, "COUPLER");

    let mut lib = LayoutLibrary::new("EP_QPU_LIB");
    lib.add_cell(cell);
    Ok(lib)
}

/// Exports a physical QPU design directly to a binary GDSII stream verified by `ep-chip`.
pub fn export_qpu_gdsii(req: &QpuPhysicalDesignRequest) -> Result<Vec<u8>, String> {
    let lib = build_qpu_layout(req)?;
    Ok(ep_chip::gdsii::write_gdsii(&lib))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rabi_x_hamiltonian_flips_qubit_at_pi_time() {
        // H = 0.5 * Omega * X with Omega = 0.05 GHz -> T_pi = 1 / (2 * 0.05) = 10 ns
        let rep = run_arbitrary_hamiltonian(&ArbitraryHamiltonianRequest {
            n_qubits: 1,
            terms: vec![PauliTermSpec {
                coeff_ghz: 0.025,
                pauli: "X".into(),
            }],
            initial_basis_state: 0,
            duration_ns: 10.0,
            steps: 400,
        })
        .expect("1-qubit X Rabi evolution");

        assert!((rep.norm_final - 1.0).abs() < 1e-6);
        assert!(
            rep.probabilities[1] > 0.999,
            "P(|1>)={}",
            rep.probabilities[1]
        );
        assert!(rep.z_expectations[0] < -0.99);
    }

    #[test]
    fn physical_transmon_qpu_extracts_em_and_cryo_budget() {
        let rep = run_qpu_physical_design(&QpuPhysicalDesignRequest {
            transmon: TransmonLayoutSpec {
                id: "Q0".into(),
                pad_w_um: 460.0,
                pad_h_um: 190.0,
                pad_gap_um: 40.0,
                jj_ic_na: 30.0,
                substrate_er: 11.7,
            },
            resonator: CpwResonatorSpec {
                length_mm: 4.2,
                z0_ohm: 50.0,
                coupling_cap_ff: 5.5,
                q_external: 9000.0,
            },
            coupler_cap_ff: 4.0,
            cryo: CryoBudgetSpec {
                drive_lines: 16,
                drive_power_dbm_at_300k: -10.0,
                total_attenuation_db: 60.0,
                mixing_chamber_mk: 15.0,
                mxc_cooling_capacity_uw: 20.0,
            },
        })
        .expect("physical QPU design");

        assert!(rep.signoff_passed, "warnings: {:?}", rep.warnings);
        assert!(rep.f01_ghz > 3.5 && rep.f01_ghz < 7.0);
        assert!(rep.ej_over_ec > 30.0);
        assert!(rep.purcell_t1_us > 10.0);
        assert!(rep.cryo_budget_ok);
    }

    #[test]
    fn qpu_gdsii_export_roundtrips_with_expected_geometry() {
        let req = QpuPhysicalDesignRequest {
            transmon: TransmonLayoutSpec {
                id: "Q0".into(),
                pad_w_um: 460.0,
                pad_h_um: 190.0,
                pad_gap_um: 40.0,
                jj_ic_na: 30.0,
                substrate_er: 11.7,
            },
            resonator: CpwResonatorSpec {
                length_mm: 4.2,
                z0_ohm: 50.0,
                coupling_cap_ff: 5.5,
                q_external: 9000.0,
            },
            coupler_cap_ff: 4.0,
            cryo: CryoBudgetSpec {
                drive_lines: 16,
                drive_power_dbm_at_300k: -10.0,
                total_attenuation_db: 60.0,
                mixing_chamber_mk: 15.0,
                mxc_cooling_capacity_uw: 20.0,
            },
        };

        let bytes = export_qpu_gdsii(&req).expect("export_qpu_gdsii");
        assert!(bytes.len() > 128, "GDSII stream too small: {}", bytes.len());

        let decoded = ep_chip::gdsii::read_gdsii(&bytes).expect("read_gdsii roundtrip");
        let cell = decoded.cell("QPU_Q0").expect("QPU_Q0 cell present");
        assert!(
            cell.rects.len() >= 10,
            "expected pads + pocket + JJ + coupler + CPW meander"
        );
        assert_eq!(cell.labels.len(), 4);

        let bbox = cell.bounding_box().expect("non-empty bounding box");
        assert!(
            bbox.width() > 1_000_000,
            "width should exceed 1 mm, got {}",
            bbox.width()
        );
        assert!(
            bbox.height() > 600_000,
            "height should exceed 600 um, got {}",
            bbox.height()
        );

        let drc = ep_chip::layout::run_drc(cell);
        assert!(drc.clean, "QPU GDSII DRC violations: {:?}", drc.violations);
    }
}
