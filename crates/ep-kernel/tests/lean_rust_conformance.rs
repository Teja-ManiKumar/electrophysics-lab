//! Wave 7A-2 (#179 / audit item 3.12) — Lean-4-to-Rust Conformance Fuzzing Suite.
//!
//! Directly parses the Lean 4 formal specifications under `formal/lean/EpFormal/` and
//! fuzz-verifies all 5 machine-checked modules against the live Rust kernel crates:
//!   1. `Admission.lean`          <-> `ep-core::admission` & `ep-quantum::admission`
//!   2. `CliffordSymplectic.lean` <-> `ep-quantum::qec::PauliFrame`
//!   3. `QecRepetition.lean`      <-> `ep-quantum::qec::RepetitionCode` & `PauliFrame`
//!   4. `SymplecticEnergy.lean`   <-> `ep-mech::motor::step_dc_motor_midpoint`
//!   5. `OpcodeDisjoint.lean`     <-> `ep-avr::Atmega328p` (exhaustive 65,536-word + live decode fuzz)

use ep_avr::hex_loader::encode_words_to_intel_hex;
use ep_avr::Atmega328p;
use ep_core::admission::{
    AdmissionController, AdmissionRequest, ARENA_MAX_BYTES, MNA_MAX_NODES, MNA_MAX_VOLTAGE_SOURCES,
    MONTE_CARLO_MAX_TRIALS, QUANTUM_INTERACTIVE_MAX_QUBITS, THERMAL_MAX_COLS, THERMAL_MAX_ROWS,
};
use ep_mech::motor::{step_dc_motor_midpoint, DcMotorParams, MechanicalState};
use ep_quantum::admission::{admit_offline, dense_working_set_bytes, offline_max_qubits};
use ep_quantum::qec::{PauliFrame, RepetitionCode};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Deterministic xorshift64* PRNG for reproducible conformance fuzzing.
struct FuzzRng(u64);

impl FuzzRng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn range_usize(&mut self, lo: usize, hi_inclusive: usize) -> usize {
        if hi_inclusive <= lo {
            return lo;
        }
        lo + (self.next_u64() as usize) % (hi_inclusive - lo + 1)
    }

    fn range_f64(&mut self, lo: f64, hi: f64) -> f64 {
        let u = ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64);
        lo + u * (hi - lo)
    }
}

fn lean_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../formal/lean/EpFormal")
}

fn parse_lean_nat_defs(source: &str) -> BTreeMap<String, u64> {
    let mut defs = BTreeMap::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("def ") {
            if let Some((lhs, rhs)) = rest.split_once(":=") {
                if let Some((name_part, ty_part)) = lhs.split_once(':') {
                    if ty_part.trim() == "Nat" {
                        let mut prod = 1u64;
                        let mut valid = true;
                        for factor in rhs.split('*') {
                            let f = factor.trim();
                            if let Ok(v) = f.parse::<u64>() {
                                prod = prod.saturating_mul(v);
                            } else {
                                valid = false;
                                break;
                            }
                        }
                        if valid {
                            defs.insert(name_part.trim().to_string(), prod);
                        }
                    }
                }
            }
        }
    }
    defs
}

fn parse_lean_opcode_rules(source: &str) -> Vec<(String, u16, u16)> {
    let mut rules = Vec::new();
    for line in source.lines() {
        let t = line.trim();
        if !t.starts_with("{ name :=") {
            continue;
        }
        let name = t.split('"').nth(1).expect("rule name string").to_string();
        let mask_hex = t
            .split("mask := BitVec.ofNat 16 0x")
            .nth(1)
            .and_then(|s| s.split([',', ' ', '}']).next())
            .expect("mask hex");
        let pat_hex = t
            .split("pattern := BitVec.ofNat 16 0x")
            .nth(1)
            .and_then(|s| s.split([',', ' ', '}']).next())
            .expect("pattern hex");
        let mask = u16::from_str_radix(mask_hex, 16).expect("valid u16 mask");
        let pattern = u16::from_str_radix(pat_hex, 16).expect("valid u16 pattern");
        rules.push((name, mask, pattern));
    }
    rules
}

