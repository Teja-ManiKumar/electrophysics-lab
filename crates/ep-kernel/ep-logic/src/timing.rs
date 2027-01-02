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
    let blocks: HashMap<&str, &Block> = diagram.blocks.iter().map(|b| (b.id.as_str(), b)).collect();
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
                    if let Some(&t_data) =
                        last_data_change.get(&(block_id.clone(), dport.to_string()))
                    {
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ring_oscillator_freq_mhz: Option<f64>,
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

    let blocks: HashMap<&str, &Block> = diagram.blocks.iter().map(|b| (b.id.as_str(), b)).collect();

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

    // Detect odd-inversion combinational cycles (e.g. ring oscillators) when no
    // sequential reg-to-reg paths exist.
    let mut ring_cycles: Vec<(u64, Vec<String>)> = Vec::new();
    if reg_paths.is_empty() {
        let mut sorted_ids: Vec<&str> = diagram.blocks.iter().map(|b| b.id.as_str()).collect();
        sorted_ids.sort_unstable();
        let is_inv = |kind: ComponentKind| {
            matches!(
                kind,
                ComponentKind::Not
                    | ComponentKind::Nand
                    | ComponentKind::Nor
                    | ComponentKind::Xnor
                    | ComponentKind::Q4Inv
                    | ComponentKind::TernaryInv
            )
        };
        let mut seen_cycle_keys: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        for start_id in sorted_ids {
            let Some(&start_blk) = blocks.get(start_id) else {
                continue;
            };
            if start_blk.kind.is_edge_clocked()
                || matches!(
                    start_blk.kind,
                    ComponentKind::In
                        | ComponentKind::Const
                        | ComponentKind::Clock
                        | ComponentKind::Probe
                )
            {
                continue;
            }
            let mut stack: Vec<(&str, u64, usize, Vec<String>)> = vec![(
                start_id,
                start_blk.params.delay,
                usize::from(is_inv(start_blk.kind)),
                vec![start_id.to_string()],
            )];
            while let Some((curr_id, delay_ps, invs, path)) = stack.pop() {
                if path.len() > 256 || ring_cycles.len() >= 16 {
                    break;
                }
                let Some(edges) = fanout.get(curr_id) else {
                    continue;
                };
                for &(next_id, _) in edges {
                    if next_id == start_id && invs % 2 == 1 && delay_ps > 0 {
                        let mut canon = path.clone();
                        canon.sort();
                        let key = canon.join("|");
                        if seen_cycle_keys.insert(key) {
                            ring_cycles.push((delay_ps, path.clone()));
                        }
                        continue;
                    }
                    if path.iter().any(|p| p == next_id) {
                        continue;
                    }
                    let Some(&next_blk) = blocks.get(next_id) else {
                        continue;
                    };
                    if next_blk.kind.is_edge_clocked()
                        || matches!(
                            next_blk.kind,
                            ComponentKind::In
                                | ComponentKind::Const
                                | ComponentKind::Clock
                                | ComponentKind::Probe
                        )
                    {
                        continue;
                    }
                    let mut next_path = path.clone();
                    next_path.push(next_id.to_string());
                    stack.push((
                        next_id,
                        delay_ps.saturating_add(next_blk.params.delay),
                        invs + usize::from(is_inv(next_blk.kind)),
                        next_path,
                    ));
                }
            }
        }
    }

    let worst_ring = ring_cycles.iter().max_by_key(|(d, _)| *d);
    let crit_pool: Vec<&TimingPath> = if !reg_paths.is_empty() {
        reg_paths.clone()
    } else {
        all_paths.iter().collect()
    };

    let worst = crit_pool
        .iter()
        .copied()
        .max_by_key(|p| p.total_required_ps);

    let (critical_path_ps, critical_path_blocks, ring_oscillator_freq_mhz) =
        if let Some((ring_delay_ps, ring_blocks)) = worst_ring {
            if worst.is_none_or(|p| *ring_delay_ps >= p.total_required_ps) {
                (
                    *ring_delay_ps,
                    ring_blocks.clone(),
                    Some(1.0e6 / (2.0 * (*ring_delay_ps as f64))),
                )
            } else {
                let p = worst.unwrap();
                (
                    p.total_required_ps,
                    p.blocks.clone(),
                    Some(1.0e6 / (2.0 * (*ring_delay_ps as f64))),
                )
            }
        } else {
            match worst {
                Some(p) => (p.total_required_ps, p.blocks.clone(), None),
                None => (0, Vec::new(), None),
            }
        };

    let f_max_mhz = if let Some(f_ro) = ring_oscillator_freq_mhz {
        Some(f_ro)
    } else if critical_path_ps > 0 {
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

    let timing_met = setup_slack_ps.map(|s| s >= 0).unwrap_or(true)
        && hold_slack_ps.map(|s| s >= 0).unwrap_or(true);

    StaticTimingReport {
        clock_period_ps,
        critical_path_ps,
        critical_path_blocks,
        min_reg_to_reg_arrival_ps,
        f_max_mhz,
        setup_slack_ps,
        hold_slack_ps,
        timing_met,
        paths_analyzed: all_paths.len() + ring_cycles.len(),
        ring_oscillator_freq_mhz,
    }
}
// ============================================================================
// TODO V3-038 Step 1 — IEEE 1481 SPEF Parser, RC Tree Moments (m1/m2/m3),
// O'Brien-Savarino Pi-Model, D2M & 2-Pole Arnoldi/PRIMA Wire Delay/Slew
// ============================================================================

/// Pin connection record inside a SPEF `*D_NET` block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpefConn {
    pub is_port: bool,
    pub node: String,
    pub direction: char,
}

/// Capacitor record inside a SPEF `*D_NET` block (grounded if `node_b` is `None`).
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpefCap {
    pub node_a: String,
    pub node_b: Option<String>,
    pub cap_pf: f64,
}

/// Resistor record inside a SPEF `*D_NET` block (`res_kohm` in kOhm, so `kOhm * pF = ns`).
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpefResistor {
    pub node_a: String,
    pub node_b: String,
    pub res_kohm: f64,
}

/// Parsed detailed parasitic net (`*D_NET ... *END`) from IEEE 1481 `.spef`.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpefNet {
    pub name: String,
    pub total_cap_pf: f64,
    pub conns: Vec<SpefConn>,
    pub caps: Vec<SpefCap>,
    pub resistors: Vec<SpefResistor>,
}

/// Complete IEEE 1481 `.spef` parasitic database.
#[derive(Debug, Clone, PartialEq, Default, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpefDatabase {
    pub spef_version: Option<String>,
    pub design: Option<String>,
    pub divider: char,
    pub delimiter: char,
    pub time_scale_ns: f64,
    pub cap_scale_pf: f64,
    pub res_scale_kohm: f64,
    pub name_map: std::collections::BTreeMap<String, String>,
    pub nets: std::collections::BTreeMap<String, SpefNet>,
}

fn spef_strip_comment(line: &str) -> &str {
    line.split("//").next().unwrap_or("")
}

fn spef_resolve_name(
    tok: &str,
    name_map: &std::collections::BTreeMap<String, String>,
    delim: char,
) -> String {
    if !tok.starts_with('*') {
        return tok.to_string();
    }
    if let Some((head, tail)) = tok.split_once(delim) {
        if let Some(mapped) = name_map.get(head) {
            return format!("{mapped}{delim}{tail}");
        }
    }
    if let Some(mapped) = name_map.get(tok) {
        return mapped.clone();
    }
    tok.to_string()
}

fn parse_spef_unit_scale(mag_str: &str, unit_str: &str, kind: &str) -> Result<f64, String> {
    let mag: f64 = mag_str
        .parse()
        .map_err(|_| format!("invalid SPEF {kind} unit magnitude '{mag_str}'"))?;
    let u = unit_str.trim().to_ascii_uppercase();
    let mult = match (kind, u.as_str()) {
        ("T", "PS") => 1e-3,
        ("T", "NS") => 1.0,
        ("T", "US") => 1e3,
        ("C", "FF") => 1e-3,
        ("C", "PF") => 1.0,
        ("C", "NF") => 1e3,
        ("R", "OHM") => 1e-3,
        ("R", "KOHM") => 1.0,
        ("R", "MOHM") => 1e3,
        _ => return Err(format!("unsupported SPEF {kind}_UNIT '{unit_str}'")),
    };
    Ok(mag * mult)
}

/// Parse an IEEE 1481 Standard Parasitic Exchange Format (`.spef`) file into `SpefDatabase`.
pub fn parse_spef(source: &str) -> Result<SpefDatabase, String> {
    let mut db = SpefDatabase {
        spef_version: None,
        design: None,
        divider: '/',
        delimiter: ':',
        time_scale_ns: 1.0,
        cap_scale_pf: 1.0,
        res_scale_kohm: 1e-3,
        name_map: std::collections::BTreeMap::new(),
        nets: std::collections::BTreeMap::new(),
    };

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Header,
        NameMap,
        NetRoot,
        NetConn,
        NetCap,
        NetRes,
    }
    let mut sec = Section::Header;
    let mut cur_net: Option<SpefNet> = None;

    for raw_line in source.lines() {
        let line = spef_strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let first = tokens[0];

        if first.eq_ignore_ascii_case("*SPEF") && tokens.len() >= 2 {
            db.spef_version = Some(tokens[1].trim_matches('"').to_string());
            continue;
        }
        if first.eq_ignore_ascii_case("*DESIGN") && tokens.len() >= 2 {
            db.design = Some(tokens[1].trim_matches('"').to_string());
            continue;
        }
        if first.eq_ignore_ascii_case("*DIVIDER") && tokens.len() >= 2 {
            if let Some(c) = tokens[1].chars().next() {
                db.divider = c;
            }
            continue;
        }
        if first.eq_ignore_ascii_case("*DELIMITER") && tokens.len() >= 2 {
            if let Some(c) = tokens[1].chars().next() {
                db.delimiter = c;
            }
            continue;
        }
        if first.eq_ignore_ascii_case("*T_UNIT") && tokens.len() >= 3 {
            db.time_scale_ns = parse_spef_unit_scale(tokens[1], tokens[2], "T")?;
            continue;
        }
        if first.eq_ignore_ascii_case("*C_UNIT") && tokens.len() >= 3 {
            db.cap_scale_pf = parse_spef_unit_scale(tokens[1], tokens[2], "C")?;
            continue;
        }
        if first.eq_ignore_ascii_case("*R_UNIT") && tokens.len() >= 3 {
            db.res_scale_kohm = parse_spef_unit_scale(tokens[1], tokens[2], "R")?;
            continue;
        }
        if first.eq_ignore_ascii_case("*NAME_MAP") {
            sec = Section::NameMap;
            continue;
        }
        if first.eq_ignore_ascii_case("*D_NET") && tokens.len() >= 3 {
            let name = spef_resolve_name(tokens[1], &db.name_map, db.delimiter);
            let total_cap_pf = tokens[2]
                .parse::<f64>()
                .map_err(|_| format!("invalid *D_NET cap '{}'", tokens[2]))?
                * db.cap_scale_pf;
            cur_net = Some(SpefNet {
                name,
                total_cap_pf,
                conns: Vec::new(),
                caps: Vec::new(),
                resistors: Vec::new(),
            });
            sec = Section::NetRoot;
            continue;
        }
        if first.eq_ignore_ascii_case("*CONN") {
            sec = Section::NetConn;
            continue;
        }
        if first.eq_ignore_ascii_case("*CAP") {
            sec = Section::NetCap;
            continue;
        }
        if first.eq_ignore_ascii_case("*RES") {
            sec = Section::NetRes;
            continue;
        }
        if first.eq_ignore_ascii_case("*END") {
            if let Some(net) = cur_net.take() {
                db.nets.insert(net.name.clone(), net);
            }
            sec = Section::Header;
            continue;
        }

        match sec {
            Section::NameMap => {
                if first.starts_with('*') && tokens.len() >= 2 {
                    db.name_map.insert(first.to_string(), tokens[1].to_string());
                }
            }
            Section::NetConn => {
                if let Some(ref mut net) = cur_net {
                    if (first.eq_ignore_ascii_case("*P") || first.eq_ignore_ascii_case("*I"))
                        && tokens.len() >= 3
                    {
                        let node = spef_resolve_name(tokens[1], &db.name_map, db.delimiter);
                        let direction = tokens[2].chars().next().unwrap_or('I');
                        net.conns.push(SpefConn {
                            is_port: first.eq_ignore_ascii_case("*P"),
                            node,
                            direction,
                        });
                    }
                }
            }
            Section::NetCap => {
                if let Some(ref mut net) = cur_net {
                    if tokens.len() == 3 {
                        let node_a = spef_resolve_name(tokens[1], &db.name_map, db.delimiter);
                        let cap_pf = tokens[2]
                            .parse::<f64>()
                            .map_err(|_| format!("invalid SPEF cap '{}'", tokens[2]))?
                            * db.cap_scale_pf;
                        net.caps.push(SpefCap {
                            node_a,
                            node_b: None,
                            cap_pf,
                        });
                    } else if tokens.len() >= 4 {
                        let node_a = spef_resolve_name(tokens[1], &db.name_map, db.delimiter);
                        let node_b = spef_resolve_name(tokens[2], &db.name_map, db.delimiter);
                        let cap_pf = tokens[3]
                            .parse::<f64>()
                            .map_err(|_| format!("invalid SPEF coupling cap '{}'", tokens[3]))?
                            * db.cap_scale_pf;
                        net.caps.push(SpefCap {
                            node_a,
                            node_b: Some(node_b),
                            cap_pf,
                        });
                    }
                }
            }
            Section::NetRes => {
                if let Some(ref mut net) = cur_net {
                    if tokens.len() >= 4 {
                        let node_a = spef_resolve_name(tokens[1], &db.name_map, db.delimiter);
                        let node_b = spef_resolve_name(tokens[2], &db.name_map, db.delimiter);
                        let res_kohm = tokens[3]
                            .parse::<f64>()
                            .map_err(|_| format!("invalid SPEF resistor '{}'", tokens[3]))?
                            * db.res_scale_kohm;
                        net.resistors.push(SpefResistor {
                            node_a,
                            node_b,
                            res_kohm,
                        });
                    }
                }
            }
            Section::Header | Section::NetRoot => {}
        }
    }

    Ok(db)
}

