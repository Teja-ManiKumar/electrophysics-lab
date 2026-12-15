//! Wave 10B (#183) — SHA-256 Sealed Industrial SPICE Convergence & 1,000+ Node
//! Sparse LU Differential Oracle Dump (verified against live `ngspice -b` in CI).
//!
//! Emits a sealed JSON envelope (`ep-spice-wave10b-ngspice-oracle/1`) containing:
//! 1. `dc-1050-node-diode-ladder`: 1,050-node nonlinear 1N4148 diode-clamped ladder
//! 2. `dc-1024-node-2d-diode-mesh`: 32x32 (1,024-node) 2D nonlinear diode power grid
//! 3. `dc-subckt-params-diode-chain`: `.SUBCKT ... PARAMS:` + `+` continuations + 1N4148
//! 4. `tran-adaptive-pulse-rc-stiff`: Bank-Coughran LTE adaptive TR-BDF2 on PULSE RC
//! 5. `tran-adaptive-rectifier-ripple`: Adaptive TR-BDF2 on 1N4148 half-wave rectifier
//! 6. `tran-adaptive-pwl-diode-clipper`: Adaptive TR-BDF2 on hard-switching PWL clipper
//!
//! Usage:
//!   cargo run --locked --release -p ep-kernel --example wave10b_spice_oracle_dump

