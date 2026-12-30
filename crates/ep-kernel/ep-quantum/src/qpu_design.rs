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
// ============================================================================
// Section 6.1.2 — QPU Layout Parasitics -> ep-em 3D/CPW Extraction ->
// Predicted Logical Error Rate, Cryostat Survival %, & PhysicsBuildSuccessReport
// ============================================================================

/// 2D sparse Laplace-Poisson CPW readout resonator extraction report (`ep-em`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QpuResonatorEmReport {
    pub z0_ohm: f64,
    pub eps_eff: f64,
    pub velocity_m_per_s: f64,
    pub f_resonator_ghz: f64,
    pub cap_pf_per_m: f64,
    pub ind_nh_per_m: f64,
    pub grid_dims: [usize; 2],
    pub pcg_iterations: usize,
    pub max_rel_residual: f64,
}

/// Extract CPW readout resonator `Z0`, `eps_eff`, phase velocity, and quarter-wave frequency
/// directly from `ep-em`'s 2D sparse Laplace-Poisson transmission-line field solver.
pub fn extract_qpu_cpw_resonator_em(
    resonator: &CpwResonatorSpec,
    substrate_er: f64,
    center_width_um: f64,
    gap_um: f64,
) -> Result<QpuResonatorEmReport, String> {
    if ![resonator.length_mm, substrate_er, center_width_um, gap_um]
        .iter()
        .all(|v| v.is_finite() && *v > 0.0)
        || substrate_er < 1.0
    {
        return Err(
            "CPW resonator EM extraction requires finite positive lengthMm, centerWidthUm, gapUm, and substrateEr >= 1.0"
                .into(),
        );
    }

    let em = ep_em::extract_transmission_line_2d(&ep_em::TransmissionLineRequest {
        kind: ep_em::CrossSectionKind::CoplanarWaveguide,
        trace_width_mm: center_width_um * 1e-3,
        copper_thickness_mm: 0.0002, // 200 nm superconducting Al/Nb film
        substrate_height_mm: 0.35,   // 350 um Si wafer
        upper_height_mm: 0.35,
        spacing_mm: gap_um * 1e-3,
        substrate_er,
        tan_delta: 1.0e-5, // low-loss cryogenic silicon
        length_mm: resonator.length_mm,
        freq_ghz: 6.5,
        grid_nx: 49,
        grid_ny: 33,
    })?;

    let f_resonator_ghz = (em.velocity_m_per_s / (4.0 * (resonator.length_mm * 1e-3))) * 1e-9;
    Ok(QpuResonatorEmReport {
        z0_ohm: em.z0_ohm,
        eps_eff: em.eps_eff,
        velocity_m_per_s: em.velocity_m_per_s,
        f_resonator_ghz,
        cap_pf_per_m: em.cap_matrix_pf_per_m[0][0],
        ind_nh_per_m: em.ind_matrix_nh_per_m[0][0],
        grid_dims: em.grid_dims,
        pcg_iterations: em.total_pcg_iterations,
        max_rel_residual: em.max_rel_residual,
    })
}

/// Request for end-to-end QPU layout parasitic extraction -> QEC logical error rate +
/// cryostat survival % -> unified `ep_core::PhysicsBuildSuccessReport`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QpuBuildSuccessRequest {
    pub qpu: QpuPhysicalDesignRequest,
    /// CPW resonator center conductor width in micrometers (default `24.0`).
    #[serde(default = "default_cpw_center_um")]
    pub cpw_center_width_um: f64,
    /// CPW resonator center-to-ground gap in micrometers (default `20.0`).
    #[serde(default = "default_cpw_gap_um")]
    pub cpw_gap_um: f64,
    /// Intrinsic material-limited qubit `T1` in microseconds (default `100.0`).
    #[serde(default = "default_intrinsic_t1_us")]
    pub intrinsic_t1_us: f64,
    /// Intrinsic dephasing-limited `T2` in microseconds (default `120.0`).
    #[serde(default = "default_intrinsic_t2_us")]
    pub intrinsic_t2_us: f64,
    /// 2-qubit gate duration in nanoseconds (default `40.0`).
    #[serde(default = "default_gate_2q_ns")]
    pub gate_2q_ns: f64,
    /// QEC code family & odd distance (default `RotatedSurface`, `d = 3`).
    #[serde(default = "default_qec_family")]
    pub code_family: crate::qec_dem::QecCodeFamily,
    #[serde(default = "default_qec_distance")]
    pub qec_distance: usize,
    #[serde(default = "default_qec_rounds")]
    pub qec_rounds: usize,
    #[serde(default = "default_dem_shots")]
    pub dem_shots_per_trial: usize,
    /// Target maximum logical error rate per QEC cycle for trial pass (default `0.02`).
    #[serde(default = "default_target_ler")]
    pub target_logical_error_per_cycle: f64,
    /// Fabrication & cryogenic Monte Carlo trial count (default `24`, clamped `4..=128`).
    #[serde(default = "default_mc_trials")]
    pub monte_carlo_trials: usize,
    /// 1-sigma lithography pad dimension tolerance in % (default `2.0`).
    #[serde(default = "default_pad_tol_pct")]
    pub pad_litho_sigma_pct: f64,
    /// 1-sigma AlOx Josephson junction `I_c` tolerance in % (default `3.5`).
    #[serde(default = "default_jj_tol_pct")]
    pub jj_ic_sigma_pct: f64,
    /// 1-sigma MXC cryogenic heat-load / thermalization ripple in % (default `8.0`).
    #[serde(default = "default_cryo_tol_pct")]
    pub cryo_load_sigma_pct: f64,
    /// Optional residual coupler ZZ crosstalk override in kHz (if `None`, derived from `coupler_cap_ff`).
    #[serde(default)]
    pub coupler_zz_override_khz: Option<f64>,
    #[serde(default = "default_qpu_seed")]
    pub seed: u32,
}

fn default_cpw_center_um() -> f64 {
    24.0
}
fn default_cpw_gap_um() -> f64 {
    20.0
}
fn default_intrinsic_t1_us() -> f64 {
    100.0
}
fn default_intrinsic_t2_us() -> f64 {
    120.0
}
fn default_gate_2q_ns() -> f64 {
    40.0
}
fn default_qec_family() -> crate::qec_dem::QecCodeFamily {
    crate::qec_dem::QecCodeFamily::RotatedSurface
}
fn default_qec_distance() -> usize {
    3
}
fn default_qec_rounds() -> usize {
    3
}
fn default_dem_shots() -> usize {
    600
}
fn default_target_ler() -> f64 {
    0.02
}
fn default_mc_trials() -> usize {
    24
}
fn default_pad_tol_pct() -> f64 {
    2.0
}
fn default_jj_tol_pct() -> f64 {
    3.5
}
fn default_cryo_tol_pct() -> f64 {
    8.0
}
fn default_qpu_seed() -> u32 {
    0x6120_2026
}

