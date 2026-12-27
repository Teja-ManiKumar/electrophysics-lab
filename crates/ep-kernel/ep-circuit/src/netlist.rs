//! Netlist builder — node-name interning and element stamps, mirroring
//! `packages/physics-engine/src/mna.mjs` → `createNetlist`. Node index 0 is
//! the ground reference.

use crate::devices::{BjtParams, DiodeParams, VcvsParams};
use crate::mosfet::MosfetParams;
use crate::va_compiler::VaInstance;
use std::collections::HashMap;

/// Single real pole or real-form complex conjugate pole pair for a passive N-port rational macromodel.
#[derive(Debug, Clone)]
pub enum MacromodelPole {
    /// Real LHP pole `pole < 0` with symmetric real residue matrix `residue` (`N x N`).
    Real { pole: f64, residue: Vec<Vec<f64>> },
    /// Complex-conjugate LHP pole pair `sigma +/- j*omega` (`sigma < 0`, `omega > 0`) with
    /// symmetric real residue matrices `r1`, `r2` (`N x N`).
    ConjPair {
        sigma: f64,
        omega: f64,
        r1: Vec<Vec<f64>>,
        r2: Vec<Vec<f64>>,
    },
}

/// Passivity-enforced N-port rational admittance macromodel stamped directly into DC/AC/Transient MNA.
/// Represents `I(s) = (D + s*E + sum_k Y_k(s)) * V(s)` referenced to ground (node 0).
#[derive(Debug, Clone)]
pub struct PassiveMacromodel {
    pub port_nodes: Vec<usize>,
    pub d_mat: Vec<Vec<f64>>,
    pub e_mat: Vec<Vec<f64>>,
    pub poles: Vec<MacromodelPole>,
}