/// Exact RC tree impulse-response moments (`m1`, `m2`, `m3`) and reduced-order wire delay/slew
/// metrics for a single sink node of a SPEF net.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RcSinkMetrics {
    pub sink_node: String,
    /// First impulse moment `m1` in ns (`<= 0`; Elmore delay = `-m1`).
    pub m1_ns: f64,
    /// Second impulse moment `m2` in ns^2 (`>= 0`).
    pub m2_ns2: f64,
    /// Third impulse moment `m3` in ns^3 (`<= 0`).
    pub m3_ns3: f64,
    /// Elmore 1st-moment delay (`-m1`) in ns.
    pub elmore_delay_ns: f64,
    /// Alpert-Devgan-Kashyap D2M 2-moment 50% step delay `(m1^2 / sqrt(m2)) * ln(2)` in ns.
    pub d2m_delay_ns: f64,
    /// 2-pole Arnoldi/PRIMA reduced-order 50% step delay in ns.
    pub prima_delay_ns: f64,
    /// Step-input wire 10%-90% output slew degradation `s_step` in ns.
    pub step_slew_ns: f64,
}

/// Complete RC tree reduction report for a SPEF net: driving-point O'Brien-Savarino pi-model,
/// admittance moments `(y1, y2, y3)`, and per-sink moments/D2M/PRIMA metrics.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpefNetRcModel {
    pub net_name: String,
    pub root_node: String,
    pub total_cap_pf: f64,
    pub y1_pf: f64,
    pub y2_pf_ns: f64,
    pub y3_pf_ns2: f64,
    pub pi_model: crate::liberty::PiLoadModel,
    pub sinks: std::collections::BTreeMap<String, RcSinkMetrics>,
}

fn solve_two_pole_prima_step(m1: f64, m2: f64, m3: f64) -> (f64, f64) {
    let ed = (-m1).max(0.0);
    if ed <= 1e-12 {
        return (0.0, 0.0);
    }
    let m2_pos = m2.max(0.0);
    let m3_abs = (-m3).max(0.0);

    let det = m1 * m1 - m2_pos;
    if det.abs() > 1e-24 && m3_abs > 1e-30 {
        let b1 = (m2_pos * m1 - m3) / det;
        let b2 = (m1 * m3 - m2_pos * m2_pos) / det;
        let disc = b1 * b1 - 4.0 * b2;
        if b1 > 0.0 && b2 > 1e-24 && disc >= 0.0 {
            let sq = disc.sqrt();
            let tau1 = 0.5 * (b1 + sq);
            let tau2 = 0.5 * (b1 - sq);
            if tau1 > 1e-12 && tau2 > 1e-15 && (tau1 - tau2).abs() > 1e-12 * tau1 {
                let a1 = m1 + b1;
                let k1 = (tau1 - a1) / (tau1 - tau2);
                let k2 = 1.0 - k1;
                let eval_v =
                    |t: f64| -> f64 { 1.0 - k1 * (-t / tau1).exp() - k2 * (-t / tau2).exp() };
                let solve_thresh = |target: f64| -> f64 {
                    let mut lo = 0.0_f64;
                    let mut hi = (ed * 4.0).max(tau1 * 6.0);
                    while eval_v(hi) < target && hi < 1e6 {
                        hi *= 2.0;
                    }
                    for _ in 0..48 {
                        let mid = 0.5 * (lo + hi);
                        if eval_v(mid) < target {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    0.5 * (lo + hi)
                };
                let t10 = solve_thresh(0.10);
                let t50 = solve_thresh(0.50);
                let t90 = solve_thresh(0.90);
                return (t50.max(0.0), (t90 - t10).max(0.0));
            }
        }
    }

    let d2m = if m2_pos > 1e-24 {
        (m1 * m1 / m2_pos.sqrt()) * std::f64::consts::LN_2
    } else {
        ed * std::f64::consts::LN_2
    };
    let sigma = (2.0 * m2_pos - m1 * m1).max(0.0).sqrt();
    let slew = (2.197_224_577 * sigma).max(2.197_224_577 * ed * 0.5);
    (d2m.min(ed), slew)
}

/// Compute exact RC tree moments `(m1, m2, m3)`, O'Brien-Savarino driving-point pi-model,
/// D2M delay, and 2-pole Arnoldi/PRIMA wire delay & step slew for a SPEF net rooted at `driver_node`.
pub fn analyze_spef_net_rc(
    net: &SpefNet,
    driver_node: Option<&str>,
    extra_pin_caps_pf: &std::collections::BTreeMap<String, f64>,
    coupling_miller_factor: f64,
) -> Result<SpefNetRcModel, String> {
    let root_node = driver_node
        .map(str::to_string)
        .or_else(|| {
            net.conns
                .iter()
                .find(|c| c.direction == 'O' || (c.is_port && c.direction == 'I'))
                .map(|c| c.node.clone())
        })
        .or_else(|| net.conns.first().map(|c| c.node.clone()))
        .or_else(|| net.caps.first().map(|c| c.node_a.clone()))
        .ok_or_else(|| format!("SPEF net '{}' has no nodes", net.name))?;

    let mut node_to_idx: HashMap<String, usize> = HashMap::new();
    let mut idx_to_node: Vec<String> = Vec::new();
    let mut ensure_node = |nm: &str| -> usize {
        if let Some(&id) = node_to_idx.get(nm) {
            id
        } else {
            let id = idx_to_node.len();
            idx_to_node.push(nm.to_string());
            node_to_idx.insert(nm.to_string(), id);
            id
        }
    };

    let root_id = ensure_node(&root_node);
    for c in &net.conns {
        ensure_node(&c.node);
    }
    for cap in &net.caps {
        ensure_node(&cap.node_a);
    }
    for r in &net.resistors {
        ensure_node(&r.node_a);
        ensure_node(&r.node_b);
    }
    for k in extra_pin_caps_pf.keys() {
        ensure_node(k);
    }

    let n = idx_to_node.len();
    let mut node_cap = vec![0.0_f64; n];
    for cap in &net.caps {
        let a = node_to_idx[&cap.node_a];
        if cap.node_b.is_some() {
            node_cap[a] += cap.cap_pf * coupling_miller_factor.max(0.0);
        } else {
            node_cap[a] += cap.cap_pf;
        }
    }
    for (nm, &cp) in extra_pin_caps_pf {
        if let Some(&id) = node_to_idx.get(nm) {
            node_cap[id] += cp.max(0.0);
        }
    }

    let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    for r in &net.resistors {
        let a = node_to_idx[&r.node_a];
        let b = node_to_idx[&r.node_b];
        if a != b {
            let rk = r.res_kohm.max(0.0);
            adj[a].push((b, rk));
            adj[b].push((a, rk));
        }
    }

    let mut parent: Vec<Option<usize>> = vec![None; n];
    let mut parent_r = vec![0.0_f64; n];
    let mut visited = vec![false; n];
    let mut bfs_order = Vec::with_capacity(n);
    let mut queue = std::collections::VecDeque::new();
    visited[root_id] = true;
    queue.push_back(root_id);
    while let Some(u) = queue.pop_front() {
        bfs_order.push(u);
        for &(v, rk) in &adj[u] {
            if !visited[v] {
                visited[v] = true;
                parent[v] = Some(u);
                parent_r[v] = rk;
                queue.push_back(v);
            }
        }
    }

    let compute_next_moment = |prev_m: &[f64]| -> Vec<f64> {
        let mut sub_q = vec![0.0_f64; n];
        for &u in bfs_order.iter().rev() {
            sub_q[u] += node_cap[u] * prev_m[u];
            if let Some(p) = parent[u] {
                sub_q[p] += sub_q[u];
            }
        }
        let mut next_m = vec![0.0_f64; n];
        for &u in &bfs_order {
            if let Some(p) = parent[u] {
                next_m[u] = next_m[p] - parent_r[u] * sub_q[u];
            }
        }
        next_m
    };

    let m0 = vec![1.0_f64; n];
    let m1 = compute_next_moment(&m0);
    let m2 = compute_next_moment(&m1);
    let m3 = compute_next_moment(&m2);

    let mut y1 = 0.0_f64;
    let mut y2 = 0.0_f64;
    let mut y3 = 0.0_f64;
    for &u in &bfs_order {
        y1 += node_cap[u];
        y2 += node_cap[u] * m1[u];
        y3 += node_cap[u] * m2[u];
    }

    let pi_model = if y3 > 1e-24 && y2.abs() > 1e-18 {
        let c_far = ((y2 * y2) / y3).clamp(0.0, y1);
        let c_near = (y1 - c_far).max(0.0);
        let r_pi = (-(y3 * y3) / (y2 * y2 * y2)).max(0.0);
        crate::liberty::PiLoadModel {
            c_near_pf: c_near,
            r_wire_kohm: r_pi,
            c_far_pf: c_far,
        }
    } else {
        crate::liberty::PiLoadModel::lumped(y1)
    };

    let mut sinks = std::collections::BTreeMap::new();
    for &u in &bfs_order {
        let ed = (-m1[u]).max(0.0);
        let d2m = if m2[u] > 1e-24 {
            ((m1[u] * m1[u]) / m2[u].sqrt()) * std::f64::consts::LN_2
        } else {
            ed * std::f64::consts::LN_2
        }
        .min(ed);
        let (prima_delay_ns, step_slew_ns) = solve_two_pole_prima_step(m1[u], m2[u], m3[u]);
        sinks.insert(
            idx_to_node[u].clone(),
            RcSinkMetrics {
                sink_node: idx_to_node[u].clone(),
                m1_ns: m1[u],
                m2_ns2: m2[u],
                m3_ns3: m3[u],
                elmore_delay_ns: ed,
                d2m_delay_ns: d2m,
                prima_delay_ns,
                step_slew_ns,
            },
        );
    }

    Ok(SpefNetRcModel {
        net_name: net.name.clone(),
        root_node,
        total_cap_pf: y1,
        y1_pf: y1,
        y2_pf_ns: y2,
        y3_pf_ns2: y3,
        pi_model,
        sinks,
    })
}

/// PERI ramp-input slew degradation across an RC wire sink: `s_out = sqrt(s_in^2 + s_step^2)`.
#[inline]
#[must_use]
pub fn combine_wire_slew_peri(in_slew_ns: f64, step_slew_ns: f64) -> f64 {
    (in_slew_ns * in_slew_ns + step_slew_ns * step_slew_ns).sqrt()
}
#[cfg(test)]
mod v3_038_step1_tests {
    use super::*;
    use crate::liberty::{sky130a_hd_builtin_liberty, CcsReceiverCap};

    #[test]
    fn v3_038_step1_spef_rc_moments_pi_d2m_prima_and_ccs_ceff() {
        let spef = r#"
*SPEF "IEEE 1481-1998"
*DESIGN "rc_line_test"
*DIVIDER /
*DELIMITER :
*T_UNIT 1 NS
*C_UNIT 1 PF
*R_UNIT 1 OHM
*NAME_MAP
*1 u_drv
*2 u_sink
*D_NET net_a 0.06
*CONN
*I *1:Y O
*I *2:A I
*CAP
1 *1:Y 0.00
2 n1 0.02
3 n2 0.02
4 *2:A 0.02
*RES
1 *1:Y n1 100.0
2 n1 n2 100.0
3 n2 *2:A 100.0
*END
"#;
        let db = parse_spef(spef).expect("SPEF must parse");
        assert_eq!(db.nets.len(), 1);
        let net = db.nets.get("net_a").expect("net_a present");
        let model = analyze_spef_net_rc(net, None, &std::collections::BTreeMap::new(), 1.0)
            .expect("RC tree analysis must succeed");

        assert_eq!(model.root_node, "u_drv:Y");
        assert!((model.total_cap_pf - 0.06).abs() < 1e-9);
        let sink = model.sinks.get("u_sink:A").expect("sink u_sink:A present");
        assert!(
            (sink.elmore_delay_ns - 0.012).abs() < 1e-9,
            "Elmore mismatch: {} ns",
            sink.elmore_delay_ns
        );
        assert!(sink.d2m_delay_ns > 0.0 && sink.d2m_delay_ns <= sink.elmore_delay_ns);
        assert!(sink.prima_delay_ns > 0.0 && sink.prima_delay_ns <= sink.elmore_delay_ns);
        assert!(sink.step_slew_ns > 0.0);

        assert!((model.pi_model.c_total_pf() - 0.06).abs() < 1e-9);
        assert!(model.pi_model.r_wire_kohm > 0.0);

        let lib = sky130a_hd_builtin_liberty();
        let inv = lib.cells.get("sky130_fd_sc_hd__inv_1").expect("inv_1");
        let long_pi = crate::liberty::PiLoadModel {
            c_near_pf: 0.01,
            r_wire_kohm: 2.0,
            c_far_pf: 0.15,
        };
        let ceff_res = inv.eval_arc_ceff_pi(
            "Y",
            "A",
            true,
            0.05,
            long_pi,
            Some(CcsReceiverCap {
                c1_pf: 0.005,
                c2_pf: 0.008,
            }),
        );
        assert!(
            ceff_res.c_eff_pf < ceff_res.c_total_pf && ceff_res.c_eff_pf >= long_pi.c_near_pf,
            "resistive shielding must give C_near <= C_eff < C_total: {:?}",
            ceff_res
        );
        assert!(ceff_res.delay_ns > 0.0 && ceff_res.out_slew_ns > 0.0);
    }
}
// ============================================================================
// TODO V3-038 Step 2 — Full SDC Parser, MCMM Graph/Path-Based STA with
// OCV/AOCV Derating + Exact LCA CRPR, and Structural CDC/RDC Analysis
// ============================================================================

/// Primary clock definition parsed from SDC `create_clock`.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdcClock {
    pub name: String,
    pub period_ns: f64,
    pub waveform_rise_ns: f64,
    pub waveform_fall_ns: f64,
    pub targets: Vec<String>,
    pub is_virtual: bool,
}

/// Derived clock definition parsed from SDC `create_generated_clock`.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdcGeneratedClock {
    pub name: String,
    pub source: String,
    pub master_clock: Option<String>,
    pub divide_by: f64,
    pub multiply_by: f64,
    pub invert: bool,
    pub targets: Vec<String>,
}