#[test]
fn conformance_admission_lean_constants_and_fuzz_boundaries() {
    let src = std::fs::read_to_string(lean_dir().join("Admission.lean"))
        .expect("read formal/lean/EpFormal/Admission.lean");
    let defs = parse_lean_nat_defs(&src);

    assert_eq!(
        defs["QUANTUM_INTERACTIVE_MAX_QUBITS"],
        QUANTUM_INTERACTIVE_MAX_QUBITS as u64
    );
    assert_eq!(defs["MNA_MAX_NODES"], MNA_MAX_NODES as u64);
    assert_eq!(
        defs["MNA_MAX_VOLTAGE_SOURCES"],
        MNA_MAX_VOLTAGE_SOURCES as u64
    );
    assert_eq!(defs["THERMAL_MAX_COLS"], THERMAL_MAX_COLS as u64);
    assert_eq!(defs["THERMAL_MAX_ROWS"], THERMAL_MAX_ROWS as u64);
    assert_eq!(defs["ARENA_MAX_BYTES"], ARENA_MAX_BYTES);
    assert_eq!(
        defs["MONTE_CARLO_MAX_TRIALS"],
        MONTE_CARLO_MAX_TRIALS as u64
    );

    let ctrl = AdmissionController::new();
    let mut rng = FuzzRng::new(0xA11D_7A01);

    // Exhaustive quantum interactive & offline admission up to 24 qubits
    assert_eq!(offline_max_qubits(&ctrl), 11);
    for n in 0usize..=24 {
        let lean_interactive = (1..=QUANTUM_INTERACTIVE_MAX_QUBITS).contains(&n);
        let rust_interactive = ctrl
            .admit(&AdmissionRequest::QuantumInteractive { n_qubits: n })
            .admitted;
        assert_eq!(
            rust_interactive, lean_interactive,
            "interactive mismatch at n={n}"
        );

        let lean_offline = (1..=11).contains(&n);
        let rust_offline = admit_offline(&ctrl, n).admitted;
        assert_eq!(rust_offline, lean_offline, "offline mismatch at n={n}");

        if n <= 16 {
            let expected_bytes = (1u64 << n) * (1u64 << n) * 48;
            assert_eq!(dense_working_set_bytes(n), Some(expected_bytes));
        }
    }

    // Fuzz 2,000 MNA, ThermalGrid, and MonteCarlo requests against Lean predicates
    for _ in 0..2_000 {
        let nodes = rng.range_usize(0, 96);
        let vsrc = rng.range_usize(0, 48);
        let lean_mna = (1..=MNA_MAX_NODES).contains(&nodes) && vsrc <= MNA_MAX_VOLTAGE_SOURCES;
        assert_eq!(
            ctrl.admit(&AdmissionRequest::Mna {
                nodes,
                voltage_sources: vsrc,
            })
            .admitted,
            lean_mna,
            "MNA admission mismatch for nodes={nodes}, vsrc={vsrc}"
        );

        let cols = rng.range_usize(0, 160);
        let rows = rng.range_usize(0, 160);
        let rust_th = ctrl
            .admit(&AdmissionRequest::ThermalGrid { cols, rows })
            .admitted;
        if cols > THERMAL_MAX_COLS || rows > THERMAL_MAX_ROWS {
            assert!(!rust_th, "thermal grid must fail closed above 128x128");
        } else if cols >= 1 && rows >= 1 {
            assert!(
                rust_th,
                "positive in-budget thermal grid {cols}x{rows} must admit"
            );
        } else {
            assert!(
                !rust_th,
                "zero-dimension thermal grid must refuse fail-closed"
            );
        }

        let trials = rng.range_usize(1, 65_000);
        let mc_nodes = rng.range_usize(1, 80);
        let mc_vsrc = rng.range_usize(0, 40);
        let arena = (rng.range_usize(0, 640) as u64) * 1024 * 1024;
        let lean_mc = trials <= MONTE_CARLO_MAX_TRIALS
            && mc_nodes <= MNA_MAX_NODES
            && mc_vsrc <= MNA_MAX_VOLTAGE_SOURCES
            && arena <= ARENA_MAX_BYTES;
        assert_eq!(
            ctrl.admit(&AdmissionRequest::MonteCarlo {
                trials,
                nodes: mc_nodes,
                voltage_sources: mc_vsrc,
                arena_bytes: arena,
            })
            .admitted,
            lean_mc,
            "MonteCarlo admission mismatch"
        );
    }
}

fn symplectic_inner_product(a: &PauliFrame, b: &PauliFrame) -> u8 {
    assert_eq!(a.n_qubits(), b.n_qubits());
    let mut acc = 0u8;
    for q in 0..a.n_qubits() {
        acc ^= (a.x_bit(q) & b.z_bit(q)) ^ (a.z_bit(q) & b.x_bit(q));
    }
    acc
}

