//! v8.0 Phase 2 — Pure-Rust Static Timing Analysis (STA) & Dynamic Setup/Hold Checker.
//! 1 simulation tick = 1 ps nominal. Zero third-party dependencies.

use crate::components::ComponentKind;
use crate::engine::{Block, EventRecord, LogicDiagram, RunResult};
use crate::value::LogicValue;
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TimingViolationKind {
    Setup,
    Hold,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingViolation {
    pub kind: TimingViolationKind,
    pub block_id: String,
    pub port_id: String,
    pub clk_time_ps: u64,
    pub data_time_ps: u64,
    pub required_ps: u64,
    pub actual_ps: u64,
    /// Negative slack indicates the magnitude of the timing failure in ps.
    pub slack_ps: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicTimingReport {
    pub clean: bool,
    pub rising_edges_checked: u64,
    pub violations: Vec<TimingViolation>,
}

/// Replay a simulated `RunResult::events` stream and verify setup & hold margins
/// on every rising clock edge of every clocked sequential element.
pub fn check_dynamic_timing(diagram: &LogicDiagram, result: &RunResult) -> DynamicTimingReport {
    let blocks: HashMap<&str, &Block> = diagram
        .blocks
        .iter()
        .map(|b| (b.id.as_str(), b))
        .collect();
    let max_digit = diagram.radix.max_digit();

    let mut last_clk: HashMap<String, LogicValue> = HashMap::new();
    let mut last_rising_edge: HashMap<String, u64> = HashMap::new();
    let mut last_data_change: HashMap<(String, String), u64> = HashMap::new();

    for b in &diagram.blocks {
        if b.kind.is_edge_clocked() {
            last_clk.insert(b.id.clone(), LogicValue::Digit(0));
        }
    }

    let mut violations = Vec::new();
    let mut rising_edges_checked = 0u64;

    for ev in &result.events {
        let EventRecord::Input {
            time,
            block_id,
            port_id,
            value,
            ..
        } = ev
        else {
            continue;
        };

        let Some(&blk) = blocks.get(block_id.as_str()) else {
            continue;
        };
        if !blk.kind.is_edge_clocked() {
            continue;
        }

        if port_id == "clk" {
            let prev = last_clk
                .get(block_id)
                .copied()
                .unwrap_or(LogicValue::Digit(0));
            let rising = prev == LogicValue::Digit(0) && *value == LogicValue::Digit(max_digit);
            last_clk.insert(block_id.clone(), *value);

            if rising {
                rising_edges_checked += 1;
                let t_setup = blk.params.t_setup;
                for &dport in blk.kind.data_input_ports() {
                    if let Some(&t_data) = last_data_change.get(&(block_id.clone(), dport.to_string())) {
                        if t_data <= *time {
                            let actual = *time - t_data;
                            if actual < t_setup {
                                violations.push(TimingViolation {
                                    kind: TimingViolationKind::Setup,
                                    block_id: block_id.clone(),
                                    port_id: dport.to_string(),
                                    clk_time_ps: *time,
                                    data_time_ps: t_data,
                                    required_ps: t_setup,
                                    actual_ps: actual,
                                    slack_ps: actual as i64 - t_setup as i64,
                                });
                            }
                        }
                    }
                }
                last_rising_edge.insert(block_id.clone(), *time);
            }
        } else if blk.kind.data_input_ports().contains(&port_id.as_str()) {
            // Check hold violation against the most recent rising clock edge.
            if let Some(&t_clk) = last_rising_edge.get(block_id) {
                let t_hold = blk.params.t_hold;
                if *time >= t_clk && *time - t_clk < t_hold {
                    let actual = *time - t_clk;
                    violations.push(TimingViolation {
                        kind: TimingViolationKind::Hold,
                        block_id: block_id.clone(),
                        port_id: port_id.clone(),
                        clk_time_ps: t_clk,
                        data_time_ps: *time,
                        required_ps: t_hold,
                        actual_ps: actual,
                        slack_ps: actual as i64 - t_hold as i64,
                    });
                }
            }
            last_data_change.insert((block_id.clone(), port_id.clone()), *time);
        }
    }

    DynamicTimingReport {
        clean: violations.is_empty(),
        rising_edges_checked,
        violations,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingPath {
    pub launch_block: String,
    pub capture_block: String,
    pub capture_port: String,
    pub is_reg_to_reg: bool,
    pub launch_tco_ps: u64,
    pub combinational_ps: u64,
    pub capture_setup_ps: u64,
    pub capture_hold_ps: u64,
    pub total_required_ps: u64,
    pub blocks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaticTimingReport {
    pub clock_period_ps: Option<u64>,
    pub critical_path_ps: u64,
    pub critical_path_blocks: Vec<String>,
    pub min_reg_to_reg_arrival_ps: Option<u64>,
    pub f_max_mhz: Option<f64>,
    pub setup_slack_ps: Option<i64>,
    pub hold_slack_ps: Option<i64>,
    pub timing_met: bool,
    pub paths_analyzed: usize,
}

/// Static Timing Analysis (STA) across all launch -> combinational cone -> capture paths.
pub fn analyze_static_timing(
    diagram: &LogicDiagram,
    override_clock_period_ps: Option<u64>,
) -> StaticTimingReport {
    let clock_period_ps = override_clock_period_ps.or_else(|| {
        diagram
            .blocks
            .iter()
            .find(|b| b.kind == ComponentKind::Clock)
            .map(|b| b.params.period.max(2))
    });

    let blocks: HashMap<&str, &Block> = diagram
        .blocks
        .iter()
        .map(|b| (b.id.as_str(), b))
        .collect();

    let mut fanout: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for w in &diagram.wires {
        fanout
            .entry(w.from.block.as_str())
            .or_default()
            .push((w.to.block.as_str(), w.to.port.as_str()));
    }

    let mut all_paths: Vec<TimingPath> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn dfs<'a>(
        launch: &'a Block,
        curr: &'a Block,
        comb_ps: u64,
        chain: &mut Vec<String>,
        blocks: &HashMap<&'a str, &'a Block>,
        fanout: &HashMap<&'a str, Vec<(&'a str, &'a str)>>,
        out: &mut Vec<TimingPath>,
    ) {
        let Some(edges) = fanout.get(curr.id.as_str()) else {
            return;
        };
        for &(next_id, next_port) in edges {
            let Some(&next_blk) = blocks.get(next_id) else {
                continue;
            };
            if next_blk.kind.is_edge_clocked() {
                if !next_blk.kind.data_input_ports().contains(&next_port) {
                    continue; // ignore clock / async reset wiring for synchronous data STA
                }
                let launch_tco = if launch.kind.is_edge_clocked() {
                    launch.params.tco
                } else {
                    0
                };
                let setup = next_blk.params.t_setup;
                let hold = next_blk.params.t_hold;
                let mut path_blocks = chain.clone();
                path_blocks.push(next_blk.id.clone());
                out.push(TimingPath {
                    launch_block: launch.id.clone(),
                    capture_block: next_blk.id.clone(),
                    capture_port: next_port.to_string(),
                    is_reg_to_reg: launch.kind.is_edge_clocked(),
                    launch_tco_ps: launch_tco,
                    combinational_ps: comb_ps,
                    capture_setup_ps: setup,
                    capture_hold_ps: hold,
                    total_required_ps: launch_tco + comb_ps + setup,
                    blocks: path_blocks,
                });
            } else if next_blk.kind == ComponentKind::Probe {
                let launch_tco = if launch.kind.is_edge_clocked() {
                    launch.params.tco
                } else {
                    0
                };
                let mut path_blocks = chain.clone();
                path_blocks.push(next_blk.id.clone());
                out.push(TimingPath {
                    launch_block: launch.id.clone(),
                    capture_block: next_blk.id.clone(),
                    capture_port: next_port.to_string(),
                    is_reg_to_reg: false,
                    launch_tco_ps: launch_tco,
                    combinational_ps: comb_ps,
                    capture_setup_ps: 0,
                    capture_hold_ps: 0,
                    total_required_ps: launch_tco + comb_ps,
                    blocks: path_blocks,
                });
            } else {
                // Combinational stage — prevent combinational feedback infinite loops.
                if chain.iter().any(|id| id == &next_blk.id) {
                    continue;
                }
                chain.push(next_blk.id.clone());
                dfs(
                    launch,
                    next_blk,
                    comb_ps + next_blk.params.delay,
                    chain,
                    blocks,
                    fanout,
                    out,
                );
                chain.pop();
            }
        }
    }

    for blk in &diagram.blocks {
        if blk.kind.is_edge_clocked()
            || matches!(blk.kind, ComponentKind::In | ComponentKind::Const)
        {
            let mut chain = vec![blk.id.clone()];
            dfs(blk, blk, 0, &mut chain, &blocks, &fanout, &mut all_paths);
        }
    }

    let reg_paths: Vec<&TimingPath> = all_paths.iter().filter(|p| p.is_reg_to_reg).collect();
    let crit_pool: Vec<&TimingPath> = if !reg_paths.is_empty() {
        reg_paths.clone()
    } else {
        all_paths.iter().collect()
    };

    let worst = crit_pool
        .iter()
        .copied()
        .max_by_key(|p| p.total_required_ps);

    let (critical_path_ps, critical_path_blocks) = match worst {
        Some(p) => (p.total_required_ps, p.blocks.clone()),
        None => (0, Vec::new()),
    };

    let f_max_mhz = if critical_path_ps > 0 {
        Some(1.0e6 / (critical_path_ps as f64))
    } else {
        None
    };

    let setup_slack_ps = clock_period_ps.map(|period| period as i64 - critical_path_ps as i64);

    let (min_reg_to_reg_arrival_ps, hold_slack_ps) = if !reg_paths.is_empty() {
        let worst_hold = reg_paths
            .iter()
            .map(|p| {
                let arrival = p.launch_tco_ps + p.combinational_ps;
                (arrival, arrival as i64 - p.capture_hold_ps as i64)
            })
            .min_by_key(|&(_, slack)| slack)
            .unwrap();
        (Some(worst_hold.0), Some(worst_hold.1))
    } else {
        (None, None)
    };

    let timing_met =
        setup_slack_ps.map(|s| s >= 0).unwrap_or(true) && hold_slack_ps.map(|s| s >= 0).unwrap_or(true);

    StaticTimingReport {
        clock_period_ps,
        critical_path_ps,
        critical_path_blocks,
        min_reg_to_reg_arrival_ps,
        f_max_mhz,
        setup_slack_ps,
        hold_slack_ps,
        timing_met,
        paths_analyzed: all_paths.len(),
    }
}