/// Complete QPU physical parasitic + EM + Cryo + QEC yield signoff report linked to
/// `ep_core::PhysicsBuildSuccessReport`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QpuBuildSuccessReport {
    pub qubit_id: String,
    pub nominal_design: QpuPhysicalDesignReport,
    pub resonator_em_2d: QpuResonatorEmReport,
    /// 3D `ep-em` finite-difference capacitance sensitivity `dC_diff / d(pad_w_um)` (fF/um).
    pub em_cap_width_sensitivity_ff_per_um: f64,
    /// Nominal physical error per 2Q gate derived from extracted Purcell T1, thermal photons, and ZZ.
    pub nominal_physical_error_rate: f64,
    /// Nominal circuit-level DEM predicted logical error rate per QEC cycle.
    pub predicted_logical_error_per_cycle: f64,
    /// Mean predicted logical error rate per cycle across all Monte Carlo trials.
    pub mean_logical_error_per_cycle: f64,
    /// Worst-case predicted logical error rate per cycle across Monte Carlo trials.
    pub worst_logical_error_per_cycle: f64,
    /// Fraction of trials whose mixing-chamber heat load and thermal photon occupancy stay within budget (%).
    pub cryostat_survival_pct: f64,
    /// Fraction of trials whose DEM logical error rate meets `target_logical_error_per_cycle` (%).
    pub qec_threshold_survival_pct: f64,
    /// Unified `ep-core` multi-domain yield report (contains `physics_build_success: PhysicsBuildSuccessReport`).
    pub yield_report: ep_core::YieldReport,
    /// Direct top-level copy of the `LabScope::Quantum` `PhysicsBuildSuccessReport`.
    pub physics_build_success: ep_core::PhysicsBuildSuccessReport,
}

