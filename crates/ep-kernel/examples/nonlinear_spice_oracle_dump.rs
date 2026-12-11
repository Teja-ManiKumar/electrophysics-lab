//! Track 6A — Read-only Hostile Nonlinear SPICE Oracle Dump.
//!
//! Emits JSON on stdout containing:
//! - 6 nonlinear DC operating-point cases (Shockley diode, 5.1 V Zener breakdown,
//!   2N2222 active amp, 2N2222 deep saturation, BJT diff pair, hierarchical .SUBCKT)
//! - 4 stiff / hard-switching TR-BDF2 .TRAN cases (1e6x stiff RC, half-wave
//!   rectifier ripple, PWL diode clipper, inductive BJT flyback switch)
//! - 4 fail-closed DC topology diagnostics (floating island, floating MOSFET gate,
//!   ideal voltage-source loop, valid circuit)
//!
//! Every case embeds its exact SPICE `.cir` deck so the live `ngspice -b` harness
//! (`scripts/v4-oracles/ngspice-nonlinear-differential.mjs`) executes the identical
//! circuit with zero parallel copy drift.
//!
//! Usage: `cargo run --locked -p ep-kernel --example nonlinear_spice_oracle_dump`

use ep_circuit::{
    expand_subcircuits, kcl_max_residual, parse_spice, run_spice_tran_exact, solve_dc,
    validate_dc_topology, BjtParams, MosfetParams, MosfetType, Netlist, SolveOptions,
};
use ep_core::admission::AdmissionController;
use ep_core::ProvenanceBadge;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn dump_dc_case(
    id: &str,
    title: &str,
    spice_deck: &str,
    probe_nodes: &[&str],
    tol_v: f64,
    force_no_source_step: bool,
) -> Value {
    let expanded = expand_subcircuits(spice_deck)
        .unwrap_or_else(|e| panic!("Track 6A DC case '{id}' .SUBCKT expand failed: {e}"));
    let nl = parse_spice(&expanded)
        .unwrap_or_else(|e| panic!("Track 6A DC case '{id}' parse failed: {e}"));

    let topo = validate_dc_topology(&nl);
    assert!(
        topo.valid,
        "Track 6A DC case '{id}' failed topology validation: {topo:?}"
    );

    let opts = SolveOptions {
        max_newton_steps: if force_no_source_step { 25 } else { 80 },
        max_step: 1.0,
        tolerance: 1e-10,
        source_stepping: !force_no_source_step,
        gmin: 1e-12,
        condition: None,
    };
    let adm = AdmissionController::new();
    let sol = solve_dc(&nl, &opts, &adm)
        .unwrap_or_else(|e| panic!("Track 6A DC case '{id}' solve error: {e}"));
    assert!(
        sol.converged,
        "Track 6A DC case '{id}' did not converge (residual={:.3e})",
        sol.residual_norm
    );
    let kcl = kcl_max_residual(&nl, &sol);
    assert!(
        kcl < 1e-8,
        "Track 6A DC case '{id}' KCL residual too large: {kcl:.3e}"
    );

    let mut probed = BTreeMap::new();
    for &node in probe_nodes {
        let idx = nl
            .node_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(node))
            .unwrap_or_else(|| panic!("probe node '{node}' missing in case '{id}'"));
        probed.insert(node.to_string(), sol.node_voltages[idx]);
    }

    json!({
        "id": id,
        "title": title,
        "kind": "dc",
        "spiceDeck": spice_deck,
        "probeNodes": probe_nodes,
        "toleranceV": tol_v,
        "epCircuit": {
            "converged": sol.converged,
            "iterations": sol.iterations,
            "escalated": sol.escalated,
            "residualNorm": sol.residual_norm,
            "kclMaxResidual": kcl,
            "nodeVoltages": probed
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn dump_tran_case(
    id: &str,
    title: &str,
    spice_deck: &str,
    probe_nodes: &[&str],
    t_stop_s: f64,
    dt_s: f64,
    rmse_tol_v: f64,
    peak_tol_v: f64,
    l_stability_node: Option<(&str, f64, f64)>,
) -> Value {
    let rep = run_spice_tran_exact(spice_deck, probe_nodes, t_stop_s, dt_s)
        .unwrap_or_else(|e| panic!("Track 6A TRAN case '{id}' failed: {e}"));

    assert!(
        rep.max_residual_norm < 1e-8,
        "Track 6A TRAN case '{id}' max residual too high: {:.3e}",
        rep.max_residual_norm
    );

    let l_stab_json = match l_stability_node {
        Some((node, min_v, max_v)) => json!({ "node": node, "minV": min_v, "maxV": max_v }),
        None => Value::Null,
    };

    json!({
        "id": id,
        "title": title,
        "kind": "tran",
        "spiceDeck": spice_deck,
        "probeNodes": probe_nodes,
        "tStopS": t_stop_s,
        "dtS": rep.dt_s,
        "rmseToleranceV": rmse_tol_v,
        "peakToleranceV": peak_tol_v,
        "lStabilityBounds": l_stab_json,
        "epCircuit": {
            "method": rep.method,
            "substepSplits": rep.substep_splits,
            "beFallbacks": rep.be_fallbacks,
            "maxResidualNorm": rep.max_residual_norm,
            "timesS": rep.times_s,
            "nodeWaveforms": rep.node_waveforms
        }
    })
}

fn run_topology_diagnostics() -> Vec<Value> {
    // 1. Floating resistor island
    let mut nl_island = Netlist::new(&["0", "vcc", "a", "b"]);
    nl_island.add_v_source("vcc", "0", 5.0, "V1");
    nl_island.add_resistor("vcc", "0", 1_000.0, "R1");
    nl_island.add_resistor("a", "b", 10_000.0, "R_iso");
    let r_island = validate_dc_topology(&nl_island);

    // 2. Floating MOSFET gate
    let mut nl_gate = Netlist::new(&["0", "vdd", "out", "g_float"]);
    nl_gate.add_v_source("vdd", "0", 1.8, "VDD");
    nl_gate.add_resistor("vdd", "out", 1_000.0, "RD");
    nl_gate.add_mosfet(
        "M1",
        "g_float",
        "out",
        "0",
        MosfetParams::square_law(MosfetType::N, 0.45, 2e-4, 0.02),
    );
    let r_gate = validate_dc_topology(&nl_gate);

    // 3. Ideal voltage-source loop
    let mut nl_loop = Netlist::new(&["0", "vdd"]);
    nl_loop.add_v_source("vdd", "0", 5.0, "V1");
    nl_loop.add_v_source("vdd", "0", 3.3, "V2");
    let r_loop = validate_dc_topology(&nl_loop);

    // 4. Valid 2N2222 amplifier
    let mut nl_ok = Netlist::new(&["0", "vcc", "b", "c", "e"]);
    nl_ok.add_v_source("vcc", "0", 12.0, "VCC");
    nl_ok.add_resistor("vcc", "b", 33_000.0, "R1");
    nl_ok.add_resistor("b", "0", 10_000.0, "R2");
    nl_ok.add_resistor("vcc", "c", 2_200.0, "RC");
    nl_ok.add_resistor("e", "0", 1_000.0, "RE");
    nl_ok.add_bjt("Q1", "b", "c", "e", BjtParams::npn_2n2222());
    let r_ok = validate_dc_topology(&nl_ok);

    vec![
        json!({
            "id": "topo-floating-island",
            "expectValid": false,
            "valid": r_island.valid,
            "floatingNodes": r_island.floating_nodes,
            "vsourceLoops": r_island.vsource_loops
        }),
        json!({
            "id": "topo-floating-mosfet-gate",
            "expectValid": false,
            "valid": r_gate.valid,
            "floatingNodes": r_gate.floating_nodes,
            "vsourceLoops": r_gate.vsource_loops
        }),
        json!({
            "id": "topo-vsource-loop",
            "expectValid": false,
            "valid": r_loop.valid,
            "floatingNodes": r_loop.floating_nodes,
            "vsourceLoops": r_loop.vsource_loops
        }),
        json!({
            "id": "topo-valid-bjt-amp",
            "expectValid": true,
            "valid": r_ok.valid,
            "floatingNodes": r_ok.floating_nodes,
            "vsourceLoops": r_ok.vsource_loops
        }),
    ]
}

fn main() {
    let cases = vec![
        // 1. Shockley 1N4148 diode clamp
        dump_dc_case(
            "dc-1n4148-clamp",
            "1N4148 Shockley Diode Forward Clamp",
            "\
* 1N4148 forward diode clamp
V1 in 0 DC 5
R1 in out 1k
R2 out 0 2.2k
D1 out 0 D1N4148
.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)
.end
",
            &["out"],
            1e-3,
            false,
        ),
        // 2. 5.1 V Zener breakdown shunt regulator (also exercises Track 6A continuation)
        dump_dc_case(
            "dc-zener-5v1-regulator",
            "5.1 V Zener Reverse-Breakdown Shunt Regulator",
            "\
* 5.1 V Zener shunt regulator
VIN vin 0 DC 12
RS vin vout 330
RL vout 0 1k
DZ1 0 vout DZ5V1
.model DZ5V1 D(IS=1e-14 N=1.0 RS=5.0 BV=5.1 IBV=1e-3)
.end
",
            &["vout"],
            8e-3,
            true,
        ),
        // 3. 2N2222 NPN active-region common-emitter amplifier
        dump_dc_case(
            "dc-bjt-2n2222-active",
            "2N2222 NPN Voltage-Divider Common-Emitter Amplifier",
            "\
* 2N2222 active common-emitter bias
VCC vcc 0 DC 12
R1 vcc b 33k
R2 b 0 10k
RC vcc c 2.2k
RE e 0 1k
Q1 c b e Q2N2222
.model Q2N2222 NPN(IS=1.434e-14 BF=200 BR=6 VAF=74)
.end
",
            &["b", "c", "e"],
            15e-3,
            false,
        ),
        // 4. 2N2222 NPN hard saturation switch (both BE and BC junctions forward-biased)
        dump_dc_case(
            "dc-bjt-2n2222-saturated",
            "2N2222 NPN Hard-Saturation Switch",
            "\
* 2N2222 deep saturation
VCC vcc 0 DC 5
VIN in 0 DC 5
RB in base 2.2k
RC vcc col 220
Q1 col base 0 Q2N2222
.model Q2N2222 NPN(IS=1.434e-14 BF=200 BR=6 VAF=74)
.end
",
            &["base", "col"],
            10e-3,
            false,
        ),
        // 5. 2N2222 NPN differential pair with 40 mV input offset
        dump_dc_case(
            "dc-bjt-diff-pair",
            "2N2222 NPN Long-Tailed Differential Pair",
            "\
* Matched 2N2222 differential pair
VCC vcc 0 DC 10
VIN1 b1 0 DC 2.02
VIN2 b2 0 DC 1.98
RC1 vcc c1 2.2k
RC2 vcc c2 2.2k
RTAIL tail 0 4.7k
Q1 c1 b1 tail Q2N2222
Q2 c2 b2 tail Q2N2222
.model Q2N2222 NPN(IS=1.434e-14 BF=200 BR=6 VAF=74)
.end
",
            &["c1", "c2", "tail"],
            20e-3,
            false,
        ),
        // 6. Hierarchical .SUBCKT dual-stage diode limiter
        dump_dc_case(
            "dc-subckt-diode-limiter",
            "Hierarchical .SUBCKT Dual-Stage Diode Limiter",
            "\
* Hierarchical subcircuit diode limiter
.subckt dstage inp outp gndp
Rser inp outp 1k
Rshunt outp gndp 4.7k
Dclmp outp gndp D1N4148
.ends
V1 in 0 DC 5
X1 in mid 0 dstage
X2 mid out 0 dstage
.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)
.end
",
            &["mid", "out"],
            2e-3,
            false,
        ),
        // 7. Stiff 1e6x time-constant ratio RC network (L-stability benchmark)
        dump_tran_case(
            "tran-stiff-rc-1e6",
            "Stiff 1e6x Time-Constant Ratio RC Network (TR-BDF2 L-Stability)",
            "\
* Stiff 1e6x RC network (tau1=10ns, tau2=10ms)
V1 in 0 PULSE(0 5 10u 100n 100n 5m 10m)
R1 in n1 10
C1 n1 0 1n
R2 n1 out 100k
C2 out 0 100n
.end
",
            &["n1", "out"],
            5e-3,
            25e-6,
            15e-3,
            25e-3,
            Some(("n1", -1e-4, 5.02)),
        ),
        // 8. Half-wave 1N4148 rectifier with capacitive ripple filter
        dump_tran_case(
            "tran-halfwave-rectifier",
            "1 kHz 1N4148 Half-Wave Rectifier with 47 uF Ripple Filter",
            "\
* Half-wave rectifier with filter capacitor
VIN in 0 SIN(0 10 1k)
D1 in out D1N4148
C1 out 0 47u
RL out 0 1k
.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)
.end
",
            &["out"],
            4e-3,
            20e-6,
            30e-3,
            40e-3,
            None,
        ),
        // 9. PWL asymmetric dual-diode clipper (SPICE breakpoint table + bidirectional conduction)
        dump_tran_case(
            "tran-pwl-diode-clipper",
            "PWL-Driven Asymmetric Dual-Diode RC Clipper",
            "\
* PWL dual-diode clipper
V1 in 0 PWL(0 0 200u 4 600u 4 1m -4 1.4m -4 2m 0)
R1 in out 1k
C1 out 0 22n
Dpos out 0 D1N4148
Dneg 0 out D1N4148
.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)
.end
",
            &["out"],
            2e-3,
            10e-6,
            25e-3,
            35e-3,
            None,
        ),
        // 10. Hard-switching BJT inductive load with 1N4148 freewheeling flyback diode
        dump_tran_case(
            "tran-bjt-flyback-switch",
            "10 kHz 2N2222 Inductive Flyback Switch with 1N4148 Clamp",
            "\
* BJT inductive load with 1N4148 flyback clamp
VCC vcc 0 DC 5
VIN in 0 PULSE(0 5 10u 1u 1u 50u 100u)
RB in base 2.2k
Q1 col base 0 Q2N2222
Rload vcc mid 100
Lload mid col 1m
Dfly col vcc D1N4148
.model Q2N2222 NPN(IS=1.434e-14 BF=200 BR=6 VAF=74)
.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)
.end
",
            &["col", "base"],
            200e-6,
            1e-6,
            90e-3,
            80e-3,
            None,
        ),
    ];

    let payload = json!({
        "format": "invention-lab/track6a-nonlinear-spice-oracle/1",
        "provenance": ProvenanceBadge::SimulatedArchitecturalModel,
        "temperatureK": 300.0,
        "cases": cases,
        "topologyChecks": run_topology_diagnostics()
    });

    println!(
        "{}",
        serde_json::to_string_pretty(&payload).expect("serialize Track 6A oracle dump")
    );
}