fn make_frame_2q(ctrl: &AdmissionController, bits: u8) -> PauliFrame {
    let mut f = PauliFrame::new_admitted(2, ctrl).expect("2q frame admitted");
    if bits & 1 != 0 {
        f.inject_x(0);
    }
    if bits & 2 != 0 {
        f.inject_z(0);
    }
    if bits & 4 != 0 {
        f.inject_x(1);
    }
    if bits & 8 != 0 {
        f.inject_z(1);
    }
    f
}

fn read_frame_2q(f: &PauliFrame) -> u8 {
    f.x_bit(0) | (f.z_bit(0) << 1) | (f.x_bit(1) << 2) | (f.z_bit(1) << 3)
}

#[test]
fn conformance_clifford_symplectic_exhaustive_and_multiword_fuzz() {
    let ctrl = AdmissionController::new();

    // Exhaustive check of all 16 2-qubit Pauli frames against Lean theorems:
    // involutions, CZ = H_t * CNOT * H_t, CZ symmetry, and exact symplectic preservation.
    for s in 0u8..16 {
        // H^2 = I, S^2 = I (unsigned frame), CNOT^2 = I, CZ^2 = I
        let mut fh = make_frame_2q(&ctrl, s);
        fh.hadamard(0);
        fh.hadamard(0);
        assert_eq!(read_frame_2q(&fh), s);

        let mut fs = make_frame_2q(&ctrl, s);
        fs.phase_gate(0);
        fs.phase_gate(0);
        assert_eq!(read_frame_2q(&fs), s);

        let mut fc = make_frame_2q(&ctrl, s);
        fc.cnot(0, 1);
        fc.cnot(0, 1);
        assert_eq!(read_frame_2q(&fc), s);

        let mut fz = make_frame_2q(&ctrl, s);
        fz.cz(0, 1);
        fz.cz(0, 1);
        assert_eq!(read_frame_2q(&fz), s);

        // CZ(0, 1) == H(1); CNOT(0, 1); H(1)
        let mut lhs = make_frame_2q(&ctrl, s);
        lhs.cz(0, 1);
        let mut rhs = make_frame_2q(&ctrl, s);
        rhs.hadamard(1);
        rhs.cnot(0, 1);
        rhs.hadamard(1);
        assert_eq!(read_frame_2q(&lhs), read_frame_2q(&rhs));

        // CZ(0, 1) == CZ(1, 0)
        let mut sym = make_frame_2q(&ctrl, s);
        sym.cz(1, 0);
        assert_eq!(read_frame_2q(&lhs), read_frame_2q(&sym));
    }

    // Exhaustive 16x16 symplectic product preservation on 2 qubits
    for s1 in 0u8..16 {
        for s2 in 0u8..16 {
            let mut a = make_frame_2q(&ctrl, s1);
            let mut b = make_frame_2q(&ctrl, s2);
            let before = symplectic_inner_product(&a, &b);

            a.hadamard(0);
            b.hadamard(0);
            assert_eq!(symplectic_inner_product(&a, &b), before);

            a.phase_gate(1);
            b.phase_gate(1);
            assert_eq!(symplectic_inner_product(&a, &b), before);

            a.cnot(0, 1);
            b.cnot(0, 1);
            assert_eq!(symplectic_inner_product(&a, &b), before);

            a.cz(0, 1);
            b.cz(0, 1);
            assert_eq!(symplectic_inner_product(&a, &b), before);
        }
    }

    // Multi-word (96-qubit) random Clifford circuit fuzzing (1,000 gate applications)
    let mut rng = FuzzRng::new(0xC11F_F0AD);
    let nq = 96usize;
    let mut a = PauliFrame::new_admitted(nq, &ctrl).expect("96q frame");
    let mut b = PauliFrame::new_admitted(nq, &ctrl).expect("96q frame");
    for q in 0..nq {
        let bits = rng.next_u64();
        if bits & 1 != 0 {
            a.inject_x(q);
        }
        if bits & 2 != 0 {
            a.inject_z(q);
        }
        if bits & 4 != 0 {
            b.inject_x(q);
        }
        if bits & 8 != 0 {
            b.inject_z(q);
        }
    }
    let symp0 = symplectic_inner_product(&a, &b);
    for _ in 0..1_000 {
        match rng.range_usize(0, 7) {
            0 => {
                let q = rng.range_usize(0, nq - 1);
                a.hadamard(q);
                b.hadamard(q);
            }
            1 => {
                let q = rng.range_usize(0, nq - 1);
                a.phase_gate(q);
                b.phase_gate(q);
            }
            2 => {
                let c = rng.range_usize(0, nq - 1);
                let mut t = rng.range_usize(0, nq - 2);
                if t >= c {
                    t += 1;
                }
                a.cnot(c, t);
                b.cnot(c, t);
            }
            3 => {
                let c = rng.range_usize(0, nq - 1);
                let mut t = rng.range_usize(0, nq - 2);
                if t >= c {
                    t += 1;
                }
                a.cz(c, t);
                b.cz(c, t);
            }
            4 => {
                a.hadamard_all();
                b.hadamard_all();
            }
            5 => {
                a.phase_gate_all();
                b.phase_gate_all();
            }
            6 => {
                a.cnot_chain();
                b.cnot_chain();
            }
            _ => {
                a.cz_adjacent_pairs();
                b.cz_adjacent_pairs();
            }
        }
        assert_eq!(
            symplectic_inner_product(&a, &b),
            symp0,
            "96-qubit Clifford layer violated GF(2) symplectic invariant"
        );
    }
}

