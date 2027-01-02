//! Track 10A (#182) — SHA-256 Sealed `ep-em` Sparse 2D/3D Laplace-Poisson Oracle Dump.
//! Emits exact FVM grids and extracted Maxwell capacitance / RLGC / 3D transmon results
//! for independent live SciPy `scipy.sparse.linalg.spsolve` differential auditing.

use ep_em::{
    build_snapped_axis, build_tline_grids, build_transmon_3d_grid, extract_maxwell_capacitance_2d,
    extract_transmission_line_2d, extract_transmon_3d_capacitance, BoundaryKind, CrossSectionKind,
    Grid2D, TransmissionLineRequest, Transmon3DEmRequest, EPS0_F_PER_M,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Grid2DDump {
    xs: Vec<f64>,
    ys: Vec<f64>,
    cell_er: Vec<f64>,
    node_cond: Vec<i32>,
    left_bc: BoundaryKind,
    right_bc: BoundaryKind,
    bottom_bc: BoundaryKind,
    top_bc: BoundaryKind,
}

impl From<&Grid2D> for Grid2DDump {
    fn from(g: &Grid2D) -> Self {
        Self {
            xs: g.xs.clone(),
            ys: g.ys.clone(),
            cell_er: g.cell_er.clone(),
            node_cond: g.node_cond.clone(),
            left_bc: g.left_bc,
            right_bc: g.right_bc,
            bottom_bc: g.bottom_bc,
            top_bc: g.top_bc,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Grid3DDump {
    xs: Vec<f64>,
    ys: Vec<f64>,
    zs: Vec<f64>,
    cell_er: Vec<f64>,
    node_cond: Vec<i32>,
    outer_bc: BoundaryKind,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StratifiedCase {
    grid: Grid2DDump,
    analytic_cap_f_per_m: f64,
    ep_cap_matrix_f_per_m: Vec<Vec<f64>>,
    ep_max_rel_residual: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TlineRequestDump {
    kind: CrossSectionKind,
    substrate_er: f64,
    tan_delta: f64,
    freq_ghz: f64,
}

impl From<&TransmissionLineRequest> for TlineRequestDump {
    fn from(r: &TransmissionLineRequest) -> Self {
        Self {
            kind: r.kind,
            substrate_er: r.substrate_er,
            tan_delta: r.tan_delta,
            freq_ghz: r.freq_ghz,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TlineCase {
    name: String,
    request: TlineRequestDump,
    grid_diel: Grid2DDump,
    grid_vac: Grid2DDump,
    ep_report: ep_em::TransmissionLineReport,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Transmon3DCase {
    grid: Grid3DDump,
    ep_report: ep_em::Transmon3DEmReport,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OraclePayload {
    stratified_2d: StratifiedCase,
    microstrip_50ohm: TlineCase,
    diff_microstrip: TlineCase,
    transmon_3d: Transmon3DCase,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SealedDump {
    schema: String,
    crate_name: String,
    payload_json: String,
    payload_sha256: String,
}

fn main() {
    // 1. Exact stratified 2-layer parallel plate
    let xs = build_snapped_axis(vec![0.0, 0.01], 2e-4, 17);
    let ys = build_snapped_axis(vec![0.0, 0.001, 0.002], 1e-4, 17);
    let (nx, ny) = (xs.len(), ys.len());
    let mut cell_er = vec![1.0; (nx - 1) * (ny - 1)];
    for cj in 0..(ny - 1) {
        let ym = 0.5 * (ys[cj] + ys[cj + 1]);
        let er = if ym < 0.001 { 4.0 } else { 12.0 };
        for ci in 0..(nx - 1) {
            cell_er[cj * (nx - 1) + ci] = er;
        }
    }
    let mut node_cond = vec![-1i32; nx * ny];
    for i in 0..nx {
        node_cond[i] = 0;
        node_cond[(ny - 1) * nx + i] = 1;
    }
    let strat_grid = Grid2D {
        xs,
        ys,
        cell_er,
        node_cond,
        left_bc: BoundaryKind::NeumannOpen,
        right_bc: BoundaryKind::NeumannOpen,
        bottom_bc: BoundaryKind::DirichletGround,
        top_bc: BoundaryKind::NeumannOpen,
    };
    let strat_rep = extract_maxwell_capacitance_2d(&strat_grid).expect("stratified solve");
    let analytic_c = EPS0_F_PER_M * 0.01 / (0.001 / 4.0 + 0.001 / 12.0);

    // 2. 50-ohm FR-4 microstrip
    let ms_req = TransmissionLineRequest {
        kind: CrossSectionKind::Microstrip,
        trace_width_mm: 0.38,
        copper_thickness_mm: 0.035,
        substrate_height_mm: 0.20,
        upper_height_mm: 0.20,
        spacing_mm: 0.20,
        substrate_er: 4.4,
        tan_delta: 0.018,
        length_mm: 25.0,
        freq_ghz: 5.0,
        grid_nx: 55,
        grid_ny: 39,
    };
    let (ms_diel, ms_vac) = build_tline_grids(&ms_req).expect("microstrip grids");
    let ms_rep = extract_transmission_line_2d(&ms_req).expect("microstrip solve");

    // 3. Coupled differential microstrip
    let diff_req = TransmissionLineRequest {
        kind: CrossSectionKind::DifferentialMicrostrip,
        trace_width_mm: 0.25,
        copper_thickness_mm: 0.035,
        substrate_height_mm: 0.20,
        upper_height_mm: 0.20,
        spacing_mm: 0.15,
        substrate_er: 4.2,
        tan_delta: 0.015,
        length_mm: 30.0,
        freq_ghz: 5.0,
        grid_nx: 57,
        grid_ny: 37,
    };
    let (diff_diel, diff_vac) = build_tline_grids(&diff_req).expect("diff grids");
    let diff_rep = extract_transmission_line_2d(&diff_req).expect("diff solve");

    // 4. 3D planar superconducting transmon (19x19x11 grid so SciPy direct sparse LU finishes in <1s)
    let tm_req = Transmon3DEmRequest {
        pad_w_um: 460.0,
        pad_h_um: 190.0,
        pad_gap_um: 40.0,
        substrate_er: 11.7,
        pocket_margin_um: 120.0,
        substrate_thickness_um: 350.0,
        air_height_um: 350.0,
        grid_nxy: 19,
        grid_nz: 11,
    };
    let tm_grid = build_transmon_3d_grid(&tm_req).expect("transmon 3D grid");
    let tm_rep = extract_transmon_3d_capacitance(&tm_req).expect("transmon 3D solve");

    let payload = OraclePayload {
        stratified_2d: StratifiedCase {
            grid: Grid2DDump::from(&strat_grid),
            analytic_cap_f_per_m: analytic_c,
            ep_cap_matrix_f_per_m: strat_rep.cap_matrix_f_per_m,
            ep_max_rel_residual: strat_rep.max_rel_residual,
        },
        microstrip_50ohm: TlineCase {
            name: "microstrip_50ohm_fr4".into(),
            request: TlineRequestDump::from(&ms_req),
            grid_diel: Grid2DDump::from(&ms_diel),
            grid_vac: Grid2DDump::from(&ms_vac),
            ep_report: ms_rep,
        },
        diff_microstrip: TlineCase {
            name: "diff_microstrip_fr4".into(),
            request: TlineRequestDump::from(&diff_req),
            grid_diel: Grid2DDump::from(&diff_diel),
            grid_vac: Grid2DDump::from(&diff_vac),
            ep_report: diff_rep,
        },
        transmon_3d: Transmon3DCase {
            grid: Grid3DDump {
                xs: tm_grid.xs,
                ys: tm_grid.ys,
                zs: tm_grid.zs,
                cell_er: tm_grid.cell_er,
                node_cond: tm_grid.node_cond,
                outer_bc: tm_grid.outer_bc,
            },
            ep_report: tm_rep,
        },
    };

    let payload_json = serde_json::to_string(&payload).expect("serialize payload");
    let mut hasher = Sha256::new();
    hasher.update(payload_json.as_bytes());
    let hash_hex = format!("{:x}", hasher.finalize());

    let sealed = SealedDump {
        schema: "ep-em-scipy-oracle/1".into(),
        crate_name: "ep-em".into(),
        payload_json,
        payload_sha256: hash_hex,
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&sealed).expect("serialize sealed dump")
    );
}