fn box_muller(rng: &mut crate::lindblad::Mulberry32) -> f64 {
    let u1 = rng.next_f64().clamp(1e-12, 1.0);
    let u2 = rng.next_f64();
    (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
}

/// Connect QPU layout parasitics directly to `ep-em` 3D transmon & 2D CPW resonator extraction,
/// propagate coherence/crosstalk/cryostat loads into circuit-level DEM QEC simulation, and emit a
/// unified `ep_core::PhysicsBuildSuccessReport` (`LabScope::Quantum`) with logical error rate and
/// cryostat survival %.
pub fn evaluate_qpu_build_success(
    req: &QpuBuildSuccessRequest,
) -> Result<QpuBuildSuccessReport, String> {
    if ![
        req.intrinsic_t1_us,
        req.intrinsic_t2_us,
        req.gate_2q_ns,
        req.target_logical_error_per_cycle,
        req.pad_litho_sigma_pct,
        req.jj_ic_sigma_pct,
        req.cryo_load_sigma_pct,
    ]
    .iter()
    .all(|v| v.is_finite())
        || req.intrinsic_t1_us <= 0.0
        || req.intrinsic_t2_us <= 0.0
        || req.gate_2q_ns <= 0.0
        || !(0.0..=1.0).contains(&req.target_logical_error_per_cycle)
        || req.pad_litho_sigma_pct < 0.0
        || req.jj_ic_sigma_pct < 0.0
        || req.cryo_load_sigma_pct < 0.0
    {
        return Err("invalid QpuBuildSuccessRequest physical or tolerance parameters".into());
    }

    let n_trials = req.monte_carlo_trials.clamp(4, 128);
    let nominal_design = run_qpu_physical_design(&req.qpu)?;
    let resonator_em_2d = extract_qpu_cpw_resonator_em(
        &req.qpu.resonator,
        req.qpu.transmon.substrate_er,
        req.cpw_center_width_um,
        req.cpw_gap_um,
    )?;

    // Compute real 3D ep-em capacitance sensitivity dC_diff / d(pad_w_um) via +5% width perturbation
    let dw_um = (0.05 * req.qpu.transmon.pad_w_um).max(5.0);
    let em_3d_pert = ep_em::extract_transmon_3d_capacitance(&ep_em::Transmon3DEmRequest {
        pad_w_um: req.qpu.transmon.pad_w_um + dw_um,
        pad_h_um: req.qpu.transmon.pad_h_um,
        pad_gap_um: req.qpu.transmon.pad_gap_um,
        substrate_er: req.qpu.transmon.substrate_er,
        pocket_margin_um: 120.0,
        substrate_thickness_um: 350.0,
        air_height_um: 350.0,
        grid_nxy: 23,
        grid_nz: 13,
    })?;
    let c_pad_nom = nominal_design.c_sigma_ff
        - 2.0
        - req.qpu.resonator.coupling_cap_ff
        - req.qpu.coupler_cap_ff;
    let dc_dw = (em_3d_pert.c_diff_ff - c_pad_nom) / dw_um;

    // Reference Al Tc and sealed cryo thresholds from ep-thermal
    let cryo_spec = ep_thermal::cryo::verified_cryostat()
        .map_err(|e| format!("failed to load verified cryostat vault: {e}"))?;

    let eval_single_point = |pad_w_um: f64,
                             jj_ic_na: f64,
                             cryo_scale: f64,
                             trial_seed: u32|
     -> Result<(f64, f64, f64, f64, bool, bool), String> {
        let c_pad_ff = (c_pad_nom + dc_dw * (pad_w_um - req.qpu.transmon.pad_w_um)).max(15.0);
        let c_sigma_ff =
            (c_pad_ff + 2.0 + req.qpu.resonator.coupling_cap_ff + req.qpu.coupler_cap_ff).max(10.0);
        let ec_j = (E_CHARGE * E_CHARGE) / (2.0 * c_sigma_ff * 1e-15);
        let ec_mhz = (ec_j / H_PLANCK) * 1e-6;
        let ej_j = PHI0_OVER_2PI * (jj_ic_na.max(1.0) * 1e-9);
        let ej_ghz = (ej_j / H_PLANCK) * 1e-9;
        let ec_ghz = ec_mhz * 1e-3;
        let f01_ghz = ((8.0 * ej_ghz * ec_ghz).sqrt() - ec_ghz).max(0.5);
        let ej_over_ec = (ej_ghz * 1e3) / ec_mhz.max(1e-6);

        let f_res_ghz = resonator_em_2d.f_resonator_ghz;
        let detuning_ghz = f01_ghz - f_res_ghz;
        let abs_delta = detuning_ghz.abs().max(0.02);
        let g_mhz =
            28.0 * (req.qpu.resonator.coupling_cap_ff / 5.0) * (f01_ghz * f_res_ghz / 30.0).sqrt();
        let g_ghz = g_mhz * 1e-3;
        let kappa_hz = (2.0 * PI * f_res_ghz * 1e9) / req.qpu.resonator.q_external;
        let gamma_purcell = kappa_hz * (g_ghz / abs_delta).powi(2);
        let purcell_t1_us = (1.0 / gamma_purcell.max(1e-3)) * 1e6;

        // Cryostat thermal load & mixing-chamber temperature elevation under load ripple
        let heat_load_uw = nominal_design.mxc_total_heat_load_uw * cryo_scale.max(0.1);
        let cap_uw = req.qpu.cryo.mxc_cooling_capacity_uw;
        let mxc_overload_uw = (heat_load_uw - cap_uw).max(0.0);
        // When overloaded, mixing chamber warms proportionally to excess heat above budget
        let t_mxc_k = (req.qpu.cryo.mixing_chamber_mk * 1e-3)
            * (1.0 + 40.0 * (mxc_overload_uw / cap_uw.max(1e-6)));
        let x_be = (H_PLANCK * f01_ghz * 1e9) / (K_BOLTZMANN * t_mxc_k.max(1e-4));
        let n_th = if x_be > 200.0 {
            0.0
        } else {
            1.0 / (x_be.exp() - 1.0)
        };
        let cryo_ok = mxc_overload_uw <= 0.0
            && n_th < 0.05
            && !cryo_spec.is_quench(heat_load_uw * 1e-6)
            && !cryo_spec.superconducting_collapsed(t_mxc_k);

        // Effective coherence times combining intrinsic T1/T2, EM Purcell limit, thermal photons, and cryo collapse
        let t1_base_us = 1.0 / (1.0 / req.intrinsic_t1_us + 1.0 / purcell_t1_us.max(1e-3));
        let t2_base_us = req.intrinsic_t2_us.min(2.0 * t1_base_us);
        let (t1_eff_us, t2_eff_us) = ep_thermal::cryo::collapsed_coherence_times(
            t1_base_us / (1.0 + 2.0 * n_th),
            t2_base_us / (1.0 + 4.0 * n_th),
            t_mxc_k,
            cryo_spec.al_transition_k,
        );

        let zz_khz = req
            .coupler_zz_override_khz
            .unwrap_or(nominal_design.zz_crosstalk_khz)
            .abs();
        let tg_us = req.gate_2q_ns * 1e-3;
        let p_decohere =
            (1.0 - (-tg_us * (0.5 / t1_eff_us + 1.0 / t2_eff_us)).exp()).clamp(0.0, 0.5);
        // Coherent ZZ crosstalk phase infidelity (2*pi*ZZ*tg)^2 / 4
        let zz_phase = 2.0 * PI * (zz_khz * 1e-6) * req.gate_2q_ns;
        let p_zz = (0.25 * zz_phase * zz_phase).clamp(0.0, 0.25);
        // Dispersive breakdown / non-transmon penalty if |Delta| < 0.3 GHz or EJ/EC < 30
        let regime_penalty = if abs_delta < 0.3 || ej_over_ec < 30.0 {
            0.06
        } else {
            0.0
        };
        let p_phys = (p_decohere + p_zz + regime_penalty).clamp(1e-6, 0.45);
        let p_leak = ((1.0 / ec_mhz.abs().max(50.0)) * 0.15 + 0.05 * n_th).clamp(1e-5, 0.15);
        let p_meas =
            (0.008 + 0.5 * n_th + if abs_delta < 0.3 { 0.12 } else { 0.0 }).clamp(1e-4, 0.45);

        let dem_cfg = crate::qec_dem::DemCircuitConfig {
            code_family: req.code_family,
            distance: req.qec_distance,
            rounds: req.qec_rounds,
            shots: req.dem_shots_per_trial.clamp(100, 10_000),
            decoder: crate::qec_dem::DemDecoderKind::ErasureAwareMatching,
            seed: trial_seed,
            p_x: (p_phys / 3.0).clamp(0.0, 0.5),
            p_y: (p_phys / 3.0).clamp(0.0, 0.5),
            p_z: (p_phys / 3.0 + p_zz).clamp(0.0, 0.5),
            p_leakage: p_leak,
            p_seepage: 0.25,
            p_erasure: 0.0,
            p_meas,
        };
        let dem = crate::qec_dem::simulate_dem_circuit_level(&dem_cfg)?;
        let qec_ok = dem.logical_error_per_cycle <= req.target_logical_error_per_cycle
            && abs_delta >= 0.3
            && ej_over_ec >= 30.0;

        Ok((
            p_phys,
            dem.logical_error_per_cycle,
            mxc_overload_uw,
            n_th,
            cryo_ok,
            qec_ok,
        ))
    };

    let (nom_p_phys, nom_ler, _, _, _, _) = eval_single_point(
        req.qpu.transmon.pad_w_um,
        req.qpu.transmon.jj_ic_na,
        1.0,
        req.seed,
    )?;

    let mut rng = crate::lindblad::Mulberry32::new(req.seed ^ 0xA5A5_5A5A);
    let mut records = Vec::with_capacity(n_trials);
    let mut ler_sum = 0.0;
    let mut ler_worst = 0.0_f64;
    let mut cryo_pass = 0usize;
    let mut qec_pass = 0usize;

    let required_domains = [
        ep_core::FailureDomain::QuantumQecLogicalThreshold,
        ep_core::FailureDomain::CryoQuench,
    ];

    for idx in 0..n_trials {
        let z_pad = box_muller(&mut rng);
        let z_jj = box_muller(&mut rng);
        let z_cryo = box_muller(&mut rng);
        let pad_w =
            req.qpu.transmon.pad_w_um * (1.0 + (req.pad_litho_sigma_pct * 0.01) * z_pad).max(0.5);
        let jj_ic =
            req.qpu.transmon.jj_ic_na * (1.0 + (req.jj_ic_sigma_pct * 0.01) * z_jj).max(0.3);
        let cryo_scale = (1.0 + (req.cryo_load_sigma_pct * 0.01) * z_cryo).max(0.2);

        let (_, ler, mxc_overload_uw, n_th, cryo_ok, qec_ok) = eval_single_point(
            pad_w,
            jj_ic,
            cryo_scale,
            req.seed.wrapping_add((idx as u32).wrapping_mul(104_729)),
        )?;
        ler_sum += ler;
        ler_worst = ler_worst.max(ler);
        if cryo_ok {
            cryo_pass += 1;
        }
        if qec_ok {
            qec_pass += 1;
        }

        let mut flags = Vec::new();
        if !cryo_ok {
            let shortfall = if mxc_overload_uw > 0.0 {
                mxc_overload_uw
            } else {
                (n_th - 0.05).max(0.001)
            };
            flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::CryoQuench,
                component_id: format!("{}_MXC", req.qpu.transmon.id),
                node_id: "mxc_15mk_stage".to_string(),
                corner: format!("mc_trial_{idx}"),
                margin_shortfall: shortfall,
                unit: if mxc_overload_uw > 0.0 {
                    "uW".to_string()
                } else {
                    "photons".to_string()
                },
            });
        }
        if !qec_ok {
            flags.push(ep_core::TrialFailureFlag {
                domain: ep_core::FailureDomain::QuantumQecLogicalThreshold,
                component_id: req.qpu.transmon.id.clone(),
                node_id: "qec_logical_patch".to_string(),
                corner: format!("mc_trial_{idx}"),
                margin_shortfall: (ler - req.target_logical_error_per_cycle).max(1e-6),
                unit: "ler_per_cycle".to_string(),
            });
        }

        records.push(ep_core::TrialDomainRecord {
            trial_index: idx,
            flags,
            evaluated_domains: required_domains.to_vec(),
        });
    }

    let envelope = ep_core::TestedEnvelope {
        pdk: format!(
            "Al/AlOx-Si(er={:.1})_QEC-d{}",
            req.qpu.transmon.substrate_er, req.qec_distance
        ),
        corners: vec![
            format!("pad_sigma_{:.1}pct", req.pad_litho_sigma_pct),
            format!("jj_ic_sigma_{:.1}pct", req.jj_ic_sigma_pct),
            format!("cryo_sigma_{:.1}pct", req.cryo_load_sigma_pct),
        ],
        temp_min_c: -273.15 + req.qpu.cryo.mixing_chamber_mk * 1e-3,
        temp_max_c: -273.15 + req.qpu.cryo.mixing_chamber_mk * 1e-3,
        vdd_nominal_v: 0.0,
        supply_ripple_pct: req.cryo_load_sigma_pct,
        seed: u64::from(req.seed),
    };

    let yield_report = ep_core::aggregate_yield_report_for_lab(
        n_trials,
        &records,
        &required_domains,
        &[],
        envelope,
        ep_core::LabScope::Quantum,
    )?;
    let physics_build_success = yield_report.physics_build_success.clone();

    Ok(QpuBuildSuccessReport {
        qubit_id: req.qpu.transmon.id.clone(),
        nominal_design,
        resonator_em_2d,
        em_cap_width_sensitivity_ff_per_um: dc_dw,
        nominal_physical_error_rate: nom_p_phys,
        predicted_logical_error_per_cycle: nom_ler,
        mean_logical_error_per_cycle: ler_sum / (n_trials as f64),
        worst_logical_error_per_cycle: ler_worst,
        cryostat_survival_pct: (cryo_pass as f64) * 100.0 / (n_trials as f64),
        qec_threshold_survival_pct: (qec_pass as f64) * 100.0 / (n_trials as f64),
        yield_report,
        physics_build_success,
    })
}