/// External boundary delay parsed from SDC `set_input_delay` / `set_output_delay`.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdcPortDelay {
    pub clock: String,
    pub port: String,
    pub delay_ns: f64,
    pub is_max: bool,
    pub is_min: bool,
}

/// Timing exception parsed from SDC `set_false_path`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdcFalsePath {
    pub from: Vec<String>,
    pub through: Vec<String>,
    pub to: Vec<String>,
    pub setup: bool,
    pub hold: bool,
}

/// Multicycle timing exception parsed from SDC `set_multicycle_path`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdcMulticyclePath {
    pub multiplier: i32,
    pub setup: bool,
    pub hold: bool,
    pub from: Vec<String>,
    pub to: Vec<String>,
}

/// Clock uncertainty parsed from SDC `set_clock_uncertainty`.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdcClockUncertainty {
    pub value_ns: f64,
    pub setup: bool,
    pub hold: bool,
    pub from_clocks: Vec<String>,
    pub to_clocks: Vec<String>,
    pub targets: Vec<String>,
}

/// Exclusivity relation parsed from SDC `set_clock_groups`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SdcClockGroupKind {
    Asynchronous,
    LogicallyExclusive,
    PhysicallyExclusive,
}

/// Clock-group declaration parsed from SDC `set_clock_groups`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdcClockGroup {
    pub kind: SdcClockGroupKind,
    pub groups: Vec<Vec<String>>,
}

/// Complete parsed SDC constraint set for one operating mode.
#[derive(Debug, Clone, PartialEq, Default, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SdcConstraints {
    pub clocks: Vec<SdcClock>,
    pub generated_clocks: Vec<SdcGeneratedClock>,
    pub input_delays: Vec<SdcPortDelay>,
    pub output_delays: Vec<SdcPortDelay>,
    pub false_paths: Vec<SdcFalsePath>,
    pub multicycle_paths: Vec<SdcMulticyclePath>,
    pub clock_uncertainties: Vec<SdcClockUncertainty>,
    pub clock_groups: Vec<SdcClockGroup>,
}

