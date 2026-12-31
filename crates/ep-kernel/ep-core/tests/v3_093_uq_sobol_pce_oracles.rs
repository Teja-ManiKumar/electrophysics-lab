//! TODO V3-093 — Global Uncertainty Quantification, Sobol QMC & Smolyak PCE Oracles.

use ep_core::uq_sobol::{
    compute_pce_sobol, compute_sobol_indices, generate_sobol_matrix, ishigami_eval,
    ishigami_params, sample_lhs, InputDistribution, SobolScrambleKind, UqParameterSpec,
};
use std::f64::consts::PI;

const ANALYTIC_S: [f64; 3] = [0.313_905_191_1, 0.442_411_144_7, 0.0];
const ANALYTIC_ST: [f64; 3] = [0.557_588_855_3, 0.442_411_144_7, 0.243_683_664_2];

#[test]
fn v3_093_oracle1_ishigami_saltelli_sobol_and_smolyak_pce_under_1e2() {
    let params = ishigami_params();

    // 1. Saltelli / Jansen Owen-scrambled Joe-Kuo Sobol QMC (N = 4096 base samples)
    let saltelli = compute_sobol_indices(&params, 4096, 2_026_093, 80, |x| Ok(ishigami_eval(x)))
        .expect("Saltelli Sobol succeeds");
    assert!(!saltelli.degenerate_zero_variance);
    assert_eq!(saltelli.total_evaluations, 4096 * 5);

    let mut max_err_qmc = 0.0f64;
    for (idx, name) in ["x1", "x2", "x3"].iter().enumerate() {
        let p = saltelli
            .parameters
            .iter()
            .find(|e| e.name == *name)
            .expect("param present");
        let e_s = (p.first_order_s - ANALYTIC_S[idx]).abs();
        let e_st = (p.total_effect_st - ANALYTIC_ST[idx]).abs();
        max_err_qmc = max_err_qmc.max(e_s).max(e_st);
        assert!(p.first_order_s >= 0.0 && p.first_order_s <= p.total_effect_st + 1e-12);
        assert!(p.total_effect_st <= 1.0);
        println!(
            "[V3-093] Saltelli {name}: S={:.5} (ref {:.5}, err {:.5}) [{:.4}, {:.4}] | ST={:.5} (ref {:.5}, err {:.5}) [{:.4}, {:.4}] | attrib={:.1}%",
            p.first_order_s, ANALYTIC_S[idx], e_s, p.first_order_ci95_lo, p.first_order_ci95_hi,
            p.total_effect_st, ANALYTIC_ST[idx], e_st, p.total_effect_ci95_lo, p.total_effect_ci95_hi,
            p.failure_attribution_pct
        );
    }
    assert!(
        max_err_qmc < 1e-2,
        "Saltelli QMC Ishigami max error {max_err_qmc:.5} >= 1e-2"
    );
    assert!(saltelli.sum_first_order <= 1.01 && saltelli.sum_total_effect >= 0.99);

    // 2. Non-intrusive Smolyak sparse-grid Gauss-Legendre PCE (level 5, total deg 12)
    let pce = compute_pce_sobol(&params, 5, 12, |x| Ok(ishigami_eval(x)))
        .expect("Smolyak Legendre PCE succeeds");
    let mut max_err_pce = 0.0f64;
    for i in 0..3 {
        let e_s = (pce.first_order_s[i] - ANALYTIC_S[i]).abs();
        let e_st = (pce.total_effect_st[i] - ANALYTIC_ST[i]).abs();
        max_err_pce = max_err_pce.max(e_s).max(e_st);
        println!(
            "[V3-093] Smolyak PCE x{}: S={:.5} (err {:.5}) | ST={:.5} (err {:.5})",
            i + 1,
            pce.first_order_s[i],
            e_s,
            pce.total_effect_st[i],
            e_st
        );
    }
    println!(
        "[V3-093] PCE grid_pts={}, basis_size={}, mean={:.4} (ref 3.5000), var={:.4} (ref 13.8446), max_err={:.6}",
        pce.sparse_grid_points, pce.basis_size, pce.mean, pce.variance, max_err_pce
    );
    assert!(
        max_err_pce < 1e-2,
        "Smolyak PCE Ishigami max error {max_err_pce:.5} >= 1e-2"
    );

    // 3. Gauss-Hermite PCE exactness on Gaussian polynomial f(z) = 2 + 3*z1 - 4*z2 + 1.5*z1*z2
    let gauss_params = vec![
        UqParameterSpec {
            name: "z1".into(),
            distribution: InputDistribution::Normal {
                mean: 0.0,
                std: 1.0,
            },
        },
        UqParameterSpec {
            name: "z2".into(),
            distribution: InputDistribution::Normal {
                mean: 0.0,
                std: 1.0,
            },
        },
    ];
    let gpce = compute_pce_sobol(&gauss_params, 2, 3, |z| {
        Ok(2.0 + 3.0 * z[0] - 4.0 * z[1] + 1.5 * z[0] * z[1])
    })
    .unwrap();
    // Exact: mean=2.0, var = 9 + 16 + 2.25 = 27.25, S1 = 9/27.25, S2 = 16/27.25, ST1 = 11.25/27.25, ST2 = 18.25/27.25
    assert!((gpce.mean - 2.0).abs() < 1e-9);
    assert!((gpce.variance - 27.25).abs() < 1e-9);
    assert!((gpce.first_order_s[0] - 9.0 / 27.25).abs() < 1e-9);
    assert!((gpce.total_effect_st[1] - 18.25 / 27.25).abs() < 1e-9);
}