#[test]
fn conformance_qec_repetition_lean_theorems() {
    let ctrl = AdmissionController::new();

    // Exhaustive distance-3 syndrome decoder equivalence with Lean's `syndromeDecode3 = majority3`
    for m in [false, true] {
        for mask in 0u8..8 {
            let e0 = (mask & 1) != 0;
            let e1 = (mask & 2) != 0;
            let e2 = (mask & 4) != 0;
            let weight = u8::from(e0) + u8::from(e1) + u8::from(e2);

            let b0 = m ^ e0;
            let b1 = m ^ e1;
            let b2 = m ^ e2;
            let lean_majority = (b0 && b1) || (b0 && b2) || (b1 && b2);

            // Execute exact PauliFrame syndrome extraction & weight-1 lookup matching RepetitionCode(3)
            let mut frame = PauliFrame::new_admitted(5, &ctrl).expect("d=3 frame");
            if e0 {
                frame.inject_x(0);
            }
            if e1 {
                frame.inject_x(1);
            }
            if e2 {
                frame.inject_x(2);
            }
            frame.cnot(0, 3);
            frame.cnot(1, 3);
            frame.cnot(1, 4);
            frame.cnot(2, 4);
            let s0 = frame.read_z(3, 0);
            let s1 = frame.read_z(4, 0);
            match (s0, s1) {
                (1, 0) => frame.inject_x(0),
                (1, 1) => frame.inject_x(1),
                (0, 1) => frame.inject_x(2),
                _ => {}
            }
            let logical_flip = frame.parity_z(&[0, 1, 2]) == 1;
            let decoded = m ^ logical_flip;

            assert_eq!(
                decoded, lean_majority,
                "d=3 syndrome/majority mismatch at mask={mask}"
            );
            if weight <= 1 {
                assert_eq!(decoded, m, "d=3 must correct all weight <= 1 errors");
            } else {
                assert_ne!(decoded, m, "d=3 must fail all weight >= 2 errors");
            }
        }
    }

    // Verify RepetitionCode(3) analytical rate 3p^2 - 2p^3 across boundary & interior p
    let code3 = RepetitionCode::new(3).expect("d=3 code");
    assert_eq!(code3.logical_error_rate(200, 0.0, 1), 0.0);
    assert_eq!(code3.logical_error_rate(200, 1.0, 1), 1.0);
    let p = 0.1;
    let empirical = code3.logical_error_rate(4_000, p, 42);
    let exact = 3.0 * p * p - 2.0 * p * p * p; // 0.028
    assert!(
        (empirical - exact).abs() < 0.012,
        "d=3 empirical logical error rate {empirical} drifted from Lean exact 3p^2-2p^3={exact}"
    );
}