use ep_circuit::{
    kcl_max_residual, parse_spice, run_spice_tran_adaptive, solve_dc_batch, validate_dc_topology,
    AdaptiveTranOptions, SolveOptions,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;

fn build_1050_node_diode_ladder_deck() -> String {
    let mut s = String::with_capacity(64 * 1024);
    writeln!(
        s,
        "* Wave 10B: 1,050-node nonlinear 1N4148 diode-clamped ladder"
    )
    .unwrap();
    writeln!(s, "Vin n0 0 DC 5").unwrap();
    for k in 0..1050usize {
        writeln!(s, "Rs{k} n{k} n{} 10", k + 1).unwrap();
        if k % 5 == 0 {
            writeln!(s, "D{k} n{} 0 D1N4148", k + 1).unwrap();
        }
        writeln!(s, "Rg{k} n{} 0 2k", k + 1).unwrap();
    }
    writeln!(s, ".model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)").unwrap();
    writeln!(s, ".end").unwrap();
    s
}

fn build_1024_node_2d_diode_mesh_deck() -> String {
    let side = 32usize;
    let mut s = String::with_capacity(96 * 1024);
    writeln!(
        s,
        "* Wave 10B: 32x32 (1,024-node) 2D nonlinear diode power-grid mesh"
    )
    .unwrap();
    writeln!(s, "Vdd g_0_0 0 DC 3.3").unwrap();
    for y in 0..side {
        for x in 0..side {
            if x + 1 < side {
                writeln!(s, "Rx_{x}_{y} g_{x}_{y} g_{}_{y} 2", x + 1).unwrap();
            }
            if y + 1 < side {
                writeln!(s, "Ry_{x}_{y} g_{x}_{y} g_{x}_{} 2", y + 1).unwrap();
            }
            if (x + y) % 8 == 0 && !(x == 0 && y == 0) {
                writeln!(s, "D_{x}_{y} g_{x}_{y} 0 D1N4148").unwrap();
            }
            if x == side - 1 && y == side - 1 {
                writeln!(s, "Rsink g_{x}_{y} 0 50").unwrap();
            }
        }
    }
    writeln!(s, ".model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)").unwrap();
    writeln!(s, ".end").unwrap();
    s
}

fn dump_dc_batch_case(
    id: &str,
    title: &str,
    spice_deck: String,
    probe_nodes: &[&str],
    tol_v: f64,
) -> Value {
    let nl = parse_spice(&spice_deck)
        .unwrap_or_else(|e| panic!("Wave 10B DC case '{id}' parse failed: {e}"));
    let topo = validate_dc_topology(&nl);
    assert!(
        topo.valid,
        "Wave 10B DC case '{id}' topology invalid: {topo:?}"
    );

    let opts = SolveOptions {
        tolerance: 1e-10,
        gmin: 1e-12,
        ..SolveOptions::default()
    };
    let (sol, info) = solve_dc_batch(&nl, &opts)
        .unwrap_or_else(|e| panic!("Wave 10B DC case '{id}' solve error: {e}"));
    assert!(
        sol.converged,
        "Wave 10B DC case '{id}' did not converge (residual={:.3e})",
        sol.residual_norm
    );
    let kcl = kcl_max_residual(&nl, &sol);
    assert!(
        kcl < 1e-8,
        "Wave 10B DC case '{id}' KCL residual too large: {kcl:.3e}"
    );

    let mut probed = BTreeMap::new();
    for &node in probe_nodes {
        let idx = nl
            .node_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(node))
            .unwrap_or_else(|| panic!("probe node '{node}' missing in '{id}'"));
        probed.insert(node.to_string(), sol.node_voltages[idx]);
    }

    json!({
        "id": id,
        "title": title,
        "kind": "dc_batch",
        "spiceDeck": spice_deck,
        "probeNodes": probe_nodes,
        "toleranceV": tol_v,
        "epCircuit": {
            "converged": sol.converged,
            "nodeCount": nl.n_nodes(),
            "elementCount": nl.elements.len(),
            "kclMaxResidualA": kcl,
            "residualNorm": sol.residual_norm,
            "homotopy": info,
            "nodeVoltages": probed,
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn dump_adaptive_tran_case(
    id: &str,
    title: &str,
    spice_deck: &str,
    probe_nodes: &[&str],
    t_stop_s: f64,
    h_max_s: f64,
    rmse_tol_v: f64,
    max_abs_tol_v: f64,
) -> Value {
    let cfg = AdaptiveTranOptions::standard(t_stop_s, h_max_s);
    let rep = run_spice_tran_adaptive(spice_deck, probe_nodes, &cfg)
        .unwrap_or_else(|e| panic!("Wave 10B adaptive TRAN case '{id}' failed: {e}"));
    assert!(
        rep.max_residual_norm < 1e-8,
        "Wave 10B TRAN case '{id}' residual={:.3e}",
        rep.max_residual_norm
    );

    json!({
        "id": id,
        "title": title,
        "kind": "tran_adaptive",
        "spiceDeck": spice_deck,
        "probeNodes": probe_nodes,
        "tStopS": t_stop_s,
        "hMaxS": h_max_s,
        "rmseTolV": rmse_tol_v,
        "maxAbsTolV": max_abs_tol_v,
        "epCircuit": rep,
    })
}

fn main() {
    let subckt_params_deck = "\
* Wave 10B: .SUBCKT PARAMS: + continuation lines + nonlinear diode chain
.subckt dstage inp outp gndp params:
+ rser=1k rshunt=4.7k
Rser inp outp {rser}
Rshunt outp gndp {rshunt}
Dclmp outp gndp D1N4148
.ends
V1 in 0 DC 5
X1 in mid1 0 dstage rser=820 rshunt=3.3k
X2 mid1 mid2 0 dstage rser=1.2k rshunt=5.6k
X3 mid2 out 0 dstage
.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)
.end
"
    .to_string();

    let pulse_rc_deck = "\
* Wave 10B: Adaptive TR-BDF2 LTE + PULSE breakpoint landing
Vin in 0 PULSE(0 5 100u 1u 1u 2m 5m)
R1 in out 1k
C1 out 0 1u
.end
";

    let rectifier_deck = "\
* Wave 10B: Adaptive TR-BDF2 LTE on 1N4148 half-wave rectifier
Vin in 0 SIN(0 5 1000)
D1 in out D1N4148
Rload out 0 1k
Cfilt out 0 4.7u
.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)
.end
";

    let pwl_clipper_deck = "\
* Wave 10B: Adaptive TR-BDF2 LTE on PWL diode clipper
Vin in 0 PWL(0 0 100u 5 200u 5 300u -2 500u 0)
Rser in out 1k
D1 out 0 D1N4148
Cpar out 0 100n
.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)
.end
";

    let payload = json!({
        "cases": [
            dump_dc_batch_case(
                "dc-1050-node-diode-ladder",
                "1,050-Node Nonlinear 1N4148 Diode-Clamped Ladder (Sparse LU)",
                build_1050_node_diode_ladder_deck(),
                &["n1", "n100", "n500", "n1050"],
                2e-3,
            ),
            dump_dc_batch_case(
                "dc-1024-node-2d-diode-mesh",
                "32x32 (1,024-Node) 2D Nonlinear Diode Power-Grid Mesh (Sparse LU)",
                build_1024_node_2d_diode_mesh_deck(),
                &["g_0_0", "g_8_8", "g_16_16", "g_31_31"],
                2e-3,
            ),
            dump_dc_batch_case(
                "dc-subckt-params-diode-chain",
                "Hierarchical .SUBCKT PARAMS: + Continuation Line Diode Chain",
                subckt_params_deck,
                &["mid1", "mid2", "out"],
                2e-3,
            ),
            dump_adaptive_tran_case(
                "tran-adaptive-pulse-rc-stiff",
                "Adaptive TR-BDF2 LTE PULSE RC Step with Exact Breakpoints",
                pulse_rc_deck,
                &["out"],
                1.5e-3,
                5e-5,
                0.025,
                0.10,
            ),
            dump_adaptive_tran_case(
                "tran-adaptive-rectifier-ripple",
                "Adaptive TR-BDF2 LTE 1N4148 Half-Wave Rectifier Ripple",
                rectifier_deck,
                &["out"],
                3.0e-3,
                2e-5,
                0.035,
                0.14,
            ),
            dump_adaptive_tran_case(
                "tran-adaptive-pwl-diode-clipper",
                "Adaptive TR-BDF2 LTE Hard-Switching PWL Diode Clipper",
                pwl_clipper_deck,
                &["out"],
                5.0e-4,
                1e-5,
                0.025,
                0.10,
            ),
        ]
    });

    let payload_json = serde_json::to_string(&payload).expect("serialize payload");
    let mut hasher = Sha256::new();
    hasher.update(payload_json.as_bytes());
    let sha_hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    let envelope = json!({
        "schema": "ep-spice-wave10b-ngspice-oracle/1",
        "crateName": "ep-circuit",
        "payloadJson": payload_json,
        "payloadSha256": sha_hex,
    });
    println!(
        "{}",
        serde_json::to_string(&envelope).expect("serialize envelope")
    );
}