#[test]
fn v3_093_qmc_beats_crude_mc_and_lhs_stratification_and_fail_closed() {
    // Compare Sobol QMC vs crude MC on smooth 4D product integral:
    // I = int_[0,1]^4 prod_i (2 * x_i) dx = 1.0
    let n = 1024usize;
    let sobol = generate_sobol_matrix(n, 4, SobolScrambleKind::OwenNested, 777).unwrap();
    let sobol_est: f64 = sobol
        .iter()
        .map(|row| row.iter().map(|&u| 2.0 * u).product::<f64>())
        .sum::<f64>()
        / (n as f64);
    let sobol_err = (sobol_est - 1.0).abs();

    // Deterministic crude PRNG (LCG/SplitMix64) average error over 8 seeds at equal N
    let mut mc_err_sum = 0.0;
    for s in 1..=8u64 {
        let mut st = s.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut acc = 0.0;
        for _ in 0..n {
            let mut prod = 1.0;
            for _ in 0..4 {
                st = st.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = st;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                z ^= z >> 31;
                let u = ((z >> 11) as f64) / ((1u64 << 53) as f64);
                prod *= 2.0 * u;
            }
            acc += prod;
        }
        mc_err_sum += (acc / (n as f64) - 1.0).abs();
    }
    let mc_mean_err = mc_err_sum / 8.0;
    println!("[V3-093] 4D integration N={n}: sobol_err={sobol_err:.6} vs crude_mc_mean_err={mc_mean_err:.6}");
    assert!(
        sobol_err < mc_mean_err * 0.25,
        "expected Owen-Sobol ({sobol_err}) << crude MC ({mc_mean_err})"
    );

    // LHS stratification check: exactly 1 sample in each of N bins per dimension
    let lhs = sample_lhs(64, 5, 12345).unwrap();
    for d in 0..5 {
        let mut bins = vec![0usize; 64];
        for row in &lhs {
            let b = (row[d] * 64.0).floor().min(63.0) as usize;
            bins[b] += 1;
        }
        assert!(bins.iter().all(|&c| c == 1), "LHS dim {d} not stratified");
    }

    // Fail-closed: empty params, degenerate zero-variance output
    assert!(compute_sobol_indices(&[], 64, 1, 0, |_| Ok(1.0)).is_err());
    let const_rep = compute_sobol_indices(
        &[UqParameterSpec {
            name: "u".into(),
            distribution: InputDistribution::Uniform { lo: -PI, hi: PI },
        }],
        32,
        42,
        20,
        |_| Ok(5.0),
    )
    .unwrap();
    assert!(const_rep.degenerate_zero_variance);
    assert_eq!(const_rep.variance, 0.0);
    assert_eq!(const_rep.parameters[0].failure_attribution_pct, 0.0);
}