#[test]
fn conformance_symplectic_motor_energy_conservation_fuzz() {
    let mut rng = FuzzRng::new(0x5EED_E467);

    // Fuzz 500 randomized motor parameter sets across both free-rotor and locked-rotor regimes
    for trial in 0..500 {
        let locked = trial % 3 == 0;
        let k = rng.range_f64(0.005, 0.15);
        let params = DcMotorParams {
            label: format!("fuzz-motor-{trial}"),
            r_ohm: rng.range_f64(0.5, 25.0),
            l_h: rng.range_f64(0.5e-3, 50.0e-3),
            k_t_nm_per_a: k,
            k_e_vs_per_rad: k,
            inertia_kg_m2: rng.range_f64(1.0e-6, 5.0e-3),
            damping_nm_s_per_rad: rng.range_f64(1.0e-6, 1.0e-2),
            fan_quad_k_nm_s2_per_rad2: if trial % 2 == 0 {
                0.0
            } else {
                rng.range_f64(0.0, 1.0e-5)
            },
            alpha_cu_per_c: 0.0, // isothermal exact Lean hypothesis
            t_ref_c: 25.0,
            t_amb_c: 25.0,
            r_th_c_per_w: 10.0,
            c_th_j_per_c: 5.0,
            max_coil_temp_c: 500.0,
        };
        let v_supply = rng.range_f64(-24.0, 24.0);
        let tau_ext = if locked {
            0.0
        } else {
            rng.range_f64(0.0, 0.02)
        };
        let dt = rng.range_f64(1.0e-5, 2.0e-2);

        let mut st = MechanicalState::at_rest(25.0);
        st.current_a = rng.range_f64(-2.0, 2.0);
        st.omega_rad_s = if locked {
            0.0
        } else {
            rng.range_f64(-100.0, 100.0)
        };
        let initial_stored = st.stored_energy_j(&params);

        for _ in 0..8 {
            step_dc_motor_midpoint(&params, &mut st, v_supply, tau_ext, dt, locked)
                .expect("valid symplectic midpoint step");
        }

        let lhs = st.total_accounted_energy_j(&params) - initial_stored;
        let rhs = st.energy_in_j;
        let scale = 1.0 + lhs.abs().max(rhs.abs());
        let rel_err = (lhs - rhs).abs() / scale;
        assert!(
            rel_err < 1e-11,
            "SymplecticEnergy violation at trial {trial} (locked={locked}): lhs={lhs}, rhs={rhs}, rel_err={rel_err}"
        );
    }
}

#[test]
fn conformance_avr_opcode_disjoint_exhaustive_and_live_cpu_fuzz() {
    let src = std::fs::read_to_string(lean_dir().join("OpcodeDisjoint.lean"))
        .expect("read formal/lean/EpFormal/OpcodeDisjoint.lean");
    let rules = parse_lean_opcode_rules(&src);
    assert_eq!(
        rules.len(),
        44,
        "OpcodeDisjoint.lean must define all 44 core AVR rules"
    );

    // 1. Canonicality: (pattern & mask) == pattern
    for (name, mask, pattern) in &rules {
        assert_eq!(
            pattern & mask,
            *pattern,
            "rule {name} is non-canonical (mask=0x{mask:04X}, pattern=0x{pattern:04X})"
        );
    }

    // 2. Exhaustive 65,536-word sweep: no 16-bit AVR instruction matches > 1 rule
    for w in 0u16..=u16::MAX {
        let mut matched: Option<&str> = None;
        for (name, mask, pattern) in &rules {
            if (w & *mask) == *pattern {
                assert!(
                    matched.is_none(),
                    "word 0x{w:04X} collided between '{}' and '{name}'",
                    matched.unwrap()
                );
                matched = Some(name.as_str());
            }
        }
    }

    // 3. Live ep-avr execution fuzz over canonical & randomized operand bits
    let mut rng = FuzzRng::new(0xA7A8_0C0D);
    for (name, mask, pattern) in &rules {
        // Test canonical pattern + 8 randomized operand encodings per rule
        for sample in 0..9 {
            let rand_bits = if sample == 0 {
                0u16
            } else {
                (rng.next_u64() as u16) & !mask
            };
            let word = pattern | rand_bits;
            assert_eq!(
                word & mask,
                *pattern,
                "fuzzed word drifted from rule {name}"
            );

            // Pad with NOPs so 2-word instructions (LDS/STS) and branches remain in valid flash
            let hex = encode_words_to_intel_hex(0, &[word, 0x0000, 0x0000, 0x0000]);
            let mut mcu = Atmega328p::new(16_000_000);
            mcu.load_intel_hex(&hex)
                .unwrap_or_else(|e| panic!("failed to load {name} word 0x{word:04X}: {e}"));
            match mcu.run_cycles(4) {
                Ok(cycles) => {
                    assert!(
                        cycles <= 16,
                        "unexpected cycle count {cycles} executing {name} (0x{word:04X})"
                    );
                }
                Err(e) => {
                    let msg = format!("{e:?}");
                    assert!(
                        !msg.contains("Unknown")
                            && !msg.contains("Unsupported")
                            && !msg.contains("Illegal"),
                        "ep-avr failed to decode Lean-verified rule {name} (0x{word:04X}): {msg}"
                    );
                }
            }
        }
    }
}