// ============================================================================
// TODO V3-069 — 11-Element Parametric Multi-Qubit QPU Chip Layout,
// GDSII v6.0 + Superconducting DRC, EPR & LOM 3D EM Quantization & Box Modes
// ============================================================================

/// All 11 supported parametric superconducting QPU chip physical element types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QpuElementKind {
    PocketTransmon,
    Crossmon,
    ConcentricTransmon,
    Fluxonium,
    TunableCoupler,
    CpwReadoutResonator,
    PurcellFilter,
    Airbridge,
    FluxBiasLine,
    WirebondLaunchpad,
    FlipChipBumpArray,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QpuElementSpec {
    pub id: String,
    pub kind: QpuElementKind,
    pub x_um: f64,
    pub y_um: f64,
    pub width_um: f64,
    pub height_um: f64,
    pub gap_um: f64,
    pub length_mm: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuperconductingDrcRules {
    pub min_gap_um: f64,
    pub min_trace_width_um: f64,
    pub min_jj_bridge_clearance_um: f64,
    pub max_airbridge_span_um: f64,
    pub min_launchpad_pitch_um: f64,
}

impl Default for SuperconductingDrcRules {
    fn default() -> Self {
        Self {
            min_gap_um: 4.0,
            min_trace_width_um: 2.0,
            min_jj_bridge_clearance_um: 2.0,
            max_airbridge_span_um: 120.0,
            min_launchpad_pitch_um: 350.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiQubitChipSpec {
    pub chip_name: String,
    pub die_width_mm: f64,
    pub die_height_mm: f64,
    pub elements: Vec<QpuElementSpec>,
    #[serde(default)]
    pub drc_rules: SuperconductingDrcRules,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuperconductingDrcReport {
    pub clean: bool,
    pub error_count: usize,
    pub violations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MultiQubitChipLayout {
    pub chip_name: String,
    pub element_count: usize,
    pub element_kinds_present: Vec<QpuElementKind>,
    pub drc: SuperconductingDrcReport,
    pub gdsii_bytes: Vec<u8>,
}

/// Run superconducting-specific geometric DRC checks alongside `ep_chip::layout::run_drc`.
pub fn run_superconducting_drc(
    spec: &MultiQubitChipSpec,
    top_cell: &ep_chip::layout::LayoutCell,
) -> SuperconductingDrcReport {
    let mut violations = Vec::new();
    let rules = &spec.drc_rules;
    let base_drc = ep_chip::layout::run_drc(top_cell);
    for v in base_drc.violations {
        violations.push(format!("base_drc:{}:{}", v.rule, v.detail));
    }

    let mut pads: Vec<(f64, f64, &str)> = Vec::new();
    for el in &spec.elements {
        if el.width_um < rules.min_trace_width_um || el.height_um < rules.min_trace_width_um {
            violations.push(format!(
                "{}: width/height ({:.1}, {:.1} um) < min_trace_width ({:.1} um)",
                el.id, el.width_um, el.height_um, rules.min_trace_width_um
            ));
        }
        if el.gap_um < rules.min_gap_um {
            violations.push(format!(
                "{}: gap ({:.1} um) < min_gap ({:.1} um)",
                el.id, el.gap_um, rules.min_gap_um
            ));
        }
        match el.kind {
            QpuElementKind::PocketTransmon
            | QpuElementKind::Crossmon
            | QpuElementKind::ConcentricTransmon
            | QpuElementKind::Fluxonium => {
                if el.gap_um < rules.min_jj_bridge_clearance_um {
                    violations.push(format!(
                        "{}: JJ bridge clearance ({:.1} um) < min ({:.1} um)",
                        el.id, el.gap_um, rules.min_jj_bridge_clearance_um
                    ));
                }
            }
            QpuElementKind::Airbridge => {
                if el.width_um > rules.max_airbridge_span_um {
                    violations.push(format!(
                        "{}: airbridge span ({:.1} um) > max ({:.1} um)",
                        el.id, el.width_um, rules.max_airbridge_span_um
                    ));
                }
            }
            QpuElementKind::WirebondLaunchpad => pads.push((el.x_um, el.y_um, &el.id)),
            _ => {}
        }
    }
    for i in 0..pads.len() {
        for j in (i + 1)..pads.len() {
            let dist = (pads[i].0 - pads[j].0).hypot(pads[i].1 - pads[j].1);
            if dist < rules.min_launchpad_pitch_um {
                violations.push(format!(
                    "launchpad pitch ({}, {}): {:.1} um < {:.1} um",
                    pads[i].2, pads[j].2, dist, rules.min_launchpad_pitch_um
                ));
            }
        }
    }
    SuperconductingDrcReport {
        clean: violations.is_empty(),
        error_count: violations.len(),
        violations,
    }
}

/// Generate a hierarchical multi-qubit superconducting chip layout containing any combination
/// of all 11 element kinds, exporting binary GDSII v6.0 (`SREF` + `AREF`) and DRC signoff.
pub fn generate_multi_qubit_chip_layout(
    spec: &MultiQubitChipSpec,
) -> Result<MultiQubitChipLayout, String> {
    use ep_chip::layout::{ArrayRef, CellRef, LayoutCell, LayoutLibrary, Sky130Layer};
    if spec.die_width_mm <= 0.0 || spec.die_height_mm <= 0.0 || spec.elements.is_empty() {
        return Err("MultiQubitChipSpec requires positive die size and >=1 element".into());
    }

    let mut lib = LayoutLibrary::new("EP_MULTI_QUBIT_QPU");
    let mut top = LayoutCell::new(&spec.chip_name);

    // Reusable hierarchical subcells for SREF airbridges and AREF flip-chip indium bump arrays.
    let mut ab_cell = LayoutCell::new("AIRBRIDGE_CELL");
    ab_cell.add_rect(Sky130Layer::Met3, -30_000, -12_000, 30_000, 12_000);
    ab_cell.add_rect(Sky130Layer::Via2, -26_000, -10_000, -18_000, 10_000);
    ab_cell.add_rect(Sky130Layer::Via2, 18_000, -10_000, 26_000, 10_000);
    lib.add_cell(ab_cell);

    let mut bump_cell = LayoutCell::new("INDIUM_BUMP");
    bump_cell.add_rect(Sky130Layer::Met4, -12_500, -12_500, 12_500, 12_500);
    lib.add_cell(bump_cell);

    let mut kinds_present = Vec::new();
    for el in &spec.elements {
        if !kinds_present.contains(&el.kind) {
            kinds_present.push(el.kind);
        }
        let cx = (el.x_um * 1000.0).round() as i32;
        let cy = (el.y_um * 1000.0).round() as i32;
        let w = (el.width_um * 1000.0).round().max(2_000.0) as i32;
        let h = (el.height_um * 1000.0).round().max(2_000.0) as i32;
        let g = (el.gap_um * 1000.0).round().max(2_000.0) as i32;

        match el.kind {
            QpuElementKind::PocketTransmon => {
                top.add_rect(
                    Sky130Layer::Nwell,
                    cx - w / 2 - 80_000,
                    cy - h - g / 2 - 80_000,
                    cx + w / 2 + 80_000,
                    cy + h + g / 2 + 80_000,
                );
                top.add_rect(
                    Sky130Layer::Met1,
                    cx - w / 2,
                    cy - g / 2 - h,
                    cx + w / 2,
                    cy - g / 2,
                );
                top.add_rect(
                    Sky130Layer::Met1,
                    cx - w / 2,
                    cy + g / 2,
                    cx + w / 2,
                    cy + g / 2 + h,
                );
                top.add_rect(
                    Sky130Layer::Poly,
                    cx - 1_000,
                    cy - g / 2,
                    cx + 1_000,
                    cy + g / 2,
                );
            }
            QpuElementKind::Crossmon => {
                let arm = w / 2;
                let bar = (h / 5).max(16_000);
                top.add_rect(
                    Sky130Layer::Met1,
                    cx - arm,
                    cy - bar / 2,
                    cx + arm,
                    cy + bar / 2,
                );
                top.add_rect(
                    Sky130Layer::Met1,
                    cx - bar / 2,
                    cy - arm,
                    cx + bar / 2,
                    cy + arm,
                );
                top.add_rect(
                    Sky130Layer::Poly,
                    cx - 1_000,
                    cy - arm - g,
                    cx + 1_000,
                    cy - arm,
                );
            }
            QpuElementKind::ConcentricTransmon => {
                let r_out = w / 2;
                let r_in = r_out / 3;
                // Concentric inner island + outer segmented ring strips (non-overlapping).
                top.add_rect(
                    Sky130Layer::Met1,
                    cx - r_in,
                    cy - r_in,
                    cx + r_in,
                    cy + r_in,
                );
                let ring_w = (r_out / 6).max(16_000);
                top.add_rect(
                    Sky130Layer::Met1,
                    cx - r_out,
                    cy + r_out - ring_w,
                    cx + r_out,
                    cy + r_out,
                );
                top.add_rect(
                    Sky130Layer::Met1,
                    cx - r_out,
                    cy - r_out,
                    cx + r_out,
                    cy - r_out + ring_w,
                );
                top.add_rect(
                    Sky130Layer::Poly,
                    cx - 1_000,
                    cy + r_in,
                    cx + 1_000,
                    cy + r_out - ring_w,
                );
            }
            QpuElementKind::Fluxonium => {
                top.add_rect(
                    Sky130Layer::Met1,
                    cx - w / 2,
                    cy - h / 2,
                    cx - g / 2,
                    cy + h / 2,
                );
                top.add_rect(
                    Sky130Layer::Met1,
                    cx + g / 2,
                    cy - h / 2,
                    cx + w / 2,
                    cy + h / 2,
                );
                // Superinductor JJ array meander spanning gap.
                for idx in 0..6 {
                    let yy = cy - h / 3 + idx * (h / 9).max(8_000);
                    top.add_rect(Sky130Layer::Poly, cx - g / 2, yy, cx + g / 2, yy + 3_000);
                }
            }
            QpuElementKind::TunableCoupler => {
                top.add_rect(
                    Sky130Layer::Met2,
                    cx - w / 2,
                    cy - h / 2,
                    cx + w / 2,
                    cy + h / 2,
                );
                top.add_rect(
                    Sky130Layer::Poly,
                    cx - 1_500,
                    cy - h / 2 - g,
                    cx + 1_500,
                    cy - h / 2,
                );
            }
            QpuElementKind::CpwReadoutResonator | QpuElementKind::PurcellFilter => {
                let layer = if el.kind == QpuElementKind::CpwReadoutResonator {
                    Sky130Layer::Met2
                } else {
                    Sky130Layer::Met3
                };
                let seg_len = 360_000_i32;
                let pitch = h.max(48_000);
                let n_legs =
                    (((el.length_mm * 1_000_000.0) / seg_len as f64).round() as i32).clamp(2, 16);
                for leg in 0..n_legs {
                    let yy = cy + leg * pitch;
                    top.add_rect(layer, cx, yy, cx + seg_len, yy + w);
                    if leg + 1 < n_legs {
                        let tx = if leg % 2 == 0 { cx + seg_len - w } else { cx };
                        top.add_rect(layer, tx, yy, tx + w, yy + pitch + w);
                    }
                }
            }
            QpuElementKind::Airbridge => {
                top.refs.push(CellRef {
                    cell_name: "AIRBRIDGE_CELL".into(),
                    origin_x_nm: cx,
                    origin_y_nm: cy,
                    strans: 0,
                    angle_mdeg: 0,
                });
            }
            QpuElementKind::FluxBiasLine => {
                // Shorted-end Z-control inductive loop.
                top.add_rect(
                    Sky130Layer::Met4,
                    cx - w / 2,
                    cy - h / 2,
                    cx + w / 2,
                    cy + h / 2,
                );
                top.add_rect(
                    Sky130Layer::Met4,
                    cx - w / 2,
                    cy + h / 2 - w,
                    cx + w / 2 + g * 4,
                    cy + h / 2,
                );
            }
            QpuElementKind::WirebondLaunchpad => {
                top.add_rect(
                    Sky130Layer::Met5,
                    cx - w / 2,
                    cy - h / 2,
                    cx + w / 2,
                    cy + h / 2,
                );
            }
            QpuElementKind::FlipChipBumpArray => {
                top.arefs.push(ArrayRef {
                    cell_name: "INDIUM_BUMP".into(),
                    cols: 4,
                    rows: 3,
                    origin_x_nm: cx,
                    origin_y_nm: cy,
                    col_step_x_nm: g,
                    col_step_y_nm: 0,
                    row_step_x_nm: 0,
                    row_step_y_nm: g,
                    strans: 0,
                    angle_mdeg: 0,
                });
            }
        }
        top.add_label(Sky130Layer::Met1Label, cx, cy, &el.id);
    }

    let drc = run_superconducting_drc(spec, &top);
    lib.add_cell(top);
    let gdsii_bytes = ep_chip::gdsii::write_gdsii(&lib);

    Ok(MultiQubitChipLayout {
        chip_name: spec.chip_name.clone(),
        element_count: spec.elements.len(),
        element_kinds_present: kinds_present,
        drc,
        gdsii_bytes,
    })
}

/// Josephson junction branch specification for EPR circuit quantization.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EprJunctionSpec {
    pub id: String,
    pub l_j_nh: f64,
    pub node_a: usize,
    pub node_b: Option<usize>,
}

/// Multi-mode capacitive-inductive network for Energy Participation Ratio (EPR) quantization.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EprNetworkSpec {
    /// Symmetric positive-definite Maxwell capacitance matrix in fF.
    pub node_cap_matrix_ff: Vec<Vec<f64>>,
    /// Linear inductive branches `(node_a, node_b, L_nH)`.
    pub linear_inductors: Vec<(usize, Option<usize>, f64)>,
    pub junctions: Vec<EprJunctionSpec>,
    /// `(electric_participation_i, tan_delta_i)` layers for dielectric-loss `T_1`.
    pub dielectric_tan_delta: Vec<(f64, f64)>,
    pub conductor_loss_q_c: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EprQuantizationReport {
    pub mode_freqs_ghz: Vec<f64>,
    pub linear_mode_freqs_ghz: Vec<f64>,
    pub participation_matrix: Vec<Vec<f64>>,
    pub junction_sum_rules: Vec<f64>,
    pub max_sum_rule_err: f64,
    /// Full Kerr matrix `χ_{mn}` in MHz (negative for inductive softening).
    pub kerr_matrix_mhz: Vec<Vec<f64>>,
    pub anharmonicities_mhz: Vec<f64>,
    pub dispersive_chi_mhz: f64,
    pub zz_crosstalk_mhz: f64,
    pub loss_t1_us: f64,
}

fn cholesky_spd(mat: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = mat.len();
    if n == 0 || mat.iter().any(|r| r.len() != n) {
        return Err("capacitance matrix must be non-empty square".into());
    }
    let mut l = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        for j in 0..=i {
            if (mat[i][j] - mat[j][i]).abs() > 1e-6 * (1.0 + mat[i][j].abs()) {
                return Err("capacitance matrix must be symmetric".into());
            }
            let mut sum = mat[i][j];
            for k in 0..j {
                sum -= l[i][k] * l[j][k];
            }
            if i == j {
                if !sum.is_finite() || sum <= 1e-18 {
                    return Err(format!(
                        "capacitance matrix is not positive definite (pivot[{i}]={sum:.3e})"
                    ));
                }
                l[i][j] = sum.sqrt();
            } else {
                l[i][j] = sum / l[j][j];
            }
        }
    }
    Ok(l)
}

fn invert_lower_tri(l: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let n = l.len();
    let mut inv = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        inv[i][i] = 1.0 / l[i][i];
        for j in 0..i {
            let mut s = 0.0_f64;
            for k in j..i {
                s -= l[i][k] * inv[k][j];
            }
            inv[i][j] = s / l[i][i];
        }
    }
    inv
}

fn invert_spd_via_cholesky(mat: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let l = cholesky_spd(mat)?;
    let li = invert_lower_tri(&l);
    let n = mat.len();
    let mut inv = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        for j in 0..n {
            let mut s = 0.0_f64;
            for row_li in li.iter().take(n) {
                s += row_li[i] * row_li[j];
            }
            inv[i][j] = s;
        }
    }
    Ok(inv)
}

/// Energy Participation Ratio (EPR) multi-mode quantization obeying exact Foster completeness
/// `Σ_m p_{mj} = 1`, Minev Kerr matrix `χ_{mn} = -Σ_j (ħ ω_m ω_n / (4 E_{J,j})) p_{mj} p_{nj}`,
/// and dielectric + conductor loss `T_1`.
pub fn run_epr_quantization(spec: &EprNetworkSpec) -> Result<EprQuantizationReport, String> {
    if spec.junctions.is_empty() {
        return Err("EPR network requires at least one Josephson junction".into());
    }
    let n = spec.node_cap_matrix_ff.len();
    let c_si: Vec<Vec<f64>> = spec
        .node_cap_matrix_ff
        .iter()
        .map(|row| row.iter().map(|v| v * 1e-15).collect())
        .collect();
    let l_chol = cholesky_spd(&c_si)?;
    let l_inv = invert_lower_tri(&l_chol);

    // Assemble susceptance / inverse-inductance matrix K (1/H).
    let mut k_mat = vec![vec![0.0_f64; n]; n];
    let mut add_branch = |na: usize, nb: Option<usize>, ind_nh: f64| -> Result<(), String> {
        if !ind_nh.is_finite() || ind_nh <= 0.0 {
            return Err(format!(
                "inductance must be finite and > 0 nH (got {ind_nh})"
            ));
        }
        if na >= n || nb.is_some_and(|b| b >= n) {
            return Err("branch node index out of bounds".into());
        }
        let inv_l = 1.0 / (ind_nh * 1e-9);
        k_mat[na][na] += inv_l;
        if let Some(b) = nb {
            k_mat[b][b] += inv_l;
            k_mat[na][b] -= inv_l;
            k_mat[b][na] -= inv_l;
        }
        Ok(())
    };
    for &(na, nb, l_nh) in &spec.linear_inductors {
        add_branch(na, nb, l_nh)?;
    }
    for jj in &spec.junctions {
        add_branch(jj.node_a, jj.node_b, jj.l_j_nh)?;
    }

    // Cholesky-whiten: A = L^{-1} K L^{-T} (real symmetric!).
    let mut tmp = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        for j in 0..n {
            let mut s = 0.0;
            for m in 0..n {
                s += l_inv[i][m] * k_mat[m][j];
            }
            tmp[i][j] = s;
        }
    }
    let mut a_data = vec![crate::qobj::QComplex::ZERO; n * n];
    for i in 0..n {
        for j in 0..n {
            let mut s = 0.0;
            for m in 0..n {
                s += tmp[i][m] * l_inv[j][m];
            }
            a_data[i * n + j] = crate::qobj::QComplex::from_re(s);
        }
    }
    let a_qobj = crate::qobj::QObj::dense(vec![n], a_data)?;
    let (omega_sq, y_vecs) = a_qobj.eigh()?;

    // Recover physical voltage eigenmodes v_m = L^{-T} y_m (C-normalized: v_m^T C v_n = delta_mn).
    let mut omegas = Vec::with_capacity(n);
    let mut v_modes = Vec::with_capacity(n);
    for (m, &w2) in omega_sq.iter().enumerate() {
        if w2 <= 0.0 {
            return Err("EPR network has non-positive normal mode frequency squared".into());
        }
        omegas.push(w2.sqrt());
        let mut v = vec![0.0_f64; n];
        for i in 0..n {
            let mut s = 0.0;
            for k in 0..n {
                s += l_inv[k][i] * y_vecs[m][k].re;
            }
            v[i] = s;
        }
        v_modes.push(v);
    }

    // Participation matrix p_{mj} = L_{J,j}^{-1} (b_j^T v_m)^2 / omega_m^2.
    let nj = spec.junctions.len();
    let mut p_mat = vec![vec![0.0_f64; nj]; n];
    let mut j_sums = vec![0.0_f64; nj];
    for (m, wm) in omegas.iter().enumerate() {
        for (j, jj) in spec.junctions.iter().enumerate() {
            let dv = v_modes[m][jj.node_a] - jj.node_b.map(|b| v_modes[m][b]).unwrap_or(0.0);
            let inv_lj = 1.0 / (jj.l_j_nh * 1e-9);
            let p_mj = inv_lj * dv * dv / (wm * wm);
            p_mat[m][j] = p_mj;
            j_sums[j] += p_mj;
        }
    }
    let max_sum_rule_err = j_sums
        .iter()
        .map(|s| (s - 1.0).abs())
        .fold(0.0_f64, f64::max);

    // Kerr matrix chi_{mn} (MHz): chi_{mn} = -sum_j (hbar * w_m * w_n / (4 E_{J,j})) * p_mj * p_nj / (2*pi)
    let hbar = H_PLANCK / (2.0 * PI);
    let mut kerr_mhz = vec![vec![0.0_f64; n]; n];
    for m in 0..n {
        for k in 0..n {
            let mut chi_rad_s = 0.0_f64;
            for (j, jj) in spec.junctions.iter().enumerate() {
                let ej_j = PHI0_OVER_2PI * PHI0_OVER_2PI / (jj.l_j_nh * 1e-9);
                chi_rad_s -=
                    (hbar * omegas[m] * omegas[k] / (4.0 * ej_j)) * p_mat[m][j] * p_mat[k][j];
            }
            kerr_mhz[m][k] = (chi_rad_s / (2.0 * PI)) * 1e-6;
        }
    }

    let anharmonicities_mhz: Vec<f64> = (0..n).map(|m| 0.5 * kerr_mhz[m][m]).collect();
    let linear_mode_freqs_ghz: Vec<f64> = omegas.iter().map(|w| (w / (2.0 * PI)) * 1e-9).collect();
    let mut mode_freqs_ghz = vec![0.0_f64; n];
    for m in 0..n {
        let mut shift_ghz = anharmonicities_mhz[m] * 1e-3;
        for (k, row_k) in kerr_mhz.iter().enumerate().take(n) {
            if k != m {
                shift_ghz += 0.5 * row_k[m] * 1e-3;
            }
        }
        mode_freqs_ghz[m] = linear_mode_freqs_ghz[m] + shift_ghz;
    }

    // For a 2-mode circuit (e.g. transmon + readout resonator), also diagonalize the exact
    // normal-mode quartic Josephson Hamiltonian H_EPR = sum_m f_m n_m - sum_j (E_Jj/24) phi_j^4
    // (Minev et al. 2021) so non-perturbative anharmonic detuning shifts match LOM exactly.
    let mut dispersive_chi_mhz = if n >= 2 { kerr_mhz[0][1] } else { 0.0 };
    if n == 2 {
        let (nq_dim, nr_dim) = (8usize, 4usize);
        let a0 = crate::qobj::destroy(nq_dim)?.kron(&crate::qobj::QObj::identity(vec![nr_dim])?);
        let a1 = crate::qobj::QObj::identity(vec![nq_dim])?.kron(&crate::qobj::destroy(nr_dim)?);
        let x0 = a0.add(&a0.dag())?;
        let x1 = a1.add(&a1.dag())?;
        let mut h_epr = a0
            .dag()
            .mul(&a0)?
            .scale(crate::qobj::QComplex::from_re(linear_mode_freqs_ghz[0]))
            .add(
                &a1.dag()
                    .mul(&a1)?
                    .scale(crate::qobj::QComplex::from_re(linear_mode_freqs_ghz[1])),
            )?;
        for (j, jj) in spec.junctions.iter().enumerate() {
            let ej_j = PHI0_OVER_2PI * PHI0_OVER_2PI / (jj.l_j_nh * 1e-9);
            let ej_ghz = (ej_j / H_PLANCK) * 1e-9;
            let phi_zpf0 = (hbar * omegas[0] * p_mat[0][j] / (2.0 * ej_j))
                .max(0.0)
                .sqrt();
            let phi_zpf1 = (hbar * omegas[1] * p_mat[1][j] / (2.0 * ej_j))
                .max(0.0)
                .sqrt();
            let phi = x0
                .scale(crate::qobj::QComplex::from_re(phi_zpf0))
                .add(&x1.scale(crate::qobj::QComplex::from_re(phi_zpf1)))?;
            let phi2 = phi.mul(&phi)?;
            let phi4 = phi2.mul(&phi2)?;
            h_epr = h_epr.sub(&phi4.scale(crate::qobj::QComplex::from_re(ej_ghz / 24.0)))?;
        }
        let (evs, evecs) = h_epr.eigh()?;
        let pick = |i0: usize, i1: usize| -> f64 {
            let idx = i0 * nr_dim + i1;
            let mut best = 0usize;
            let mut best_ov = -1.0_f64;
            for (m, ev) in evecs.iter().enumerate() {
                let ov = ev[idx].norm_sq();
                if ov > best_ov {
                    best_ov = ov;
                    best = m;
                }
            }
            evs[best]
        };
        let e00 = pick(0, 0);
        let e10 = pick(1, 0);
        let e01 = pick(0, 1);
        let e11 = pick(1, 1);
        mode_freqs_ghz[0] = e10 - e00;
        mode_freqs_ghz[1] = e01 - e00;
        dispersive_chi_mhz = ((e11 - e10) - (e01 - e00)) * 1e3;
    }
    let zz_crosstalk_mhz = dispersive_chi_mhz;

    // Dielectric + conductor loss T1 for lowest (qubit) mode.
    let mut inv_q = if spec.conductor_loss_q_c > 0.0 && spec.conductor_loss_q_c.is_finite() {
        1.0 / spec.conductor_loss_q_c
    } else {
        0.0
    };
    for &(p_d, tan_d) in &spec.dielectric_tan_delta {
        inv_q += p_d.max(0.0) * tan_d.max(0.0);
    }
    let omega_q_dressed = 2.0 * PI * mode_freqs_ghz[0] * 1e9;
    let loss_t1_us = if inv_q > 0.0 {
        (1.0 / (omega_q_dressed * inv_q)) * 1e6
    } else {
        f64::INFINITY
    };

    Ok(EprQuantizationReport {
        mode_freqs_ghz,
        linear_mode_freqs_ghz,
        participation_matrix: p_mat,
        junction_sum_rules: j_sums,
        max_sum_rule_err,
        kerr_matrix_mhz: kerr_mhz,
        anharmonicities_mhz,
        dispersive_chi_mhz,
        zz_crosstalk_mhz,
        loss_t1_us,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LomQuantizationReport {
    pub cap_matrix_spd: bool,
    pub c_inv_ff_inv: Vec<Vec<f64>>,
    pub ec_q_mhz: f64,
    pub ej_q_ghz: f64,
    pub coupling_g_mhz: f64,
    pub dressed_freq_q_ghz: f64,
    pub dressed_freq_r_ghz: f64,
    pub anharmonicity_q_mhz: f64,
    pub dispersive_chi_mhz: f64,
}

/// Lumped Oscillator Model (LOM) quantization via exact Cholesky inversion of the multi-island
/// Maxwell capacitance matrix `C -> C^{-1}` and composite `ep_quantum::qobj` diagonalization.
pub fn run_lom_quantization(
    cap_matrix_ff: &[Vec<f64>],
    lj_nh: f64,
    l_res_nh: f64,
    n_transmon_levels: usize,
    n_res_levels: usize,
) -> Result<LomQuantizationReport, String> {
    if cap_matrix_ff.len() < 2
        || !lj_nh.is_finite()
        || lj_nh <= 0.0
        || !l_res_nh.is_finite()
        || l_res_nh <= 0.0
        || n_transmon_levels < 3
        || n_res_levels < 2
    {
        return Err("LOM requires >=2x2 SPD capacitance matrix, L_J/L_r>0, n_q>=3, n_r>=2".into());
    }
    let c_si: Vec<Vec<f64>> = cap_matrix_ff
        .iter()
        .map(|row| row.iter().map(|v| v * 1e-15).collect())
        .collect();
    let c_inv_si = invert_spd_via_cholesky(&c_si)?;
    let c_inv_ff_inv: Vec<Vec<f64>> = c_inv_si
        .iter()
        .map(|row| row.iter().map(|v| v * 1e-15).collect())
        .collect();

    let c_q_eff = 1.0 / c_inv_si[0][0];
    let c_r_eff = 1.0 / c_inv_si[1][1];
    let ec_q_j = E_CHARGE * E_CHARGE * 0.5 * c_inv_si[0][0];
    let ec_q_mhz = (ec_q_j / H_PLANCK) * 1e-6;
    let ec_q_ghz = ec_q_mhz * 1e-3;
    let ej_q_j = PHI0_OVER_2PI * PHI0_OVER_2PI / (lj_nh * 1e-9);
    let ej_q_ghz = (ej_q_j / H_PLANCK) * 1e-9;

    // Effective harmonic frequencies and capacitive coupling g from exact C^{-1}_{01}.
    let f_q_lin = 1.0 / (2.0 * PI * (lj_nh * 1e-9 * c_q_eff).sqrt()) * 1e-9;
    let f_r_lin = 1.0 / (2.0 * PI * (l_res_nh * 1e-9 * c_r_eff).sqrt()) * 1e-9;
    let c_g = (-cap_matrix_ff[0][1]).max(0.0);
    let g_ghz = 0.5
        * (c_g / (cap_matrix_ff[0][0] * cap_matrix_ff[1][1]).sqrt())
        * (f_q_lin * f_r_lin).sqrt();

    // Build composite Kerr-oscillator transmon (n_q) x resonator (n_r) Hamiltonian in QObj
    // using exact quartic Josephson potential -(E_J/24) phi^4 and full charge-charge coupling.
    let aq = crate::qobj::destroy(n_transmon_levels)?;
    let aqd = crate::qobj::create(n_transmon_levels)?;
    let nq = crate::qobj::number_op(n_transmon_levels)?;
    let ar = crate::qobj::destroy(n_res_levels)?;
    let ard = crate::qobj::create(n_res_levels)?;
    let nr = crate::qobj::number_op(n_res_levels)?;

    let id_q = crate::qobj::QObj::identity(vec![n_transmon_levels])?;
    let id_r = crate::qobj::QObj::identity(vec![n_res_levels])?;
    let phi_zpf_q = (2.0 * ec_q_ghz / ej_q_ghz).powf(0.25);
    let xq = aq.add(&aqd)?;
    let xq2 = xq.mul(&xq)?;
    let xq4 = xq2.mul(&xq2)?;
    let quartic_q = xq4.scale(crate::qobj::QComplex::from_re(
        -ej_q_ghz * phi_zpf_q.powi(4) / 24.0,
    ));
    let h_q = nq
        .scale(crate::qobj::QComplex::from_re(f_q_lin))
        .add(&quartic_q)?;
    let h_r = nr.scale(crate::qobj::QComplex::from_re(f_r_lin));
    let h_int = aqd
        .sub(&aq)?
        .kron(&ar.sub(&ard)?)
        .scale(crate::qobj::QComplex::from_re(g_ghz));
    let h_tot = h_q.kron(&id_r).add(&id_q.kron(&h_r))?.add(&h_int)?;
    let (evals, evecs) = h_tot.eigh()?;

    // Identify dressed eigenstates by maximum bare-state overlap |n_q, n_r>.
    let find_dressed = |iq: usize, ir: usize| -> f64 {
        let basis_idx = iq * n_res_levels + ir;
        let mut best = 0usize;
        let mut best_ov = -1.0_f64;
        for (m, ev) in evecs.iter().enumerate() {
            let ov = ev[basis_idx].norm_sq();
            if ov > best_ov {
                best_ov = ov;
                best = m;
            }
        }
        evals[best]
    };
    let e00 = find_dressed(0, 0);
    let e10 = find_dressed(1, 0);
    let e20 = find_dressed(2, 0);
    let e01 = find_dressed(0, 1);
    let e11 = find_dressed(1, 1);

    let dressed_freq_q_ghz = e10 - e00;
    let dressed_freq_r_ghz = e01 - e00;
    let anharmonicity_q_mhz = ((e20 - e10) - (e10 - e00)) * 1e3;
    let dispersive_chi_mhz = ((e11 - e10) - (e01 - e00)) * 1e3;

    Ok(LomQuantizationReport {
        cap_matrix_spd: true,
        c_inv_ff_inv,
        ec_q_mhz,
        ej_q_ghz,
        coupling_g_mhz: g_ghz * 1e3,
        dressed_freq_q_ghz,
        dressed_freq_r_ghz,
        anharmonicity_q_mhz,
        dispersive_chi_mhz,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurcellBoxModeReport {
    pub kappa_purcell_unfiltered_mhz: f64,
    pub kappa_purcell_filtered_mhz: f64,
    pub purcell_suppression_factor: f64,
    pub lowest_fem_mode_ghz: f64,
    pub lowest_analytic_mode_ghz: f64,
    pub fem_modes_ghz: Vec<f64>,
    pub analytic_modes_ghz: Vec<f64>,
    pub box_mode_collision: bool,
    pub warnings: Vec<String>,
}

/// Evaluate single-mode vs bandpass-filtered Purcell decay and metallic enclosure cavity box
/// modes via Track 3 3D Maxwell Nedelec FEM (`ep_em::eigenmode::analyze_cavity_box_modes`).
#[allow(clippy::too_many_arguments)]
pub fn analyze_purcell_and_box_modes(
    f_q_ghz: f64,
    f_r_ghz: f64,
    g_mhz: f64,
    kappa_r_mhz: f64,
    purcell_filter_bw_mhz: f64,
    box_dims_m: [f64; 3],
    box_eps_r: f64,
    protected_band_ghz: (f64, f64),
) -> Result<PurcellBoxModeReport, String> {
    if ![f_q_ghz, f_r_ghz, g_mhz, kappa_r_mhz, purcell_filter_bw_mhz]
        .iter()
        .all(|v| v.is_finite() && *v > 0.0)
        || (f_q_ghz - f_r_ghz).abs() < 1e-6
    {
        return Err("Invalid Purcell parameters".into());
    }
    let delta_mhz = (f_q_ghz - f_r_ghz).abs() * 1e3;
    let kp_unfilt = (g_mhz / delta_mhz).powi(2) * kappa_r_mhz;
    // Bandpass Purcell filter centered at f_r suppresses leakage at f_q by 1 + (2 Delta / kappa_f)^2.
    let suppression = 1.0 + (2.0 * delta_mhz / purcell_filter_bw_mhz).powi(2);
    let kp_filt = kp_unfilt / suppression;

    let box_rep = ep_em::eigenmode::analyze_cavity_box_modes(
        box_dims_m[0],
        box_dims_m[1],
        box_dims_m[2],
        box_eps_r,
        3,
    )?;
    let mut warnings = Vec::new();
    let mut collision = false;
    for &f in &box_rep.fem_freqs_ghz {
        if f >= protected_band_ghz.0 && f <= protected_band_ghz.1 {
            collision = true;
            warnings.push(format!(
                "BoxModeCollision: cavity mode {f:.3} GHz overlaps protected band [{:.2}, {:.2}] GHz",
                protected_band_ghz.0, protected_band_ghz.1
            ));
        }
    }

    Ok(PurcellBoxModeReport {
        kappa_purcell_unfiltered_mhz: kp_unfilt,
        kappa_purcell_filtered_mhz: kp_filt,
        purcell_suppression_factor: suppression,
        lowest_fem_mode_ghz: box_rep.fem_freqs_ghz[0],
        lowest_analytic_mode_ghz: box_rep.analytic_freqs_ghz[0],
        fem_modes_ghz: box_rep.fem_freqs_ghz,
        analytic_modes_ghz: box_rep.analytic_freqs_ghz,
        box_mode_collision: collision,
        warnings,
    })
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