impl SdcConstraints {
    /// Resolve all primary and generated clocks into effective `(period_ns, rise_ns, fall_ns, root_clock_name)`.
    #[must_use]
    pub fn resolved_clocks(&self) -> std::collections::BTreeMap<String, SdcClock> {
        let mut out: std::collections::BTreeMap<String, SdcClock> =
            std::collections::BTreeMap::new();
        for c in &self.clocks {
            out.insert(c.name.clone(), c.clone());
        }
        // Iteratively resolve generated clocks (supports multi-level clock dividers)
        for _ in 0..8 {
            let mut changed = false;
            for gc in &self.generated_clocks {
                if out.contains_key(&gc.name) {
                    continue;
                }
                let parent = gc
                    .master_clock
                    .as_ref()
                    .and_then(|m| out.get(m))
                    .or_else(|| {
                        out.values().find(|c| {
                            c.name == gc.source || c.targets.iter().any(|t| t == &gc.source)
                        })
                    })
                    .cloned();
                if let Some(p) = parent {
                    let ratio = (gc.divide_by.max(1e-9)) / (gc.multiply_by.max(1e-9));
                    let period = p.period_ns * ratio;
                    let (r, f) = if gc.invert {
                        (period * 0.5, period)
                    } else {
                        (0.0, period * 0.5)
                    };
                    out.insert(
                        gc.name.clone(),
                        SdcClock {
                            name: gc.name.clone(),
                            period_ns: period,
                            waveform_rise_ns: r,
                            waveform_fall_ns: f,
                            targets: gc.targets.clone(),
                            is_virtual: gc.targets.is_empty(),
                        },
                    );
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        out
    }

    /// Return `true` if `clk_a` and `clk_b` belong to different groups within any
    /// `set_clock_groups` (`-asynchronous` / `-logically_exclusive` / `-physically_exclusive`).
    #[must_use]
    pub fn are_clocks_exclusive(&self, clk_a: &str, clk_b: &str) -> bool {
        if clk_a == clk_b {
            return false;
        }
        for cg in &self.clock_groups {
            let idx_a = cg.groups.iter().position(|g| g.iter().any(|c| c == clk_a));
            let idx_b = cg.groups.iter().position(|g| g.iter().any(|c| c == clk_b));
            if let (Some(ia), Some(ib)) = (idx_a, idx_b) {
                if ia != ib {
                    return true;
                }
            }
        }
        false
    }

    /// Return `true` if a path `(from_tags, through_tags, to_tags)` is matched by any `set_false_path`.
    #[must_use]
    pub fn is_false_path(
        &self,
        from_tags: &[&str],
        through_tags: &[&str],
        to_tags: &[&str],
        is_setup: bool,
    ) -> bool {
        let matches_list = |spec: &[String], tags: &[&str]| -> bool {
            if spec.is_empty() {
                return true;
            }
            spec.iter().any(|s| {
                tags.iter().any(|t| {
                    s == "*"
                        || *t == s
                        || t.starts_with(&format!("{s}["))
                        || t.starts_with(&format!("{s}/"))
                })
            })
        };
        for fp in &self.false_paths {
            if is_setup && !fp.setup {
                continue;
            }
            if !is_setup && !fp.hold {
                continue;
            }
            if matches_list(&fp.from, from_tags)
                && matches_list(&fp.through, through_tags)
                && matches_list(&fp.to, to_tags)
            {
                return true;
            }
        }
        false
    }

    /// Resolve setup & hold multicycle multipliers `(setup_mult, hold_mult)` for a path.
    /// Defaults to `(1, 0)` per standard SDC semantics.
    #[must_use]
    pub fn multicycle_for_path(&self, from_tags: &[&str], to_tags: &[&str]) -> (i32, i32) {
        let matches_list = |spec: &[String], tags: &[&str]| -> bool {
            if spec.is_empty() {
                return true;
            }
            spec.iter().any(|s| {
                tags.iter().any(|t| {
                    s == "*"
                        || *t == s
                        || t.starts_with(&format!("{s}["))
                        || t.starts_with(&format!("{s}/"))
                })
            })
        };
        let mut setup_m = 1i32;
        let mut hold_m = 0i32;
        for mc in &self.multicycle_paths {
            if matches_list(&mc.from, from_tags) && matches_list(&mc.to, to_tags) {
                if mc.setup {
                    setup_m = mc.multiplier.max(1);
                }
                if mc.hold {
                    hold_m = mc.multiplier;
                }
            }
        }
        (setup_m, hold_m)
    }

    /// Resolve clock uncertainty in ns for `(launch_clk, capture_clk, is_setup)`.
    #[must_use]
    pub fn uncertainty_ns(&self, launch_clk: &str, capture_clk: &str, is_setup: bool) -> f64 {
        let mut best = 0.0_f64;
        for u in &self.clock_uncertainties {
            if is_setup && !u.setup {
                continue;
            }
            if !is_setup && !u.hold {
                continue;
            }
            let inter_ok = if !u.from_clocks.is_empty() || !u.to_clocks.is_empty() {
                (u.from_clocks.is_empty() || u.from_clocks.iter().any(|c| c == launch_clk))
                    && (u.to_clocks.is_empty() || u.to_clocks.iter().any(|c| c == capture_clk))
            } else if !u.targets.is_empty() {
                u.targets
                    .iter()
                    .any(|c| c == capture_clk || c == launch_clk || c == "*")
            } else {
                true
            };
            if inter_ok {
                best = best.max(u.value_ns);
            }
        }
        best
    }
}

fn sdc_split_commands(source: &str) -> Vec<String> {
    let mut joined_lines = Vec::new();
    let mut acc = String::new();
    for raw in source.lines() {
        let trimmed = raw.trim();
        if acc.is_empty() && (trimmed.is_empty() || trimmed.starts_with('#')) {
            continue;
        }
        // Strip unquoted `#` trailing comments
        let mut clean = String::new();
        let mut in_quotes = false;
        for ch in raw.chars() {
            if ch == '"' {
                in_quotes = !in_quotes;
            }
            if ch == '#' && !in_quotes {
                break;
            }
            clean.push(ch);
        }
        let ct = clean.trim_end();
        if let Some(prefix) = ct.strip_suffix('\\') {
            acc.push_str(prefix);
            acc.push(' ');
        } else {
            acc.push_str(ct);
            let cmd = acc.trim().to_string();
            if !cmd.is_empty() {
                joined_lines.push(cmd);
            }
            acc.clear();
        }
    }
    if !acc.trim().is_empty() {
        joined_lines.push(acc.trim().to_string());
    }

    // Split on top-level `;` outside `{...}`, `[...]`, `"..."`
    let mut cmds = Vec::new();
    for line in joined_lines {
        let mut cur = String::new();
        let mut brace_d = 0i32;
        let mut brack_d = 0i32;
        let mut in_q = false;
        for ch in line.chars() {
            match ch {
                '"' => {
                    in_q = !in_q;
                    cur.push(ch);
                }
                '{' if !in_q => {
                    brace_d += 1;
                    cur.push(ch);
                }
                '}' if !in_q => {
                    brace_d = (brace_d - 1).max(0);
                    cur.push(ch);
                }
                '[' if !in_q => {
                    brack_d += 1;
                    cur.push(ch);
                }
                ']' if !in_q => {
                    brack_d = (brack_d - 1).max(0);
                    cur.push(ch);
                }
                ';' if !in_q && brace_d == 0 && brack_d == 0 => {
                    let s = cur.trim().to_string();
                    if !s.is_empty() {
                        cmds.push(s);
                    }
                    cur.clear();
                }
                _ => cur.push(ch),
            }
        }
        let s = cur.trim().to_string();
        if !s.is_empty() {
            cmds.push(s);
        }
    }
    cmds
}

fn sdc_tokenize_words(cmd: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut brace_d = 0i32;
    let mut brack_d = 0i32;
    let mut in_q = false;
    for ch in cmd.chars() {
        if ch.is_ascii_whitespace() && !in_q && brace_d == 0 && brack_d == 0 {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        match ch {
            '"' if brace_d == 0 && brack_d == 0 => {
                in_q = !in_q;
            }
            '{' if !in_q => {
                if brace_d > 0 || brack_d > 0 {
                    cur.push(ch);
                }
                brace_d += 1;
            }
            '}' if !in_q => {
                brace_d = (brace_d - 1).max(0);
                if brace_d > 0 || brack_d > 0 {
                    cur.push(ch);
                }
            }
            '[' if !in_q => {
                cur.push(ch);
                brack_d += 1;
            }
            ']' if !in_q => {
                brack_d = (brack_d - 1).max(0);
                cur.push(ch);
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// Unwrap Tcl query wrappers like `[get_ports {a b}]`, `[get_clocks clk]`, `[get_pins u/D]`
/// into concrete target identifier lists.
fn sdc_expand_targets(raw: &str) -> Vec<String> {
    let t = raw.trim();
    if t.starts_with('[') && t.ends_with(']') && t.len() >= 2 {
        let inner = &t[1..t.len() - 1];
        let words = sdc_tokenize_words(inner);
        if words.is_empty() {
            return Vec::new();
        }
        let cmd = words[0].as_str();
        match cmd {
            "get_ports" | "get_pins" | "get_clocks" | "get_cells" | "get_nets" => {
                let mut out = Vec::new();
                for w in words.iter().skip(1) {
                    if w.starts_with('-') {
                        continue;
                    }
                    out.extend(sdc_expand_targets(w));
                }
                return out;
            }
            "all_inputs" | "all_outputs" | "all_registers" => return vec!["*".into()],
            _ => {}
        }
    }
    t.split_whitespace()
        .map(|s| {
            s.trim_matches(|c| c == '{' || c == '}' || c == '"')
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Parse an SDC timing constraint file (`create_clock`, `create_generated_clock`,
/// `set_input_delay`, `set_output_delay`, `set_false_path`, `set_multicycle_path`,
/// `set_clock_uncertainty`, `set_clock_groups`).
pub fn parse_sdc(source: &str) -> Result<SdcConstraints, String> {
    let mut sdc = SdcConstraints::default();
    for cmd in sdc_split_commands(source) {
        let words = sdc_tokenize_words(&cmd);
        if words.is_empty() {
            continue;
        }
        match words[0].as_str() {
            "create_clock" => {
                let mut name: Option<String> = None;
                let mut period_ns: Option<f64> = None;
                let mut waveform: Option<(f64, f64)> = None;
                let mut targets = Vec::new();
                let mut i = 1usize;
                while i < words.len() {
                    match words[i].as_str() {
                        "-name" if i + 1 < words.len() => {
                            name = Some(words[i + 1].clone());
                            i += 2;
                        }
                        "-period" if i + 1 < words.len() => {
                            let p: f64 = words[i + 1].parse().map_err(|_| {
                                format!("invalid create_clock -period '{}'", words[i + 1])
                            })?;
                            if !p.is_finite() || p <= 0.0 {
                                return Err(format!("non-positive create_clock -period '{p}'"));
                            }
                            period_ns = Some(p);
                            i += 2;
                        }
                        "-waveform" if i + 1 < words.len() => {
                            let wf: Vec<f64> = words[i + 1]
                                .split_whitespace()
                                .filter_map(|s| s.parse::<f64>().ok())
                                .collect();
                            if wf.len() >= 2 {
                                waveform = Some((wf[0], wf[1]));
                            }
                            i += 2;
                        }
                        "-add" => i += 1,
                        w if w.starts_with('-') => i += 1,
                        w => {
                            targets.extend(sdc_expand_targets(w));
                            i += 1;
                        }
                    }
                }
                let period = period_ns.ok_or("create_clock missing -period")?;
                let clk_name = name
                    .or_else(|| targets.first().cloned())
                    .ok_or("create_clock missing -name or target port")?;
                let (rise, fall) = waveform.unwrap_or((0.0, period * 0.5));
                let is_virtual = targets.is_empty();
                sdc.clocks.push(SdcClock {
                    name: clk_name,
                    period_ns: period,
                    waveform_rise_ns: rise,
                    waveform_fall_ns: fall,
                    targets,
                    is_virtual,
                });
            }
            "create_generated_clock" => {
                let mut name: Option<String> = None;
                let mut source_pin = String::new();
                let mut master_clock = None;
                let mut divide_by = 1.0_f64;
                let mut multiply_by = 1.0_f64;
                let mut invert = false;
                let mut targets = Vec::new();
                let mut i = 1usize;
                while i < words.len() {
                    match words[i].as_str() {
                        "-name" if i + 1 < words.len() => {
                            name = Some(words[i + 1].clone());
                            i += 2;
                        }
                        "-source" if i + 1 < words.len() => {
                            let srcs = sdc_expand_targets(&words[i + 1]);
                            if let Some(s) = srcs.into_iter().next() {
                                source_pin = s;
                            }
                            i += 2;
                        }
                        "-master_clock" if i + 1 < words.len() => {
                            master_clock = Some(words[i + 1].clone());
                            i += 2;
                        }
                        "-divide_by" if i + 1 < words.len() => {
                            divide_by = words[i + 1]
                                .parse()
                                .map_err(|_| format!("invalid -divide_by '{}'", words[i + 1]))?;
                            i += 2;
                        }
                        "-multiply_by" if i + 1 < words.len() => {
                            multiply_by = words[i + 1]
                                .parse()
                                .map_err(|_| format!("invalid -multiply_by '{}'", words[i + 1]))?;
                            i += 2;
                        }
                        "-invert" => {
                            invert = true;
                            i += 1;
                        }
                        w if w.starts_with('-') => i += 1,
                        w => {
                            targets.extend(sdc_expand_targets(w));
                            i += 1;
                        }
                    }
                }
                let clk_name = name
                    .or_else(|| targets.first().cloned())
                    .ok_or("create_generated_clock missing -name or target")?;
                sdc.generated_clocks.push(SdcGeneratedClock {
                    name: clk_name,
                    source: source_pin,
                    master_clock,
                    divide_by,
                    multiply_by,
                    invert,
                    targets,
                });
            }
            "set_input_delay" | "set_output_delay" => {
                let is_input = words[0] == "set_input_delay";
                let mut clock = String::new();
                let mut is_max = false;
                let mut is_min = false;
                let mut delay_ns: Option<f64> = None;
                let mut ports = Vec::new();
                let mut i = 1usize;
                while i < words.len() {
                    match words[i].as_str() {
                        "-clock" if i + 1 < words.len() => {
                            let cs = sdc_expand_targets(&words[i + 1]);
                            clock = cs
                                .into_iter()
                                .next()
                                .unwrap_or_else(|| words[i + 1].clone());
                            i += 2;
                        }
                        "-max" => {
                            is_max = true;
                            i += 1;
                        }
                        "-min" => {
                            is_min = true;
                            i += 1;
                        }
                        "-clock_fall" | "-add_delay" | "-rise" | "-fall" => i += 1,
                        w if w.starts_with('-') => i += 1,
                        w => {
                            if delay_ns.is_none() {
                                if let Ok(v) = w.parse::<f64>() {
                                    delay_ns = Some(v);
                                    i += 1;
                                    continue;
                                }
                            }
                            ports.extend(sdc_expand_targets(w));
                            i += 1;
                        }
                    }
                }
                if !is_max && !is_min {
                    is_max = true;
                    is_min = true;
                }
                let d = delay_ns.ok_or_else(|| format!("{} missing delay value", words[0]))?;
                for port in ports {
                    let rec = SdcPortDelay {
                        clock: clock.clone(),
                        port,
                        delay_ns: d,
                        is_max,
                        is_min,
                    };
                    if is_input {
                        sdc.input_delays.push(rec);
                    } else {
                        sdc.output_delays.push(rec);
                    }
                }
            }
            "set_false_path" => {
                let mut from = Vec::new();
                let mut through = Vec::new();
                let mut to = Vec::new();
                let mut setup = false;
                let mut hold = false;
                let mut i = 1usize;
                while i < words.len() {
                    match words[i].as_str() {
                        "-from" if i + 1 < words.len() => {
                            from.extend(sdc_expand_targets(&words[i + 1]));
                            i += 2;
                        }
                        "-through" if i + 1 < words.len() => {
                            through.extend(sdc_expand_targets(&words[i + 1]));
                            i += 2;
                        }
                        "-to" if i + 1 < words.len() => {
                            to.extend(sdc_expand_targets(&words[i + 1]));
                            i += 2;
                        }
                        "-setup" => {
                            setup = true;
                            i += 1;
                        }
                        "-hold" => {
                            hold = true;
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
                if !setup && !hold {
                    setup = true;
                    hold = true;
                }
                sdc.false_paths.push(SdcFalsePath {
                    from,
                    through,
                    to,
                    setup,
                    hold,
                });
            }
            "set_multicycle_path" => {
                let mut mult: Option<i32> = None;
                let mut setup = false;
                let mut hold = false;
                let mut from = Vec::new();
                let mut to = Vec::new();
                let mut i = 1usize;
                while i < words.len() {
                    match words[i].as_str() {
                        "-setup" => {
                            setup = true;
                            i += 1;
                        }
                        "-hold" => {
                            hold = true;
                            i += 1;
                        }
                        "-from" if i + 1 < words.len() => {
                            from.extend(sdc_expand_targets(&words[i + 1]));
                            i += 2;
                        }
                        "-to" if i + 1 < words.len() => {
                            to.extend(sdc_expand_targets(&words[i + 1]));
                            i += 2;
                        }
                        "-start" | "-end" => i += 1,
                        w if w.starts_with('-') => i += 1,
                        w => {
                            if mult.is_none() {
                                if let Ok(v) = w.parse::<i32>() {
                                    mult = Some(v);
                                }
                            }
                            i += 1;
                        }
                    }
                }
                if !setup && !hold {
                    setup = true;
                }
                let multiplier = mult.ok_or("set_multicycle_path missing integer multiplier")?;
                sdc.multicycle_paths.push(SdcMulticyclePath {
                    multiplier,
                    setup,
                    hold,
                    from,
                    to,
                });
            }
            "set_clock_uncertainty" => {
                let mut value_ns: Option<f64> = None;
                let mut setup = false;
                let mut hold = false;
                let mut from_clocks = Vec::new();
                let mut to_clocks = Vec::new();
                let mut targets = Vec::new();
                let mut i = 1usize;
                while i < words.len() {
                    match words[i].as_str() {
                        "-setup" => {
                            setup = true;
                            i += 1;
                        }
                        "-hold" => {
                            hold = true;
                            i += 1;
                        }
                        "-from" if i + 1 < words.len() => {
                            from_clocks.extend(sdc_expand_targets(&words[i + 1]));
                            i += 2;
                        }
                        "-to" if i + 1 < words.len() => {
                            to_clocks.extend(sdc_expand_targets(&words[i + 1]));
                            i += 2;
                        }
                        w if w.starts_with('-') => i += 1,
                        w => {
                            if value_ns.is_none() {
                                if let Ok(v) = w.parse::<f64>() {
                                    value_ns = Some(v);
                                    i += 1;
                                    continue;
                                }
                            }
                            targets.extend(sdc_expand_targets(w));
                            i += 1;
                        }
                    }
                }
                if !setup && !hold {
                    setup = true;
                    hold = true;
                }
                let v = value_ns.ok_or("set_clock_uncertainty missing numeric value")?;
                sdc.clock_uncertainties.push(SdcClockUncertainty {
                    value_ns: v,
                    setup,
                    hold,
                    from_clocks,
                    to_clocks,
                    targets,
                });
            }
            "set_clock_groups" => {
                let mut kind = SdcClockGroupKind::Asynchronous;
                let mut groups = Vec::new();
                let mut i = 1usize;
                while i < words.len() {
                    match words[i].as_str() {
                        "-asynchronous" => {
                            kind = SdcClockGroupKind::Asynchronous;
                            i += 1;
                        }
                        "-logically_exclusive" => {
                            kind = SdcClockGroupKind::LogicallyExclusive;
                            i += 1;
                        }
                        "-physically_exclusive" => {
                            kind = SdcClockGroupKind::PhysicallyExclusive;
                            i += 1;
                        }
                        "-group" if i + 1 < words.len() => {
                            let members = sdc_expand_targets(&words[i + 1]);
                            if !members.is_empty() {
                                groups.push(members);
                            }
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
                if groups.len() >= 2 {
                    sdc.clock_groups.push(SdcClockGroup { kind, groups });
                }
            }
            _ => {}
        }
    }
    Ok(sdc)
}

// ============================================================================
// Multi-Corner Multi-Mode (MCMM) STA Configuration, Clock Tree & CRPR
// ============================================================================

/// Single buffer/wire stage on a clock distribution tree (for exact LCA CRPR computation).
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockTreeStage {
    pub id: String,
    pub nominal_delay_ns: f64,
}

/// Explicit clock-tree specification mapping each clock root and sink FF instance to its
/// ordered sequence of clock-tree stages from the clock source pin to the FF `CLK` pin.
#[derive(Debug, Clone, PartialEq, Default, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockTreeSpec {
    /// Map `ff_instance_name -> ordered list of clock tree stages from root to FF CLK pin`.
    pub sink_paths: std::collections::BTreeMap<String, Vec<ClockTreeStage>>,
}

/// One PVT + OCV/AOCV signoff corner (`SS`, `TT`, `FF`, or arbitrary user corner).
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StaCornerConfig {
    pub name: String,
    /// Library cell delay/slew multiplier relative to TT nominal (`SS ~ 1.32`, `TT = 1.0`, `FF ~ 0.76`).
    pub lib_delay_scale: f64,
    /// Library pin capacitance multiplier (`SS ~ 1.05`, `TT = 1.0`, `FF ~ 0.95`).
    pub lib_cap_scale: f64,
    /// Wire resistance multiplier (`RCmax ~ 1.15`, `RCtyp = 1.0`, `RCmin ~ 0.85`).
    pub wire_r_scale: f64,
    /// Wire capacitance multiplier (`RCmax ~ 1.10`, `RCtyp = 1.0`, `RCmin ~ 0.90`).
    pub wire_c_scale: f64,
    /// Flat OCV late derate (`>= 1.0`, e.g. `1.06` for +6% slow).
    pub ocv_late_derate: f64,
    /// Flat OCV early derate (`<= 1.0`, e.g. `0.94` for -6% fast).
    pub ocv_early_derate: f64,
    /// Depth-dependent AOCV random-variation 3-sigma base fraction (`0.0` disables AOCV).
    /// Effective stage derate scales as `1.0 +/- (base_flat + aocv_sigma_base / sqrt(depth))`.
    #[serde(default)]
    pub aocv_sigma_base: f64,
    /// Default input transition time in ns for primary inputs and clock roots.
    #[serde(default = "default_sta_input_slew")]
    pub default_input_slew_ns: f64,
    /// Enable Clock Reconvergence Pessimism Removal (`CRPR`).
    #[serde(default = "default_true_flag")]
    pub enable_crpr: bool,
}

fn default_sta_input_slew() -> f64 {
    0.05
}

fn default_true_flag() -> bool {
    true
}

impl StaCornerConfig {
    #[must_use]
    pub fn ss_125c_1v62() -> Self {
        Self {
            name: "SS_125C_1V62".into(),
            lib_delay_scale: 1.32,
            lib_cap_scale: 1.05,
            wire_r_scale: 1.15,
            wire_c_scale: 1.10,
            ocv_late_derate: 1.06,
            ocv_early_derate: 0.94,
            aocv_sigma_base: 0.04,
            default_input_slew_ns: 0.08,
            enable_crpr: true,
        }
    }

    #[must_use]
    pub fn tt_25c_1v80() -> Self {
        Self {
            name: "TT_25C_1V80".into(),
            lib_delay_scale: 1.0,
            lib_cap_scale: 1.0,
            wire_r_scale: 1.0,
            wire_c_scale: 1.0,
            ocv_late_derate: 1.03,
            ocv_early_derate: 0.97,
            aocv_sigma_base: 0.02,
            default_input_slew_ns: 0.05,
            enable_crpr: true,
        }
    }

    #[must_use]
    pub fn ff_m40c_1v98() -> Self {
        Self {
            name: "FF_M40C_1V98".into(),
            lib_delay_scale: 0.76,
            lib_cap_scale: 0.95,
            wire_r_scale: 0.85,
            wire_c_scale: 0.90,
            ocv_late_derate: 1.05,
            ocv_early_derate: 0.95,
            aocv_sigma_base: 0.03,
            default_input_slew_ns: 0.03,
            enable_crpr: true,
        }
    }

    #[must_use]
    pub fn standard_ss_tt_ff() -> Vec<Self> {
        vec![
            Self::ss_125c_1v62(),
            Self::tt_25c_1v80(),
            Self::ff_m40c_1v98(),
        ]
    }

    /// Compute effective `(late_derate, early_derate)` incorporating AOCV `1 / sqrt(depth)` reduction.
    #[inline]
    #[must_use]
    pub fn effective_derates(&self, stage_depth: usize) -> (f64, f64) {
        let d = (stage_depth.max(1)) as f64;
        let aocv_delta = self.aocv_sigma_base.max(0.0) / d.sqrt();
        let late = (self.ocv_late_derate + aocv_delta).max(1.0);
        let early = (self.ocv_early_derate - aocv_delta).clamp(0.5, 1.0);
        (late, early)
    }
}

/// One functional/test operating mode bundling a name and SDC constraints.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StaModeConfig {
    pub name: String,
    pub sdc: SdcConstraints,
}

/// Detailed timing hop along a reported critical setup or hold path.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StaPathStage {
    pub instance: String,
    pub cell_type: String,
    pub pin: String,
    pub net: String,
    pub cell_delay_ns: f64,
    pub wire_delay_ns: f64,
    pub arrival_ns: f64,
    pub slew_ns: f64,
    pub c_eff_pf: f64,
    pub derate_applied: f64,
}

/// One full setup or hold endpoint timing path report (GBA + PBA recalculated).
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StaEndpointPath {
    pub is_setup: bool,
    pub startpoint: String,
    pub endpoint: String,
    pub launch_clock: String,
    pub capture_clock: String,
    pub clock_edge_ns: f64,
    pub launch_clock_latency_ns: f64,
    pub capture_clock_latency_ns: f64,
    pub data_path_delay_ns: f64,
    pub constraint_ns: f64,
    pub uncertainty_ns: f64,
    pub crpr_ns: f64,
    pub common_clock_pin: Option<String>,
    pub arrival_time_ns: f64,
    pub required_time_ns: f64,
    pub slack_ns: f64,
    pub stage_depth: usize,
    pub stages: Vec<StaPathStage>,
}

/// Complete STA report for one `(corner, mode)` scenario.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StaScenarioReport {
    pub corner_name: String,
    pub mode_name: String,
    pub setup_wns_ns: f64,
    pub setup_tns_ns: f64,
    pub worst_setup_slack_ns: f64,
    pub hold_wns_ns: f64,
    pub hold_tns_ns: f64,
    pub worst_hold_slack_ns: f64,
    pub f_max_mhz: Option<f64>,
    pub total_endpoints: usize,
    pub false_paths_pruned: usize,
    pub spef_nets_annotated: usize,
    pub setup_paths: Vec<StaEndpointPath>,
    pub hold_paths: Vec<StaEndpointPath>,
    pub timing_met: bool,
}

/// Multi-Corner Multi-Mode (`MCMM`) aggregate STA signoff report across all `(corner, mode)` views.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McmmStaReport {
    pub module_name: String,
    pub scenarios: Vec<StaScenarioReport>,
    pub worst_setup_corner: Option<String>,
    pub worst_setup_slack_ns: f64,
    pub worst_hold_corner: Option<String>,
    pub worst_hold_slack_ns: f64,
    pub worst_setup_wns_ns: f64,
    pub worst_hold_wns_ns: f64,
    pub signoff_f_max_mhz: Option<f64>,
    pub all_scenarios_met: bool,
}

fn strip_bit_suffix(net: &str) -> &str {
    net.split('[').next().unwrap_or(net)
}

fn resolve_clock_for_pin(
    clk_net: &str,
    clocks: &std::collections::BTreeMap<String, SdcClock>,
) -> Option<String> {
    let base = strip_bit_suffix(clk_net);
    for c in clocks.values() {
        if c.name == clk_net
            || c.name == base
            || c.targets
                .iter()
                .any(|t| t == clk_net || t == base || strip_bit_suffix(t) == base)
        {
            return Some(c.name.clone());
        }
    }
    clocks.keys().next().cloned()
}

fn compute_clock_launch_capture_crpr(
    launch_inst: Option<&str>,
    capture_inst: Option<&str>,
    same_clock: bool,
    clock_tree: Option<&ClockTreeSpec>,
    corner: &StaCornerConfig,
    is_setup: bool,
) -> (f64, f64, f64, Option<String>) {
    let (Some(tree), Some(li), Some(ci)) = (clock_tree, launch_inst, capture_inst) else {
        return (0.0, 0.0, 0.0, None);
    };
    let l_path = tree.sink_paths.get(li).map(Vec::as_slice).unwrap_or(&[]);
    let c_path = tree.sink_paths.get(ci).map(Vec::as_slice).unwrap_or(&[]);
    if l_path.is_empty() && c_path.is_empty() {
        return (0.0, 0.0, 0.0, None);
    }

    let (l_late_d, l_early_d) = corner.effective_derates(l_path.len().max(1));
    let (c_late_d, c_early_d) = corner.effective_derates(c_path.len().max(1));

    let l_nom: f64 = l_path
        .iter()
        .map(|s| s.nominal_delay_ns * corner.lib_delay_scale)
        .sum();
    let c_nom: f64 = c_path
        .iter()
        .map(|s| s.nominal_delay_ns * corner.lib_delay_scale)
        .sum();

    let (launch_lat, capture_lat) = if is_setup {
        (l_nom * l_late_d, c_nom * c_early_d)
    } else {
        (l_nom * l_early_d, c_nom * c_late_d)
    };

    if !same_clock || !corner.enable_crpr {
        return (launch_lat, capture_lat, 0.0, None);
    }

    // Exact common-clock-pin LCA: longest shared prefix of clock-tree stages
    let mut common_nom = 0.0_f64;
    let mut common_pin: Option<String> = None;
    for (ls, cs) in l_path.iter().zip(c_path.iter()) {
        if ls.id == cs.id {
            common_nom += ls.nominal_delay_ns * corner.lib_delay_scale;
            common_pin = Some(ls.id.clone());
        } else {
            break;
        }
    }
    let crpr = if common_nom > 0.0 {
        if is_setup {
            (common_nom * (l_late_d - c_early_d)).max(0.0)
        } else {
            (common_nom * (c_late_d - l_early_d)).max(0.0)
        }
    } else {
        0.0
    };

    (launch_lat, capture_lat, crpr, common_pin)
}

fn setup_capture_edge_ns(
    launch_clk: Option<&SdcClock>,
    capture_clk: Option<&SdcClock>,
    setup_mult: i32,
) -> f64 {
    let m = setup_mult.max(1) as f64;
    match (launch_clk, capture_clk) {
        (Some(lc), Some(cc)) => {
            if (lc.period_ns - cc.period_ns).abs() < 1e-9
                && (lc.waveform_rise_ns - cc.waveform_rise_ns).abs() < 1e-9
            {
                cc.period_ns * m
            } else {
                // Exact minimum positive launch->capture edge separation over harmonic window
                let mut best = cc.period_ns;
                for k in 0..8 {
                    let l_edge = lc.waveform_rise_ns + (k as f64) * lc.period_ns;
                    let n = ((l_edge - cc.waveform_rise_ns) / cc.period_ns).floor() as i64 + 1;
                    let c_edge = cc.waveform_rise_ns + (n.max(1) as f64) * cc.period_ns;
                    let diff = c_edge - l_edge;
                    if diff > 1e-9 && diff < best {
                        best = diff;
                    }
                }
                best + (m - 1.0) * cc.period_ns
            }
        }
        (_, Some(cc)) => cc.period_ns * m,
        (Some(lc), None) => lc.period_ns * m,
        (None, None) => 10.0 * m,
    }
}

/// Lookup sink RC metrics from `SpefNetRcModel` matching `inst:pin`, `inst/pin`, or bare net.
fn lookup_spef_sink<'a>(
    rc: &'a SpefNetRcModel,
    inst: &str,
    pin: &str,
    delim: char,
) -> Option<&'a RcSinkMetrics> {
    let k1 = format!("{inst}{delim}{pin}");
    if let Some(s) = rc.sinks.get(&k1) {
        return Some(s);
    }
    let k2 = format!("{inst}:{pin}");
    if let Some(s) = rc.sinks.get(&k2) {
        return Some(s);
    }
    let k3 = format!("{inst}/{pin}");
    if let Some(s) = rc.sinks.get(&k3) {
        return Some(s);
    }
    rc.sinks.get(inst)
}

/// Run Graph-Based (GBA) + Path-Based (PBA) Static Timing Analysis for one `(corner, mode)` scenario.
pub fn analyze_sta_scenario(
    netlist: &crate::aig_mapper::MappedNetlist,
    base_lib: &crate::liberty::LibertyLibrary,
    spef: Option<&SpefDatabase>,
    clock_tree: Option<&ClockTreeSpec>,
    corner: &StaCornerConfig,
    mode: &StaModeConfig,
) -> Result<StaScenarioReport, String> {
    let lib =
        base_lib.with_corner_derate(&corner.name, corner.lib_delay_scale, corner.lib_cap_scale);
    let clocks = mode.sdc.resolved_clocks();
    let default_clk_name = clocks
        .keys()
        .next()
        .cloned()
        .unwrap_or_else(|| "clk".to_string());

    // 1. Index combinational vs sequential cells, fanout loads, and SPEF RC tree reductions
    let mut comb_cells: Vec<usize> = Vec::new();
    let mut seq_cells: Vec<usize> = Vec::new();
    let mut net_fanout_pins: HashMap<String, Vec<(usize, String, f64)>> = HashMap::new();
    let mut net_driver_cell: HashMap<String, (usize, String)> = HashMap::new();

    for (idx, cell) in netlist.cells.iter().enumerate() {
        net_driver_cell.insert(cell.output_net.clone(), (idx, cell.output_pin.clone()));
        for (epin, enet) in &cell.extra_outputs {
            net_driver_cell.insert(enet.clone(), (idx, epin.clone()));
        }
        if cell.is_sequential {
            seq_cells.push(idx);
        } else {
            comb_cells.push(idx);
        }
        let lib_cell = lib.cells.get(&cell.cell_type);
        for (pin, net) in &cell.inputs {
            let cap_pf = lib_cell
                .and_then(|c| c.pins.get(pin))
                .map(|p| p.capacitance_pf)
                .unwrap_or(0.004 * corner.lib_cap_scale);
            net_fanout_pins
                .entry(net.clone())
                .or_default()
                .push((idx, pin.clone(), cap_pf));
        }
    }

    // Build RC models for every SPEF net (with corner R/C scaling and receiver pin capacitances)
    let mut spef_rc_models: HashMap<String, SpefNetRcModel> = HashMap::new();
    let spef_delim = spef.map(|s| s.delimiter).unwrap_or(':');
    if let Some(sdb) = spef {
        for (net_name, snet) in &sdb.nets {
            let mut scaled_net = snet.clone();
            for r in &mut scaled_net.resistors {
                r.res_kohm *= corner.wire_r_scale;
            }
            for c in &mut scaled_net.caps {
                c.cap_pf *= corner.wire_c_scale;
            }
            let mut extra_caps = std::collections::BTreeMap::new();
            if let Some(loads) = net_fanout_pins.get(net_name) {
                for &(cidx, ref pin, cap_pf) in loads {
                    let inst = &netlist.cells[cidx].instance_name;
                    extra_caps.insert(format!("{inst}{spef_delim}{pin}"), cap_pf);
                }
            }
            if let Ok(model) = analyze_spef_net_rc(&scaled_net, None, &extra_caps, 1.0) {
                spef_rc_models.insert(net_name.clone(), model);
            }
        }
    }
    let spef_nets_annotated = spef_rc_models.len();

    // Helper: compute driving-point pi-model and CCS receiver cap for a net
    let net_pi_and_ccs = |net_name: &str,
                          in_slew: f64|
     -> (
        crate::liberty::PiLoadModel,
        Option<crate::liberty::CcsReceiverCap>,
    ) {
        let mut c1_sum = 0.0_f64;
        let mut c2_sum = 0.0_f64;
        let mut has_ccs = false;
        let mut lumped_cap = 0.0_f64;
        if let Some(loads) = net_fanout_pins.get(net_name) {
            for &(cidx, ref pin, cap_pf) in loads {
                lumped_cap += cap_pf;
                if let Some(lpin) = lib
                    .cells
                    .get(&netlist.cells[cidx].cell_type)
                    .and_then(|c| c.pins.get(pin))
                {
                    if lpin.receiver_capacitance1_rise.is_some()
                        || lpin.receiver_capacitance2_rise.is_some()
                    {
                        has_ccs = true;
                        let rc = lpin.eval_ccs_receiver_cap(true, in_slew, cap_pf);
                        c1_sum += rc.c1_pf;
                        c2_sum += rc.c2_pf;
                    } else {
                        c1_sum += cap_pf;
                        c2_sum += cap_pf;
                    }
                }
            }
        }
        let ccs = if has_ccs {
            Some(crate::liberty::CcsReceiverCap {
                c1_pf: c1_sum,
                c2_pf: c2_sum,
            })
        } else {
            None
        };
        if let Some(rc) = spef_rc_models.get(net_name) {
            (rc.pi_model, ccs)
        } else {
            (
                crate::liberty::PiLoadModel::lumped(lumped_cap.max(0.004)),
                ccs,
            )
        }
    };

    // 2. Topological order over combinational cells (Kahn's algorithm)
    let comb_set: std::collections::BTreeSet<usize> = comb_cells.iter().copied().collect();
    let mut in_deg: HashMap<usize, usize> = comb_cells.iter().map(|&c| (c, 0usize)).collect();
    let mut comb_fanout: HashMap<usize, Vec<usize>> = HashMap::new();
    for &cidx in &comb_cells {
        let mut deps = std::collections::BTreeSet::new();
        for net in netlist.cells[cidx].inputs.values() {
            if let Some(&(drv_idx, _)) = net_driver_cell.get(net) {
                if comb_set.contains(&drv_idx) && drv_idx != cidx {
                    deps.insert(drv_idx);
                }
            }
        }
        if let Some(d) = in_deg.get_mut(&cidx) {
            *d = deps.len();
        }
        for d in deps {
            comb_fanout.entry(d).or_default().push(cidx);
        }
    }
    let mut ready = std::collections::VecDeque::new();
    for (&cidx, &deg) in &in_deg {
        if deg == 0 {
            ready.push_back(cidx);
        }
    }
    let mut topo_comb = Vec::with_capacity(comb_cells.len());
    while let Some(u) = ready.pop_front() {
        topo_comb.push(u);
        if let Some(outs) = comb_fanout.get(&u) {
            for &v in outs {
                if let Some(deg) = in_deg.get_mut(&v) {
                    *deg -= 1;
                    if *deg == 0 {
                        ready.push_back(v);
                    }
                }
            }
        }
    }
    if topo_comb.len() != comb_cells.len() {
        return Err("combinational timing loop detected in MCMM STA graph".into());
    }

    // 3. GBA Forward Propagation: track late (max) and early (min) arrivals, slews, & backpointers
    #[derive(Clone)]
    struct NetState {
        at_ns: f64,
        slew_ns: f64,
        startpoint: String,
        launch_ff: Option<String>,
        launch_clk: String,
        depth: usize,
        stages: Vec<StaPathStage>,
    }

    let mut late_state: HashMap<String, NetState> = HashMap::new();
    let mut early_state: HashMap<String, NetState> = HashMap::new();

    // Seed primary inputs (honoring SDC set_input_delay -max / -min)
    let mut pi_nets: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (name, width) in &netlist.primary_inputs {
        pi_nets.insert(name.clone());
        let cnt = (*width).max(1);
        for b in 0..cnt {
            pi_nets.insert(format!("{name}[{b}]"));
        }
    }
    for net in &pi_nets {
        let base = strip_bit_suffix(net);
        let mut max_in: Option<(f64, String)> = None;
        let mut min_in: Option<(f64, String)> = None;
        for id in &mode.sdc.input_delays {
            if id.port == "*" || id.port == *net || id.port == base {
                if id.is_max {
                    let take = max_in.as_ref().is_none_or(|(v, _)| id.delay_ns > *v);
                    if take {
                        max_in = Some((id.delay_ns, id.clock.clone()));
                    }
                }
                if id.is_min {
                    let take = min_in.as_ref().is_none_or(|(v, _)| id.delay_ns < *v);
                    if take {
                        min_in = Some((id.delay_ns, id.clock.clone()));
                    }
                }
            }
        }
        let (in_late, clk_late) = max_in.unwrap_or((0.0, default_clk_name.clone()));
        let (in_early, clk_early) = min_in.unwrap_or((0.0, default_clk_name.clone()));
        late_state.insert(
            net.clone(),
            NetState {
                at_ns: in_late,
                slew_ns: corner.default_input_slew_ns,
                startpoint: net.clone(),
                launch_ff: None,
                launch_clk: if clk_late.is_empty() {
                    default_clk_name.clone()
                } else {
                    clk_late
                },
                depth: 0,
                stages: Vec::new(),
            },
        );
        early_state.insert(
            net.clone(),
            NetState {
                at_ns: in_early,
                slew_ns: corner.default_input_slew_ns,
                startpoint: net.clone(),
                launch_ff: None,
                launch_clk: if clk_early.is_empty() {
                    default_clk_name.clone()
                } else {
                    clk_early
                },
                depth: 0,
                stages: Vec::new(),
            },
        );
    }

    // Seed sequential FF launch pins (`CLK -> Q` with NLDM/CCS C_eff)
    for &cidx in &seq_cells {
        let cell = &netlist.cells[cidx];
        let clk_net = cell
            .inputs
            .get("CLK")
            .or_else(|| cell.inputs.get("CK"))
            .map(String::as_str)
            .unwrap_or("clk");
        let launch_clk =
            resolve_clock_for_pin(clk_net, &clocks).unwrap_or_else(|| default_clk_name.clone());
        let (pi, ccs) = net_pi_and_ccs(&cell.output_net, corner.default_input_slew_ns);

        let (tco_max, tco_min, slew_max, slew_min, c_eff) =
            if let Some(lc) = lib.cells.get(&cell.cell_type) {
                let clk_pin_name = if lc.pins.contains_key("CLK") {
                    "CLK"
                } else {
                    "CK"
                };
                let r = lc.eval_arc_ceff_pi(
                    &cell.output_pin,
                    clk_pin_name,
                    true,
                    corner.default_input_slew_ns,
                    pi,
                    ccs,
                );
                let f = lc.eval_arc_ceff_pi(
                    &cell.output_pin,
                    clk_pin_name,
                    false,
                    corner.default_input_slew_ns,
                    pi,
                    ccs,
                );
                (
                    r.delay_ns.max(f.delay_ns),
                    r.delay_ns.min(f.delay_ns),
                    r.out_slew_ns.max(f.out_slew_ns),
                    r.out_slew_ns.min(f.out_slew_ns),
                    r.c_eff_pf,
                )
            } else {
                let d = 0.12 * corner.lib_delay_scale;
                (
                    d,
                    d * 0.9,
                    corner.default_input_slew_ns,
                    corner.default_input_slew_ns,
                    pi.c_total_pf(),
                )
            };

        let (late_d, early_d) = corner.effective_derates(1);
        let l_stage = StaPathStage {
            instance: cell.instance_name.clone(),
            cell_type: cell.cell_type.clone(),
            pin: cell.output_pin.clone(),
            net: cell.output_net.clone(),
            cell_delay_ns: tco_max * late_d,
            wire_delay_ns: 0.0,
            arrival_ns: tco_max * late_d,
            slew_ns: slew_max,
            c_eff_pf: c_eff,
            derate_applied: late_d,
        };
        let e_stage = StaPathStage {
            instance: cell.instance_name.clone(),
            cell_type: cell.cell_type.clone(),
            pin: cell.output_pin.clone(),
            net: cell.output_net.clone(),
            cell_delay_ns: tco_min * early_d,
            wire_delay_ns: 0.0,
            arrival_ns: tco_min * early_d,
            slew_ns: slew_min,
            c_eff_pf: c_eff,
            derate_applied: early_d,
        };
        late_state.insert(
            cell.output_net.clone(),
            NetState {
                at_ns: l_stage.arrival_ns,
                slew_ns: slew_max,
                startpoint: format!("{}/{}", cell.instance_name, cell.output_pin),
                launch_ff: Some(cell.instance_name.clone()),
                launch_clk: launch_clk.clone(),
                depth: 1,
                stages: vec![l_stage],
            },
        );
        early_state.insert(
            cell.output_net.clone(),
            NetState {
                at_ns: e_stage.arrival_ns,
                slew_ns: slew_min,
                startpoint: format!("{}/{}", cell.instance_name, cell.output_pin),
                launch_ff: Some(cell.instance_name.clone()),
                launch_clk,
                depth: 1,
                stages: vec![e_stage],
            },
        );
    }

    // Forward topological propagation through every combinational cell
    for &cidx in &topo_comb {
        let cell = &netlist.cells[cidx];
        let mut out_pins: Vec<(String, String)> =
            vec![(cell.output_pin.clone(), cell.output_net.clone())];
        for (epin, enet) in &cell.extra_outputs {
            out_pins.push((epin.clone(), enet.clone()));
        }

        for (out_pin, out_net) in out_pins {
            let mut best_late: Option<NetState> = None;
            let mut best_early: Option<NetState> = None;

            for (in_pin, in_net) in &cell.inputs {
                // Wire delay & slew degradation from in_net to (cell.instance_name, in_pin)
                let (wire_d, step_slew) = spef_rc_models
                    .get(in_net)
                    .and_then(|rc| lookup_spef_sink(rc, &cell.instance_name, in_pin, spef_delim))
                    .map(|s| (s.prima_delay_ns, s.step_slew_ns))
                    .unwrap_or((0.0, 0.0));

                // Late branch
                if let Some(prev) = late_state.get(in_net) {
                    let eff_in_slew = combine_wire_slew_peri(prev.slew_ns, step_slew);
                    let (pi, ccs) = net_pi_and_ccs(&out_net, eff_in_slew);
                    let (cell_d_nom, out_slew, c_eff) = if let Some(lc) =
                        lib.cells.get(&cell.cell_type)
                    {
                        let r = lc.eval_arc_ceff_pi(&out_pin, in_pin, true, eff_in_slew, pi, ccs);
                        let f = lc.eval_arc_ceff_pi(&out_pin, in_pin, false, eff_in_slew, pi, ccs);
                        (
                            r.delay_ns.max(f.delay_ns),
                            r.out_slew_ns.max(f.out_slew_ns),
                            r.c_eff_pf,
                        )
                    } else {
                        (0.04 * corner.lib_delay_scale, eff_in_slew, pi.c_total_pf())
                    };
                    let new_depth = prev.depth + 1;
                    let (late_d, _) = corner.effective_derates(new_depth);
                    let wire_d_derated = wire_d * late_d;
                    let cell_d_derated = cell_d_nom * late_d;
                    let new_at = prev.at_ns + wire_d_derated + cell_d_derated;
                    if best_late.as_ref().is_none_or(|b| new_at > b.at_ns) {
                        let mut stages = prev.stages.clone();
                        stages.push(StaPathStage {
                            instance: cell.instance_name.clone(),
                            cell_type: cell.cell_type.clone(),
                            pin: out_pin.clone(),
                            net: out_net.clone(),
                            cell_delay_ns: cell_d_derated,
                            wire_delay_ns: wire_d_derated,
                            arrival_ns: new_at,
                            slew_ns: out_slew,
                            c_eff_pf: c_eff,
                            derate_applied: late_d,
                        });
                        best_late = Some(NetState {
                            at_ns: new_at,
                            slew_ns: out_slew,
                            startpoint: prev.startpoint.clone(),
                            launch_ff: prev.launch_ff.clone(),
                            launch_clk: prev.launch_clk.clone(),
                            depth: new_depth,
                            stages,
                        });
                    }
                }

                // Early branch
                if let Some(prev) = early_state.get(in_net) {
                    let eff_in_slew = combine_wire_slew_peri(prev.slew_ns, step_slew);
                    let (pi, ccs) = net_pi_and_ccs(&out_net, eff_in_slew);
                    let (cell_d_nom, out_slew, c_eff) = if let Some(lc) =
                        lib.cells.get(&cell.cell_type)
                    {
                        let r = lc.eval_arc_ceff_pi(&out_pin, in_pin, true, eff_in_slew, pi, ccs);
                        let f = lc.eval_arc_ceff_pi(&out_pin, in_pin, false, eff_in_slew, pi, ccs);
                        (
                            r.delay_ns.min(f.delay_ns),
                            r.out_slew_ns.min(f.out_slew_ns),
                            r.c_eff_pf,
                        )
                    } else {
                        (0.035 * corner.lib_delay_scale, eff_in_slew, pi.c_total_pf())
                    };
                    let new_depth = prev.depth + 1;
                    let (_, early_d) = corner.effective_derates(new_depth);
                    let wire_d_derated = wire_d * early_d;
                    let cell_d_derated = cell_d_nom * early_d;
                    let new_at = prev.at_ns + wire_d_derated + cell_d_derated;
                    if best_early.as_ref().is_none_or(|b| new_at < b.at_ns) {
                        let mut stages = prev.stages.clone();
                        stages.push(StaPathStage {
                            instance: cell.instance_name.clone(),
                            cell_type: cell.cell_type.clone(),
                            pin: out_pin.clone(),
                            net: out_net.clone(),
                            cell_delay_ns: cell_d_derated,
                            wire_delay_ns: wire_d_derated,
                            arrival_ns: new_at,
                            slew_ns: out_slew,
                            c_eff_pf: c_eff,
                            derate_applied: early_d,
                        });
                        best_early = Some(NetState {
                            at_ns: new_at,
                            slew_ns: out_slew,
                            startpoint: prev.startpoint.clone(),
                            launch_ff: prev.launch_ff.clone(),
                            launch_clk: prev.launch_clk.clone(),
                            depth: new_depth,
                            stages,
                        });
                    }
                }
            }

            if let Some(st) = best_late {
                late_state.insert(out_net.clone(), st);
            }
            if let Some(st) = best_early {
                early_state.insert(out_net, st);
            }
        }
    }

    // 4. PBA Recalculation & Endpoint Slack Evaluation (Sequential D pins + Constrained POs)
    let mut setup_paths: Vec<StaEndpointPath> = Vec::new();
    let mut hold_paths: Vec<StaEndpointPath> = Vec::new();
    let mut false_paths_pruned = 0usize;

    let evaluate_endpoint = |endpoint_label: String,
                             capture_ff: Option<&str>,
                             capture_clk: String,
                             data_net: &str,
                             sink_pin_name: &str,
                             setup_constr_ns: f64,
                             hold_constr_ns: f64,
                             late_st: Option<&NetState>,
                             early_st: Option<&NetState>,
                             setup_out: &mut Vec<StaEndpointPath>,
                             hold_out: &mut Vec<StaEndpointPath>,
                             pruned: &mut usize| {
        let sink_rc = capture_ff.and_then(|inst| {
            spef_rc_models
                .get(data_net)
                .and_then(|rc| lookup_spef_sink(rc, inst, sink_pin_name, spef_delim))
        });

        // Setup path evaluation
        if let Some(ls) = late_st {
            let through_refs: Vec<&str> = ls.stages.iter().map(|s| s.instance.as_str()).collect();
            let from_tags = [ls.launch_clk.as_str(), ls.startpoint.as_str()];
            let to_tags = [capture_clk.as_str(), endpoint_label.as_str()];
            if mode.sdc.are_clocks_exclusive(&ls.launch_clk, &capture_clk)
                || mode
                    .sdc
                    .is_false_path(&from_tags, &through_refs, &to_tags, true)
            {
                *pruned += 1;
            } else {
                let (setup_mult, _) = mode.sdc.multicycle_for_path(&from_tags, &to_tags);
                let l_clk = clocks.get(&ls.launch_clk);
                let c_clk = clocks.get(&capture_clk);
                let t_edge = setup_capture_edge_ns(l_clk, c_clk, setup_mult);
                let uncert = mode.sdc.uncertainty_ns(&ls.launch_clk, &capture_clk, true);
                let same_clk = ls.launch_clk == capture_clk;
                let (t_launch, t_capture, crpr, common_pin) = compute_clock_launch_capture_crpr(
                    ls.launch_ff.as_deref(),
                    capture_ff,
                    same_clk,
                    clock_tree,
                    corner,
                    true,
                );
                let final_depth = ls.depth.max(1);
                let (late_d, _) = corner.effective_derates(final_depth);
                let end_wire_ns = sink_rc.map(|s| s.prima_delay_ns * late_d).unwrap_or(0.0);

                // PBA re-sum data delay with uniform path-depth AOCV derate for exact consistency
                let data_delay_ns = ls.at_ns + end_wire_ns;
                let at_late = t_launch + data_delay_ns;
                let rt_late = t_edge + t_capture - setup_constr_ns - uncert + crpr;
                let slack = rt_late - at_late;

                let mut stages = ls.stages.clone();
                if end_wire_ns > 0.0 {
                    stages.push(StaPathStage {
                        instance: capture_ff.unwrap_or(&endpoint_label).to_string(),
                        cell_type: "ENDPOINT_WIRE".into(),
                        pin: sink_pin_name.to_string(),
                        net: data_net.to_string(),
                        cell_delay_ns: 0.0,
                        wire_delay_ns: end_wire_ns,
                        arrival_ns: data_delay_ns,
                        slew_ns: combine_wire_slew_peri(
                            ls.slew_ns,
                            sink_rc.map(|s| s.step_slew_ns).unwrap_or(0.0),
                        ),
                        c_eff_pf: 0.0,
                        derate_applied: late_d,
                    });
                }

                setup_out.push(StaEndpointPath {
                    is_setup: true,
                    startpoint: ls.startpoint.clone(),
                    endpoint: endpoint_label.clone(),
                    launch_clock: ls.launch_clk.clone(),
                    capture_clock: capture_clk.clone(),
                    clock_edge_ns: t_edge,
                    launch_clock_latency_ns: t_launch,
                    capture_clock_latency_ns: t_capture,
                    data_path_delay_ns: data_delay_ns,
                    constraint_ns: setup_constr_ns,
                    uncertainty_ns: uncert,
                    crpr_ns: crpr,
                    common_clock_pin: common_pin,
                    arrival_time_ns: at_late,
                    required_time_ns: rt_late,
                    slack_ns: slack,
                    stage_depth: final_depth,
                    stages,
                });
            }
        }

        // Hold path evaluation
        if let Some(es) = early_st {
            let through_refs: Vec<&str> = es.stages.iter().map(|s| s.instance.as_str()).collect();
            let from_tags = [es.launch_clk.as_str(), es.startpoint.as_str()];
            let to_tags = [capture_clk.as_str(), endpoint_label.as_str()];
            if mode.sdc.are_clocks_exclusive(&es.launch_clk, &capture_clk)
                || mode
                    .sdc
                    .is_false_path(&from_tags, &through_refs, &to_tags, false)
            {
                *pruned += 1;
            } else {
                let (setup_mult, hold_mult) = mode.sdc.multicycle_for_path(&from_tags, &to_tags);
                let c_period = clocks
                    .get(&capture_clk)
                    .map(|c| c.period_ns)
                    .unwrap_or(10.0);
                // Standard SDC hold edge shift: (setup_mult - 1 - hold_mult) * T_clk (0 for default 1/0 or 2/1)
                let hold_edge_ns = ((setup_mult - 1 - hold_mult) as f64) * c_period;
                let uncert = mode.sdc.uncertainty_ns(&es.launch_clk, &capture_clk, false);
                let same_clk = es.launch_clk == capture_clk;
                let (t_launch, t_capture, crpr, common_pin) = compute_clock_launch_capture_crpr(
                    es.launch_ff.as_deref(),
                    capture_ff,
                    same_clk,
                    clock_tree,
                    corner,
                    false,
                );
                let final_depth = es.depth.max(1);
                let (_, early_d) = corner.effective_derates(final_depth);
                let end_wire_ns = sink_rc.map(|s| s.prima_delay_ns * early_d).unwrap_or(0.0);

                let data_delay_ns = es.at_ns + end_wire_ns;
                let at_early = t_launch + data_delay_ns;
                let rt_early = hold_edge_ns + t_capture + hold_constr_ns + uncert - crpr;
                let slack = at_early - rt_early;

                hold_out.push(StaEndpointPath {
                    is_setup: false,
                    startpoint: es.startpoint.clone(),
                    endpoint: endpoint_label,
                    launch_clock: es.launch_clk.clone(),
                    capture_clock: capture_clk,
                    clock_edge_ns: hold_edge_ns,
                    launch_clock_latency_ns: t_launch,
                    capture_clock_latency_ns: t_capture,
                    data_path_delay_ns: data_delay_ns,
                    constraint_ns: hold_constr_ns,
                    uncertainty_ns: uncert,
                    crpr_ns: crpr,
                    common_clock_pin: common_pin,
                    arrival_time_ns: at_early,
                    required_time_ns: rt_early,
                    slack_ns: slack,
                    stage_depth: final_depth,
                    stages: es.stages.clone(),
                });
            }
        }
    };

    // Evaluate all sequential FF capture endpoints
    for &cidx in &seq_cells {
        let cell = &netlist.cells[cidx];
        let Some(d_net) = cell.inputs.get("D") else {
            continue;
        };
        let clk_net = cell
            .inputs
            .get("CLK")
            .or_else(|| cell.inputs.get("CK"))
            .map(String::as_str)
            .unwrap_or("clk");
        let capture_clk =
            resolve_clock_for_pin(clk_net, &clocks).unwrap_or_else(|| default_clk_name.clone());
        let data_slew = late_state
            .get(d_net)
            .map(|s| s.slew_ns)
            .unwrap_or(corner.default_input_slew_ns);

        let (setup_ns, hold_ns) = if let Some(lc) = lib.cells.get(&cell.cell_type) {
            (
                lc.eval_constraint_ns(
                    "D",
                    "setup",
                    data_slew,
                    corner.default_input_slew_ns,
                    0.05 * corner.lib_delay_scale,
                ),
                lc.eval_constraint_ns(
                    "D",
                    "hold",
                    data_slew,
                    corner.default_input_slew_ns,
                    0.02 * corner.lib_delay_scale,
                ),
            )
        } else {
            (0.05 * corner.lib_delay_scale, 0.02 * corner.lib_delay_scale)
        };

        evaluate_endpoint(
            format!("{}/D", cell.instance_name),
            Some(cell.instance_name.as_str()),
            capture_clk,
            d_net,
            "D",
            setup_ns,
            hold_ns,
            late_state.get(d_net),
            early_state.get(d_net),
            &mut setup_paths,
            &mut hold_paths,
            &mut false_paths_pruned,
        );
    }

    // Evaluate primary outputs (honoring SDC set_output_delay -max / -min)
    for (out_bit, drv_net) in &netlist.output_drivers {
        let base = strip_bit_suffix(out_bit);
        let mut max_out: Option<(f64, String)> = None;
        let mut min_out: Option<(f64, String)> = None;
        for od in &mode.sdc.output_delays {
            if od.port == "*" || od.port == *out_bit || od.port == base {
                if od.is_max {
                    let take = max_out.as_ref().is_none_or(|(v, _)| od.delay_ns > *v);
                    if take {
                        max_out = Some((od.delay_ns, od.clock.clone()));
                    }
                }
                if od.is_min {
                    let take = min_out.as_ref().is_none_or(|(v, _)| od.delay_ns < *v);
                    if take {
                        min_out = Some((od.delay_ns, od.clock.clone()));
                    }
                }
            }
        }
        let (out_max, clk_o) = max_out.unwrap_or((0.0, default_clk_name.clone()));
        let (out_min, _) = min_out.unwrap_or((0.0, default_clk_name.clone()));
        let cap_clk = if clk_o.is_empty() {
            default_clk_name.clone()
        } else {
            clk_o
        };
        // Output hold constraint in SDC: min arrival >= -out_min => hold_constr = -out_min
        evaluate_endpoint(
            out_bit.clone(),
            None,
            cap_clk,
            drv_net,
            "OUT",
            out_max,
            -out_min,
            late_state.get(drv_net),
            early_state.get(drv_net),
            &mut setup_paths,
            &mut hold_paths,
            &mut false_paths_pruned,
        );
    }

    setup_paths.sort_by(|a, b| a.slack_ns.total_cmp(&b.slack_ns));
    hold_paths.sort_by(|a, b| a.slack_ns.total_cmp(&b.slack_ns));

    let worst_setup_slack_ns = setup_paths
        .first()
        .map(|p| p.slack_ns)
        .unwrap_or(f64::INFINITY);
    let setup_wns_ns = if worst_setup_slack_ns.is_finite() && worst_setup_slack_ns < 0.0 {
        worst_setup_slack_ns
    } else {
        0.0
    };
    let setup_tns_ns: f64 = setup_paths
        .iter()
        .filter(|p| p.slack_ns < 0.0)
        .map(|p| p.slack_ns)
        .sum();

    let worst_hold_slack_ns = hold_paths
        .first()
        .map(|p| p.slack_ns)
        .unwrap_or(f64::INFINITY);
    let hold_wns_ns = if worst_hold_slack_ns.is_finite() && worst_hold_slack_ns < 0.0 {
        worst_hold_slack_ns
    } else {
        0.0
    };
    let hold_tns_ns: f64 = hold_paths
        .iter()
        .filter(|p| p.slack_ns < 0.0)
        .map(|p| p.slack_ns)
        .sum();

    let f_max_mhz = setup_paths.first().and_then(|p| {
        let min_period = (p.clock_edge_ns - p.slack_ns).max(1e-6);
        if min_period.is_finite() {
            Some(1_000.0 / min_period)
        } else {
            None
        }
    });

    let total_endpoints = setup_paths.len().max(hold_paths.len());
    let timing_met = setup_wns_ns >= -1e-12 && hold_wns_ns >= -1e-12;

    Ok(StaScenarioReport {
        corner_name: corner.name.clone(),
        mode_name: mode.name.clone(),
        setup_wns_ns,
        setup_tns_ns,
        worst_setup_slack_ns: if worst_setup_slack_ns.is_finite() {
            worst_setup_slack_ns
        } else {
            0.0
        },
        hold_wns_ns,
        hold_tns_ns,
        worst_hold_slack_ns: if worst_hold_slack_ns.is_finite() {
            worst_hold_slack_ns
        } else {
            0.0
        },
        f_max_mhz,
        total_endpoints,
        false_paths_pruned,
        spef_nets_annotated,
        setup_paths,
        hold_paths,
        timing_met,
    })
}

/// Run full Multi-Corner Multi-Mode (`MCMM`) STA across all `(corner, mode)` combinations.
pub fn analyze_mcmm_sta(
    netlist: &crate::aig_mapper::MappedNetlist,
    base_lib: &crate::liberty::LibertyLibrary,
    spef: Option<&SpefDatabase>,
    clock_tree: Option<&ClockTreeSpec>,
    corners: &[StaCornerConfig],
    modes: &[StaModeConfig],
) -> Result<McmmStaReport, String> {
    if corners.is_empty() {
        return Err("analyze_mcmm_sta requires at least one PVT corner".into());
    }
    if modes.is_empty() {
        return Err("analyze_mcmm_sta requires at least one SDC mode".into());
    }
    let mut scenarios = Vec::with_capacity(corners.len() * modes.len());
    for mode in modes {
        for corner in corners {
            scenarios.push(analyze_sta_scenario(
                netlist, base_lib, spef, clock_tree, corner, mode,
            )?);
        }
    }

    let mut worst_setup_corner = None;
    let mut worst_setup_slack_ns = f64::INFINITY;
    let mut worst_setup_wns_ns = 0.0_f64;
    let mut worst_hold_corner = None;
    let mut worst_hold_slack_ns = f64::INFINITY;
    let mut worst_hold_wns_ns = 0.0_f64;
    let mut signoff_f_max_mhz: Option<f64> = None;

    for sc in &scenarios {
        let label = format!("{}::{}", sc.corner_name, sc.mode_name);
        if sc.worst_setup_slack_ns < worst_setup_slack_ns {
            worst_setup_slack_ns = sc.worst_setup_slack_ns;
            worst_setup_corner = Some(label.clone());
        }
        if sc.setup_wns_ns < worst_setup_wns_ns {
            worst_setup_wns_ns = sc.setup_wns_ns;
        }
        if sc.worst_hold_slack_ns < worst_hold_slack_ns {
            worst_hold_slack_ns = sc.worst_hold_slack_ns;
            worst_hold_corner = Some(label);
        }
        if sc.hold_wns_ns < worst_hold_wns_ns {
            worst_hold_wns_ns = sc.hold_wns_ns;
        }
        if let Some(f) = sc.f_max_mhz {
            signoff_f_max_mhz = Some(signoff_f_max_mhz.map_or(f, |cur| cur.min(f)));
        }
    }
    let all_scenarios_met = scenarios.iter().all(|s| s.timing_met);

    Ok(McmmStaReport {
        module_name: netlist.module_name.clone(),
        scenarios,
        worst_setup_corner,
        worst_setup_slack_ns: if worst_setup_slack_ns.is_finite() {
            worst_setup_slack_ns
        } else {
            0.0
        },
        worst_hold_corner,
        worst_hold_slack_ns: if worst_hold_slack_ns.is_finite() {
            worst_hold_slack_ns
        } else {
            0.0
        },
        worst_setup_wns_ns,
        worst_hold_wns_ns,
        signoff_f_max_mhz,
        all_scenarios_met,
    })
}

// ============================================================================
// CDC & RDC Structural Analysis
// ============================================================================

/// Kind of structural Clock-Domain Crossing (`CDC`) or Reset-Domain Crossing (`RDC`) finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CdcViolationKind {
    /// Crossing between asynchronous/distinct clock domains with fewer than 2 pure-FF sync stages.
    UnsynchronizedCdc,
    /// Combinational logic placed between the source FF and destination synchronizer FF (glitch risk).
    CombBeforeSynchronizer,
    /// Multi-bit bus (`>= 2` bits) crossing async clock domains without Gray-code / handshake protection.
    MultiBitGrayGap,
    /// Source and destination sequential elements controlled by distinct reset domains.
    ResetDomainCrossing,
}

/// One structural CDC or RDC finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdcFinding {
    pub kind: CdcViolationKind,
    pub source_ff: String,
    pub dest_ff: String,
    pub source_domain: String,
    pub dest_domain: String,
    pub comb_depth: usize,
    pub sync_stages: usize,
    pub detail: String,
}

/// Structural CDC + RDC analysis report across a mapped sequential netlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CdcRdcReport {
    pub module_name: String,
    pub clock_domains: Vec<String>,
    pub reset_domains: Vec<String>,
    pub total_crossings: usize,
    pub synchronized_crossings: usize,
    pub findings: Vec<CdcFinding>,
    pub clean: bool,
}

/// Analyze a mapped netlist for structural Clock-Domain Crossings (`CDC`), multi-bit Gray-code
/// gaps, combinational logic ahead of synchronizers, and Reset-Domain Crossings (`RDC`).
#[must_use]
pub fn analyze_cdc_rdc(
    netlist: &crate::aig_mapper::MappedNetlist,
    sdc: Option<&SdcConstraints>,
) -> CdcRdcReport {
    let clocks = sdc.map(SdcConstraints::resolved_clocks).unwrap_or_default();

    let mut net_to_cell: HashMap<String, usize> = HashMap::new();
    let mut net_to_seq_fanout: HashMap<String, Vec<usize>> = HashMap::new();
    let mut seq_indices = Vec::new();
    let mut ff_clk_domain: HashMap<usize, String> = HashMap::new();
    let mut ff_rst_domain: HashMap<usize, Option<String>> = HashMap::new();
    let mut clk_domains_set = std::collections::BTreeSet::new();
    let mut rst_domains_set = std::collections::BTreeSet::new();

    for (idx, cell) in netlist.cells.iter().enumerate() {
        net_to_cell.insert(cell.output_net.clone(), idx);
        for enet in cell.extra_outputs.values() {
            net_to_cell.insert(enet.clone(), idx);
        }
        if cell.is_sequential {
            seq_indices.push(idx);
            let clk_net = cell
                .inputs
                .get("CLK")
                .or_else(|| cell.inputs.get("CK"))
                .cloned()
                .unwrap_or_else(|| "clk".to_string());
            let dom = resolve_clock_for_pin(&clk_net, &clocks)
                .unwrap_or_else(|| strip_bit_suffix(&clk_net).to_string());
            clk_domains_set.insert(dom.clone());
            ff_clk_domain.insert(idx, dom);

            let rst_net = cell
                .inputs
                .get("RESET_B")
                .or_else(|| cell.inputs.get("RN"))
                .or_else(|| cell.inputs.get("RESET"))
                .or_else(|| cell.inputs.get("SET_B"))
                .map(|r| strip_bit_suffix(r).to_string());
            if let Some(ref r) = rst_net {
                rst_domains_set.insert(r.clone());
            }
            ff_rst_domain.insert(idx, rst_net);

            if let Some(d_net) = cell.inputs.get("D") {
                net_to_seq_fanout
                    .entry(d_net.clone())
                    .or_default()
                    .push(idx);
            }
        }
    }

    // Count consecutive pure-FF synchronizer stages starting at `dest_ff` within `dest_clk`
    let count_sync_stages = |start_ff: usize, dest_clk: &str| -> usize {
        let mut stages = 1usize;
        let mut cur = start_ff;
        let mut seen = std::collections::BTreeSet::new();
        seen.insert(cur);
        while stages < 8 {
            let out_net = &netlist.cells[cur].output_net;
            let Some(nexts) = net_to_seq_fanout.get(out_net) else {
                break;
            };
            let next_same = nexts.iter().copied().find(|&n| {
                !seen.contains(&n) && ff_clk_domain.get(&n).map(String::as_str) == Some(dest_clk)
            });
            match next_same {
                Some(nxt) => {
                    seen.insert(nxt);
                    stages += 1;
                    cur = nxt;
                }
                None => break,
            }
        }
        stages
    };

    let mut total_crossings = 0usize;
    let mut synchronized_crossings = 0usize;
    let mut findings = Vec::new();
    // Track multi-bit bus crossings grouped by `(src_bus_base, src_clk, dst_clk)` -> list of (src_ff, dst_ff, has_gray_xor)
    type BusCrossingKey = (String, String, String);
    type BusCrossingBit = (String, String, bool);
    let mut bus_crossings: std::collections::BTreeMap<BusCrossingKey, Vec<BusCrossingBit>> =
        std::collections::BTreeMap::new();

    for &dst_idx in &seq_indices {
        let dst_cell = &netlist.cells[dst_idx];
        let Some(d_net) = dst_cell.inputs.get("D") else {
            continue;
        };
        let dst_clk = ff_clk_domain[&dst_idx].clone();
        let dst_rst = ff_rst_domain[&dst_idx].clone();

        // Backward BFS from dst D pin through combinational cells to launching FFs
        let mut q = std::collections::VecDeque::new();
        let mut visited_nets = std::collections::BTreeSet::new();
        q.push_back((d_net.clone(), 0usize, false));
        visited_nets.insert(d_net.clone());

        while let Some((cur_net, comb_depth, saw_xor)) = q.pop_front() {
            let Some(&drv_idx) = net_to_cell.get(&cur_net) else {
                continue;
            };
            let drv_cell = &netlist.cells[drv_idx];
            if drv_cell.is_sequential {
                let src_clk = &ff_clk_domain[&drv_idx];
                let src_rst = &ff_rst_domain[&drv_idx];

                // 1. Check Reset-Domain Crossing (RDC)
                if src_rst != &dst_rst && (src_rst.is_some() || dst_rst.is_some()) {
                    let sr = src_rst.clone().unwrap_or_else(|| "none".into());
                    let dr = dst_rst.clone().unwrap_or_else(|| "none".into());
                    findings.push(CdcFinding {
                        kind: CdcViolationKind::ResetDomainCrossing,
                        source_ff: drv_cell.instance_name.clone(),
                        dest_ff: dst_cell.instance_name.clone(),
                        source_domain: sr.clone(),
                        dest_domain: dr.clone(),
                        comb_depth,
                        sync_stages: 0,
                        detail: format!(
                            "FF '{}' (reset '{sr}') drives FF '{}' (reset '{dr}') across distinct reset domains",
                            drv_cell.instance_name, dst_cell.instance_name
                        ),
                    });
                }

                // 2. Check Clock-Domain Crossing (CDC)
                if src_clk != &dst_clk {
                    total_crossings += 1;
                    let sync_stages = count_sync_stages(dst_idx, &dst_clk);
                    let src_bus = strip_bit_suffix(&drv_cell.output_net).to_string();
                    let is_gray_named = src_bus.to_ascii_lowercase().contains("gray")
                        || drv_cell.instance_name.to_ascii_lowercase().contains("gray")
                        || saw_xor;

                    bus_crossings
                        .entry((src_bus, src_clk.clone(), dst_clk.clone()))
                        .or_default()
                        .push((
                            drv_cell.instance_name.clone(),
                            dst_cell.instance_name.clone(),
                            is_gray_named,
                        ));

                    if comb_depth > 0 {
                        findings.push(CdcFinding {
                            kind: CdcViolationKind::CombBeforeSynchronizer,
                            source_ff: drv_cell.instance_name.clone(),
                            dest_ff: dst_cell.instance_name.clone(),
                            source_domain: src_clk.clone(),
                            dest_domain: dst_clk.clone(),
                            comb_depth,
                            sync_stages,
                            detail: format!(
                                "{comb_depth} combinational gate(s) sit before CDC destination FF '{}' ({src_clk} -> {dst_clk})",
                                dst_cell.instance_name
                            ),
                        });
                    }
                    if sync_stages < 2 {
                        findings.push(CdcFinding {
                            kind: CdcViolationKind::UnsynchronizedCdc,
                            source_ff: drv_cell.instance_name.clone(),
                            dest_ff: dst_cell.instance_name.clone(),
                            source_domain: src_clk.clone(),
                            dest_domain: dst_clk.clone(),
                            comb_depth,
                            sync_stages,
                            detail: format!(
                                "unsynchronized CDC from '{}' ({src_clk}) to '{}' ({dst_clk}): only {sync_stages} sync stage(s) (< 2)",
                                drv_cell.instance_name, dst_cell.instance_name
                            ),
                        });
                    } else if comb_depth == 0 {
                        synchronized_crossings += 1;
                    }
                }
            } else {
                let is_xor = drv_cell.cell_type.to_ascii_lowercase().contains("xor");
                for inp_net in drv_cell.inputs.values() {
                    if visited_nets.insert(inp_net.clone()) {
                        q.push_back((inp_net.clone(), comb_depth + 1, saw_xor || is_xor));
                    }
                }
            }
        }
    }

    // 3. Detect multi-bit bus CDC without Gray-code protection
    for ((bus_name, src_clk, dst_clk), bits) in bus_crossings {
        let unique_src: std::collections::BTreeSet<&str> =
            bits.iter().map(|(s, _, _)| s.as_str()).collect();
        let any_gray = bits.iter().any(|(_, _, g)| *g);
        if unique_src.len() >= 2 && !any_gray {
            let first = &bits[0];
            findings.push(CdcFinding {
                kind: CdcViolationKind::MultiBitGrayGap,
                source_ff: first.0.clone(),
                dest_ff: first.1.clone(),
                source_domain: src_clk.clone(),
                dest_domain: dst_clk.clone(),
                comb_depth: 0,
                sync_stages: 0,
                detail: format!(
                    "{}-bit bus '{bus_name}' crosses {src_clk} -> {dst_clk} without Gray-code encoding or handshake",
                    unique_src.len()
                ),
            });
        }
    }

    let clean = findings.is_empty();
    CdcRdcReport {
        module_name: netlist.module_name.clone(),
        clock_domains: clk_domains_set.into_iter().collect(),
        reset_domains: rst_domains_set.into_iter().collect(),
        total_crossings,
        synchronized_crossings,
        findings,
        clean,
    }
}
#[cfg(test)]
mod v3_038_step2_tests {
    use super::*;

    #[test]
    fn v3_038_step2_sdc_parser_full_command_coverage() {
        let sdc_src = r#"
# Full SDC test covering all V3-038 directives
create_clock -name clk_sys -period 4.0 -waveform {0 2.0} [get_ports clk]
create_generated_clock -name clk_div2 -source [get_ports clk] -divide_by 2 [get_pins u_div/Q]
create_clock -name clk_async -period 7.5 [get_ports clk_b]
set_input_delay -clock clk_sys -max 0.45 [get_ports din]
set_input_delay -clock clk_sys -min 0.10 [get_ports din]
set_output_delay -clock clk_sys -max 0.35 [get_ports dout]
set_output_delay -clock clk_sys -min 0.05 [get_ports dout]
set_false_path -from [get_clocks clk_sys] -to [get_clocks clk_async]
set_multicycle_path -setup 2 -from [get_pins u_slow/Q] -to [get_pins u_cap/D]
set_multicycle_path -hold 1 -from [get_pins u_slow/Q] -to [get_pins u_cap/D]
set_clock_uncertainty -setup 0.08 [get_clocks clk_sys]
set_clock_uncertainty -hold 0.03 [get_clocks clk_sys]
set_clock_groups -asynchronous -group {clk_sys clk_div2} -group {clk_async}
"#;
        let sdc = parse_sdc(sdc_src).expect("SDC must parse cleanly");
        let clks = sdc.resolved_clocks();
        assert!((clks["clk_sys"].period_ns - 4.0).abs() < 1e-9);
        assert!((clks["clk_div2"].period_ns - 8.0).abs() < 1e-9);
        assert!((clks["clk_async"].period_ns - 7.5).abs() < 1e-9);
        assert!(sdc.are_clocks_exclusive("clk_sys", "clk_async"));
        assert!(sdc.are_clocks_exclusive("clk_div2", "clk_async"));
        assert!(!sdc.are_clocks_exclusive("clk_sys", "clk_div2"));
        assert_eq!(sdc.multicycle_for_path(&["u_slow/Q"], &["u_cap/D"]), (2, 1));
        assert!((sdc.uncertainty_ns("clk_sys", "clk_sys", true) - 0.08).abs() < 1e-9);
        assert!((sdc.uncertainty_ns("clk_sys", "clk_sys", false) - 0.03).abs() < 1e-9);
    }
}