impl PassiveMacromodel {
    /// Exact DC admittance matrix `Y(0) = D + sum_real (-R/a) + sum_conj (-2*sigma*R1 - 2*omega*R2)/(sigma^2 + omega^2)`.
    pub fn dc_admittance(&self) -> Vec<Vec<f64>> {
        let n = self.port_nodes.len();
        let mut y = self.d_mat.clone();
        for p in &self.poles {
            match p {
                MacromodelPole::Real { pole, residue } => {
                    let k = -1.0 / pole;
                    for (y_row, r_row) in y.iter_mut().zip(residue.iter()).take(n) {
                        for (yv, &rv) in y_row.iter_mut().zip(r_row.iter()).take(n) {
                            *yv += k * rv;
                        }
                    }
                }
                MacromodelPole::ConjPair {
                    sigma,
                    omega,
                    r1,
                    r2,
                } => {
                    let det = sigma * sigma + omega * omega;
                    let k1 = -2.0 * sigma / det;
                    let k2 = -2.0 * omega / det;
                    for (i, y_row) in y.iter_mut().enumerate().take(n) {
                        for (j, yv) in y_row.iter_mut().enumerate().take(n) {
                            *yv += k1 * r1[i][j] + k2 * r2[i][j];
                        }
                    }
                }
            }
        }
        y
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ElementKind {
    Resistor,
    VSource,
    ISource,
    Mosfet,
    Diode,
    Bjt,
    Vcvs,
    VerilogA,
    Macromodel,
}

#[derive(Debug, Clone)]
pub struct Element {
    pub kind: ElementKind,
    pub label: String,
    /// Terminal node indices (ground = 0). Meaning per kind:
    ///   R/I: [a, b] current leaves a, enters b
    ///   V:   [a, b] branch eq v_a − v_b − V = 0; branch current leaves a
    ///   Q:   [g, d, s]
    pub nodes: [usize; 3],
    pub r: f64,
    pub v: f64,
    pub i: f64,
    /// Fourth terminal node index (used by 4-terminal VCVS / Op-Amp for in-).
    pub node4: usize,
    pub mosfet: Option<MosfetParams>,
    pub diode: Option<DiodeParams>,
    pub bjt: Option<BjtParams>,
    pub vcvs: Option<VcvsParams>,
    pub va_device: Option<VaInstance>,
    pub macromodel: Option<PassiveMacromodel>,
    /// Permanent post-breakdown fault: gate tied to source through `gate_short_r`.
    pub gate_shorted: bool,
    pub gate_short_r: f64,
}

impl Element {
    pub fn is_v_source(&self) -> bool {
        self.kind == ElementKind::VSource
    }
}

#[derive(Debug, Clone)]
pub struct Netlist {
    pub node_names: Vec<String>,
    node_index: HashMap<String, usize>,
    pub elements: Vec<Element>,
}

impl Netlist {
    /// `node_names[0]` is the ground reference (V = 0).
    pub fn new(node_names: &[&str]) -> Self {
        Self {
            node_names: node_names.iter().map(|s| s.to_string()).collect(),
            node_index: node_names
                .iter()
                .enumerate()
                .map(|(i, s)| (s.to_string(), i))
                .collect(),
            elements: Vec::new(),
        }
    }

    pub fn n_nodes(&self) -> usize {
        self.node_names.len()
    }

    pub fn node_index(&self, name: &str) -> Option<usize> {
        self.node_index.get(name).copied()
    }

    fn idx(&self, name: &str) -> usize {
        *self.node_index.get(name).expect("unknown node name")
    }

    /// Ensure a node exists (interning dynamically if absent) and return its index.
    pub fn ensure_node(&mut self, name: &str) -> usize {
        if name == "0" || name.eq_ignore_ascii_case("gnd") {
            return 0;
        }
        if let Some(&idx) = self.node_index.get(name) {
            return idx;
        }
        let idx = self.node_names.len();
        self.node_names.push(name.to_string());
        self.node_index.insert(name.to_string(), idx);
        idx
    }

    pub fn add_diode(&mut self, anode: &str, cathode: &str, params: DiodeParams, label: &str) {
        let (ia, ic) = (self.idx(anode), self.idx(cathode));
        self.elements.push(Element {
            kind: ElementKind::Diode,
            label: label.to_string(),
            nodes: [ia, ic, 0],
            node4: 0,
            r: 0.0,
            v: 0.0,
            i: 0.0,
            mosfet: None,
            diode: Some(params),
            bjt: None,
            vcvs: None,
            va_device: None,
            macromodel: None,
            gate_shorted: false,
            gate_short_r: 0.0,
        });
    }

    /// Add an Ebers-Moll BJT with terminal order `(base, collector, emitter)`.
    pub fn add_bjt(&mut self, label: &str, b: &str, c: &str, e: &str, params: BjtParams) {
        let (ib, ic, ie) = (self.idx(b), self.idx(c), self.idx(e));
        self.elements.push(Element {
            kind: ElementKind::Bjt,
            label: label.to_string(),
            nodes: [ib, ic, ie],
            node4: 0,
            r: 0.0,
            v: 0.0,
            i: 0.0,
            mosfet: None,
            diode: None,
            bjt: Some(params),
            vcvs: None,
            va_device: None,
            macromodel: None,
            gate_shorted: false,
            gate_short_r: 0.0,
        });
    }

    /// Add a 4-terminal VCVS or rail-clamped Op-Amp (`out+`, `out-`, `in+`, `in-`).
    pub fn add_vcvs(
        &mut self,
        label: &str,
        out_p: &str,
        out_n: &str,
        in_p: &str,
        in_n: &str,
        params: VcvsParams,
    ) {
        let (iop, ion, iip, iin) = (
            self.idx(out_p),
            self.idx(out_n),
            self.idx(in_p),
            self.idx(in_n),
        );
        self.elements.push(Element {
            kind: ElementKind::Vcvs,
            label: label.to_string(),
            nodes: [iop, ion, iip],
            node4: iin,
            r: 0.0,
            v: 0.0,
            i: 0.0,
            mosfet: None,
            diode: None,
            bjt: None,
            vcvs: Some(params),
            va_device: None,
            macromodel: None,
            gate_shorted: false,
            gate_short_r: 0.0,
        });
    }

    /// Convenience: single-ended op-amp (`in+`, `in-`, `out`, referenced to ground).
    pub fn add_opamp(
        &mut self,
        label: &str,
        in_p: &str,
        in_n: &str,
        out: &str,
        params: VcvsParams,
    ) {
        let gnd = self.node_names[0].clone();
        self.add_vcvs(label, out, &gnd, in_p, in_n, params);
    }

    pub fn add_resistor(&mut self, a: &str, b: &str, r: f64, label: &str) {
        let (ia, ib) = (self.idx(a), self.idx(b));
        self.elements.push(Element {
            kind: ElementKind::Resistor,
            label: label.to_string(),
            nodes: [ia, ib, 0],
            r,
            v: 0.0,
            i: 0.0,
            node4: 0,
            mosfet: None,
            diode: None,
            bjt: None,
            vcvs: None,
            va_device: None,
            macromodel: None,
            gate_shorted: false,
            gate_short_r: 0.0,
        });
    }

    pub fn add_v_source(&mut self, a: &str, b: &str, v: f64, label: &str) {
        let (ia, ib) = (self.idx(a), self.idx(b));
        self.elements.push(Element {
            kind: ElementKind::VSource,
            label: label.to_string(),
            nodes: [ia, ib, 0],
            r: 0.0,
            v,
            i: 0.0,
            node4: 0,
            mosfet: None,
            diode: None,
            bjt: None,
            vcvs: None,
            va_device: None,
            macromodel: None,
            gate_shorted: false,
            gate_short_r: 0.0,
        });
    }

    pub fn add_i_source(&mut self, a: &str, b: &str, i: f64, label: &str) {
        let (ia, ib) = (self.idx(a), self.idx(b));
        self.elements.push(Element {
            kind: ElementKind::ISource,
            label: label.to_string(),
            nodes: [ia, ib, 0],
            r: 0.0,
            v: 0.0,
            i,
            node4: 0,
            mosfet: None,
            diode: None,
            bjt: None,
            vcvs: None,
            va_device: None,
            macromodel: None,
            gate_shorted: false,
            gate_short_r: 0.0,
        });
    }

    pub fn add_mosfet(&mut self, label: &str, g: &str, d: &str, s: &str, params: MosfetParams) {
        let (ig, id_, is_) = (self.idx(g), self.idx(d), self.idx(s));
        self.elements.push(Element {
            kind: ElementKind::Mosfet,
            label: label.to_string(),
            nodes: [ig, id_, is_],
            r: 0.0,
            v: 0.0,
            i: 0.0,
            node4: 0,
            mosfet: Some(params),
            diode: None,
            bjt: None,
            vcvs: None,
            va_device: None,
            macromodel: None,
            gate_shorted: false,
            gate_short_r: 1.0,
        });
    }

    /// Voltage sources in stamp order (branch-current unknowns follow node order).
    pub fn v_sources(&self) -> Vec<&Element> {
        self.elements.iter().filter(|e| e.is_v_source()).collect()
    }

    pub fn v_source_count(&self) -> usize {
        self.v_sources().len()
    }

    pub fn mosfet_mut(&mut self, label: &str) -> Option<&mut Element> {
        self.elements
            .iter_mut()
            .find(|e| e.kind == ElementKind::Mosfet && e.label == label)
    }

    pub fn resistor_mut(&mut self, label: &str) -> Option<&mut Element> {
        self.elements
            .iter_mut()
            .find(|e| e.kind == ElementKind::Resistor && e.label == label)
    }

    pub fn element(&self, label: &str) -> Option<&Element> {
        self.elements.iter().find(|e| e.label == label)
    }

    /// Attach a compiled Verilog-A compact model instance to the netlist.
    pub fn add_va_device(
        &mut self,
        label: &str,
        port_node_names: &[&str],
        module: crate::va_compiler::CompiledVaModule,
        params: std::collections::BTreeMap<String, f64>,
        temp_k: f64,
    ) {
        let mut port_nodes: Vec<usize> = port_node_names
            .iter()
            .map(|n| self.ensure_node(n))
            .collect();
        for internal in &module.internal_nodes {
            let iname = format!("{label}__{internal}");
            port_nodes.push(self.ensure_node(&iname));
        }
        let n0 = port_nodes.first().copied().unwrap_or(0);
        let n1 = port_nodes.get(1).copied().unwrap_or(0);
        let n2 = port_nodes.get(2).copied().unwrap_or(0);
        let n3 = port_nodes.get(3).copied().unwrap_or(0);
        self.elements.push(Element {
            kind: ElementKind::VerilogA,
            label: label.to_string(),
            nodes: [n0, n1, n2],
            node4: n3,
            r: 0.0,
            v: 0.0,
            i: 0.0,
            mosfet: None,
            diode: None,
            bjt: None,
            vcvs: None,
            va_device: Some(VaInstance {
                module,
                port_nodes,
                params,
                temp_k,
            }),
            macromodel: None,
            gate_shorted: false,
            gate_short_r: 1.0,
        });
    }

    /// Attach a passivity-enforced N-port rational state-space admittance macromodel (TODO V3-028).
    pub fn add_passive_macromodel(
        &mut self,
        label: &str,
        port_node_names: &[&str],
        d_mat: Vec<Vec<f64>>,
        e_mat: Vec<Vec<f64>>,
        poles: Vec<MacromodelPole>,
    ) {
        let port_nodes: Vec<usize> = port_node_names
            .iter()
            .map(|n| self.ensure_node(n))
            .collect();
        let n0 = port_nodes.first().copied().unwrap_or(0);
        let n1 = port_nodes.get(1).copied().unwrap_or(0);
        let n2 = port_nodes.get(2).copied().unwrap_or(0);
        let n3 = port_nodes.get(3).copied().unwrap_or(0);
        self.elements.push(Element {
            kind: ElementKind::Macromodel,
            label: label.to_string(),
            nodes: [n0, n1, n2],
            node4: n3,
            r: 0.0,
            v: 0.0,
            i: 0.0,
            mosfet: None,
            diode: None,
            bjt: None,
            vcvs: None,
            va_device: None,
            macromodel: Some(PassiveMacromodel {
                port_nodes,
                d_mat,
                e_mat,
                poles,
            }),
            gate_shorted: false,
            gate_short_r: 1.0,
        });
    }
}
