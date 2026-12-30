//! TODO V3-067 — High-Order Adaptive Open-System Solvers, Krylov Subspace Propagation,
//! Sparse Liouvillian Steady-State Nullspace Solver & QRT Correlation Spectra.
//!
//! Implements:
//! - Embedded adaptive explicit Runge-Kutta solvers with continuous dense output:
//!   - **Tsit5 (5/4)**: 7-stage FSAL 5th-order pair with 4th-order dense polynomial output
//!     (Tsitouras 2011).
//!   - **Vern7 (7/6)**: 10-stage 7th-order pair with lazy 7th-order dense polynomial output
//!     (Verner 2010).
//!   - **Vern9 (9/8)**: 16-stage 9th-order pair with step-hit output / cubic Hermite interior
//!     interpolation (Verner 2010).
//! - PI step-size controller (`rtol`, `atol`, safety `0.9`, fail-closed on NaN/max_steps/min_dt).
//! - Krylov subspace time propagation (`exp(-i H dt)|psi>` via full-reorthogonalization Lanczos
//!   for Hermitian operators and Arnoldi for general operators, using `QObj::expm` Padé `[13/13]`
//!   and Saad residual adaptive substepping).
//! - Sparse CSR Liouvillian superoperator assembly (`L = -i(H ⊗ I - I ⊗ H^T) + Σ γ (L ⊗ L* -
//!   ½ L†L ⊗ I - ½ I ⊗ (L†L)^T)` in row-major `vec(ρ)` layout).
//! - Steady-state nullspace solver (`L vec(ρ_ss) = 0, Tr(ρ_ss) = 1`) via direct partial-pivoted
//!   complex LU or restarted Jacobi-preconditioned GMRES(30).
//! - Quantum Regression Theorem two-time correlations `C(τ) = ⟨A(τ)B(0)⟩_ss`, exact Liouvillian
//!   resolvent spectrum `S(ω) = -2 Re Tr[A (L - iωI)^{-1} (B ρ_ss - ⟨B⟩ ρ_ss)]`, radix-2 FFT,
//!   and emission/fluorescence spectrum analyzers (Jaynes-Cummings vacuum Rabi & Mollow triplet).
//!
//! Zero external runtime dependencies, wasm32-compatible, `#![forbid(unsafe_code)]`.

use crate::qobj::{create, destroy, pauli_i, pauli_z, QComplex, QObj};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::TAU;

// ---------------------------------------------------------------------------
// Published Butcher Tableaux: Tsit5 (5/4), Vern7 (7/6), Vern9 (9/8)
// ---------------------------------------------------------------------------

const TSIT5_C: [f64; 7] = [0.0, 0.161, 0.327, 0.9, 0.9800255409045097, 1.0, 1.0];

const TSIT5_A: [[f64; 7]; 7] = [
    [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    [0.161, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    [
        -0.008480655492356989,
        0.335480655492357,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        2.8971530571054935,
        -6.359448489975075,
        4.3622954328695815,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        5.325864828439257,
        -11.748883564062828,
        7.4955393428898365,
        -0.09249506636175525,
        0.0,
        0.0,
        0.0,
    ],
    [
        5.86145544294642,
        -12.92096931784711,
        8.159367898576159,
        -0.071584973281401,
        -0.028269050394068383,
        0.0,
        0.0,
    ],
    [
        0.09646076681806523,
        0.01,
        0.4798896504144996,
        1.379008574103742,
        -3.290069515436081,
        2.324710524099774,
        0.0,
    ],
];

const TSIT5_BTILDE: [f64; 7] = [
    -0.0017800110522257714,
    -0.0008164344596567469,
    0.007880878010261995,
    -0.1447110071732629,
    0.5823571654525552,
    -0.45808210592918697,
    0.015151515151515152,
];

/// Tsit5 order-4 continuous dense-output coefficients `b_i(θ) = Σ_p r[i][p] * θ^(p+1)`.
const TSIT5_INTERP: [[f64; 4]; 7] = [
    [
        1.0,
        -2.763706197274826,
        2.9132554618219126,
        -1.0530884977290216,
    ],
    [0.0, 0.13169999999999998, -0.2234, 0.1017],
    [
        0.0,
        3.9302962368947516,
        -5.941033872131505,
        2.490627285651253,
    ],
    [
        0.0,
        -12.411077166933676,
        30.33818863028232,
        -16.548102889244902,
    ],
    [0.0, 37.50931341651104, -88.1789048947664, 47.37952196281928],
    [
        0.0,
        -27.896526289197286,
        65.09189467479366,
        -34.87065786149661,
    ],
    [0.0, 1.5, -4.0, 2.5],
];

const VERN7_C: [f64; 10] = [
    0.0,
    0.005,
    0.10888888888888888,
    0.16333333333333333,
    0.4555,
    0.6095094489978381,
    0.884,
    0.925,
    1.0,
    1.0,
];

const VERN7_A: [[f64; 10]; 10] = [
    [0.0; 10],
    [0.005, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    [
        -1.07679012345679,
        1.185679012345679,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.04083333333333333,
        0.0,
        0.1225,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.6389139236255726,
        0.0,
        -2.455672638223657,
        2.272258714598084,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        -2.6615773750187572,
        0.0,
        10.804513886456137,
        -8.3539146573962,
        0.820487594956657,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        6.067741434696772,
        0.0,
        -24.711273635911088,
        20.427517930788895,
        -1.9061579788166472,
        1.006172249242068,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        12.054670076253203,
        0.0,
        -49.75478495046899,
        41.142888638604674,
        -4.461760149974004,
        2.042334822239175,
        -0.09834843665406107,
        0.0,
        0.0,
        0.0,
    ],
    [
        10.138146522881808,
        0.0,
        -42.6411360317175,
        35.76384003992257,
        -4.3480228403929075,
        2.0098622683770357,
        0.3487490460338272,
        -0.27143900510483127,
        0.0,
        0.0,
    ],
    [
        -45.030072034298676,
        0.0,
        187.3272437654589,
        -154.02882369350186,
        18.56465306347536,
        -7.141809679295079,
        1.3088085781613787,
        0.0,
        0.0,
        0.0,
    ],
];

const VERN7_B: [f64; 10] = [
    0.04715561848627222,
    0.0,
    0.0,
    0.25750564298434153,
    0.26216653977412624,
    0.15216092656738558,
    0.4939969170032485,
    -0.29430311714032503,
    0.08131747232495111,
    0.0,
];

const VERN7_BTILDE: [f64; 10] = [
    0.002547011879931045,
    0.0,
    0.0,
    -0.00965839487279575,
    0.04206470975639691,
    -0.0666822437469301,
    0.2650097464621281,
    -0.29430311714032503,
    0.08131747232495111,
    -0.02029518466335628,
];

const VERN7_EXTRA_C: [f64; 6] = [1.0, 0.29, 0.125, 0.25, 0.53, 0.79];

const VERN7_EXTRA_A: [[f64; 16]; 6] = [
    [
        0.04715561848627222,
        0.0,
        0.0,
        0.25750564298434153,
        0.2621665397741262,
        0.15216092656738558,
        0.49399691700324844,
        -0.29430311714032503,
        0.0813174723249511,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.0523222769159969,
        0.0,
        0.0,
        0.22495861826705715,
        0.017443709248776376,
        -0.007669379876829393,
        0.03435896044073285,
        -0.0410209723009395,
        0.025651133005205617,
        0.0,
        -0.0160443457,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.053053341257859085,
        0.0,
        0.0,
        0.12195301011401886,
        0.017746840737602496,
        -0.0005928372667681495,
        0.008381833970853752,
        -0.01293369259698612,
        0.009412056815253861,
        0.0,
        -0.005353253107275676,
        -0.06666729992455811,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.03887903257436304,
        0.0,
        0.0,
        -0.0024403203308301317,
        -0.0013928917214672623,
        -0.00047446291558680135,
        0.00039207932413159514,
        -0.00040554733285128004,
        0.00019897093147716726,
        0.0,
        -0.00010278198793179169,
        0.03385661513870267,
        0.1814893063199928,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.05723681204690013,
        0.0,
        0.0,
        0.22265948066761182,
        0.12344864200186899,
        0.04006332526666491,
        -0.05269894848581452,
        0.04765971214244523,
        -0.02138895885042213,
        0.0,
        0.015193891064036402,
        0.12060546716289655,
        -0.022779423016187374,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.051372038802756814,
        0.0,
        0.0,
        0.5414214473439406,
        0.350399806692184,
        0.14193112269692182,
        0.10527377478429423,
        -0.031081847805874016,
        -0.007401883149519145,
        0.0,
        -0.006377932504865363,
        -0.17325495908361865,
        -0.18228156777622026,
        0.0,
        0.0,
        0.0,
    ],
];

const VERN7_INTERP: [[f64; 7]; 16] = [
    [
        1.0,
        -8.413387198332767,
        33.675508884490895,
        -70.80159089484886,
        80.64695108301298,
        -47.19413969837522,
        11.133813442539243,
    ],
    [0.0; 7],
    [0.0; 7],
    [
        0.0,
        8.754921980674396,
        -88.4596828699771,
        346.9017638429916,
        -629.2580030059837,
        529.6773755604193,
        -167.35886986514018,
    ],
    [
        0.0,
        8.913387586637922,
        -90.06081846893218,
        353.1807459217058,
        -640.6476819744374,
        539.2646279047156,
        -170.38809442991547,
    ],
    [
        0.0,
        5.1733120298478,
        -52.271115900055385,
        204.9853867374073,
        -371.8306118563603,
        312.9880934374529,
        -98.89290352172495,
    ],
    [
        0.0,
        16.79537744079696,
        -169.70040000059728,
        665.4937727009246,
        -1207.1638892336007,
        1016.1291515818546,
        -321.06001557237494,
    ],
    [
        0.0,
        -10.005997536098665,
        101.1005433052275,
        -396.47391512378437,
        719.1787707014183,
        -605.3681033918824,
        191.27439892797935,
    ],
    [
        0.0,
        2.764708833638599,
        -27.934602637390462,
        109.54779186137893,
        -198.7128113064482,
        167.26633571640318,
        -52.85010499525706,
    ],
    [0.0; 7],
    [
        0.0,
        -2.1696320280163506,
        22.016696037569876,
        -86.90152427798948,
        159.22388973861476,
        -135.9618306534588,
        43.792401183280006,
    ],
    [
        0.0,
        -4.890070188793804,
        22.75407737425176,
        -30.78034218537731,
        -2.797194317207249,
        31.369456637508403,
        -15.655927320381801,
    ],
    [
        0.0,
        10.862170929551967,
        -50.542971417827104,
        68.37148040407511,
        6.213326521632409,
        -69.68006323194157,
        34.776056794509195,
    ],
    [
        0.0,
        -11.37286691922923,
        130.79058078246717,
        -488.65113677785604,
        832.2148793276441,
        -664.7743368554426,
        201.79288044241662,
    ],
    [
        0.0,
        -5.919778732715007,
        63.27679965889219,
        -265.432682088738,
        520.1009254140611,
        -467.412109533902,
        155.3868452824017,
    ],
    [
        0.0,
        -10.492146197961823,
        105.35538525188011,
        -409.43975011988937,
        732.831448907654,
        -606.3044574733512,
        188.0495196316683,
    ],
];

const VERN9_C: [f64; 16] = [
    0.0,
    0.03462,
    0.09702435063878045,
    0.14553652595817068,
    0.561,
    0.22900791159048503,
    0.544992088409515,
    0.645,
    0.48375,
    0.06757,
    0.25,
    0.6590650618730999,
    0.8206,
    0.9012,
    1.0,
    1.0,
];

const VERN9_A: [[f64; 16]; 16] = [
    [0.0; 16],
    [
        0.03462, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    ],
    [
        -0.03893354388572875,
        0.13595789452450918,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.03638413148954267,
        0.0,
        0.10915239446862801,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        2.0257639143939694,
        0.0,
        -7.638023836496291,
        6.173259922102322,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.05112275589406061,
        0.0,
        0.0,
        0.17708237945550218,
        0.0008027762409222536,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.13160063579752163,
        0.0,
        0.0,
        -0.2957276252669636,
        0.08781378035642955,
        0.6213052975225274,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.07166666666666667,
        0.0,
        0.0,
        0.0,
        0.0,
        0.33055335789153195,
        0.2427799754418014,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.071806640625,
        0.0,
        0.0,
        0.0,
        0.0,
        0.3294380283228177,
        0.1165190029271823,
        -0.034013671875,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.04836757646340646,
        0.0,
        0.0,
        0.0,
        0.0,
        0.03928989925676164,
        0.10547409458903446,
        -0.021438652846483126,
        -0.10412291746271944,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        -0.026645614872014785,
        0.0,
        0.0,
        0.0,
        0.0,
        0.03333333333333333,
        -0.1631072244872467,
        0.03396081684127761,
        0.1572319413814626,
        0.21522674780318796,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.03689009248708622,
        0.0,
        0.0,
        0.0,
        0.0,
        -0.1465181576725543,
        0.2242577768172024,
        0.02294405717066073,
        -0.0035850052905728597,
        0.08669223316444385,
        0.43838406519683376,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        -0.4866012215113341,
        0.0,
        0.0,
        0.0,
        0.0,
        -6.304602650282853,
        -0.2812456182894729,
        -2.679019236219849,
        0.5188156639241577,
        1.3653531876033418,
        5.8850910885039465,
        2.8028087862720628,
        0.0,
        0.0,
        0.0,
        0.0,
    ],
    [
        0.4185367457753472,
        0.0,
        0.0,
        0.0,
        0.0,
        6.724547581906459,
        -0.42544428016461133,
        3.3432791530012653,
        0.6170816631175374,
        -0.9299661239399329,
        -6.099948804751011,
        -3.002206187889399,
        0.2553202529443446,
        0.0,
        0.0,
        0.0,
    ],
    [
        -0.7793740861228848,
        0.0,
        0.0,
        0.0,
        0.0,
        -13.937342538107776,
        1.2520488533793563,
        -14.691500408016868,
        -0.494705058533141,
        2.2429749091462368,
        13.367893803828643,
        14.396650486650687,
        -0.79758133317768,
        0.4409353709534278,
        0.0,
        0.0,
    ],
    [
        2.0580513374668867,
        0.0,
        0.0,
        0.0,
        0.0,
        22.357937727968032,
        0.9094981099755646,
        35.89110098240264,
        -3.442515027624454,
        -4.865481358036369,
        -18.909803813543427,
        -34.26354448030452,
        1.2647565216956427,
        0.0,
        0.0,
        0.0,
    ],
];

const VERN9_B: [f64; 16] = [
    0.014611976858423152,
    0.0,
    0.0,
    0.0,
    0.0,
    0.0,
    0.0,
    -0.3915211862331339,
    0.23109325002895065,
    0.12747667699928525,
    0.2246434176204158,
    0.5684352689748513,
    0.058258715572158275,
    0.13643174034822156,
    0.030570139830827976,
    0.0,
];

const VERN9_BTILDE: [f64; 16] = [
    -0.005357988290444578,
    0.0,
    0.0,
    0.0,
    0.0,
    0.0,
    0.0,
    -2.583020491182464,
    0.14252253154686625,
    0.013420653512688676,
    -0.02867296291409493,
    2.624999655215792,
    -0.2825509643291537,
    0.13643174034822156,
    0.030570139830827976,
    -0.04834231373823958,
];

// ---------------------------------------------------------------------------
// Adaptive ODE Configuration & Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RkSolver {
    Tsit5,
    Vern7,
    Vern9,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdaptiveOdeConfig {
    pub solver: RkSolver,
    pub rtol: f64,
    pub atol: f64,
    pub initial_dt: Option<f64>,
    pub min_dt: f64,
    pub max_dt: f64,
    pub max_steps: usize,
}

impl Default for AdaptiveOdeConfig {
    fn default() -> Self {
        Self {
            solver: RkSolver::Tsit5,
            rtol: 1e-8,
            atol: 1e-10,
            initial_dt: None,
            min_dt: 1e-14,
            max_dt: f64::INFINITY,
            max_steps: 200_000,
        }
    }
}

impl AdaptiveOdeConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !self.rtol.is_finite() || self.rtol <= 0.0 {
            return Err("AdaptiveOdeConfig rtol must be finite and > 0".into());
        }
        if !self.atol.is_finite() || self.atol <= 0.0 {
            return Err("AdaptiveOdeConfig atol must be finite and > 0".into());
        }
        if !self.min_dt.is_finite() || self.min_dt <= 0.0 {
            return Err("AdaptiveOdeConfig min_dt must be finite and > 0".into());
        }
        if self.max_dt.is_nan() || self.max_dt <= 0.0 || self.max_dt < self.min_dt {
            return Err("AdaptiveOdeConfig max_dt must be >= min_dt and > 0".into());
        }
        if let Some(dt0) = self.initial_dt {
            if !dt0.is_finite() || dt0 <= 0.0 {
                return Err("AdaptiveOdeConfig initial_dt must be finite and > 0".into());
            }
        }
        if self.max_steps == 0 {
            return Err("AdaptiveOdeConfig max_steps must be >= 1".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OdeSolution {
    pub times: Vec<f64>,
    pub states: Vec<Vec<QComplex>>,
    pub accepted_steps: usize,
    pub rejected_steps: usize,
    pub n_evals: usize,
    pub max_err_norm: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LindbladTrajectory {
    pub times: Vec<f64>,
    pub states: Vec<QObj>,
    pub accepted_steps: usize,
    pub rejected_steps: usize,
    pub n_evals: usize,
    pub max_trace_err: f64,
    pub max_herm_err: f64,
    pub min_eigenvalue: f64,
}

/// Integrate complex ODE `dy/dt = rhs(t, y)` over `[t_eval[0], t_eval.last()]` with PI adaptive
/// step control and dense output evaluation at all strictly increasing `t_eval` points.
pub fn integrate_ode_complex<F>(
    mut rhs: F,
    y0: &[QComplex],
    t_eval: &[f64],
    config: &AdaptiveOdeConfig,
) -> Result<OdeSolution, String>
where
    F: FnMut(f64, &[QComplex], &mut [QComplex]) -> Result<(), String>,
{
    config.validate()?;
    if y0.is_empty() {
        return Err("ODE initial state y0 cannot be empty".into());
    }
    if y0.iter().any(|c| !c.is_finite()) {
        return Err("ODE initial state y0 contains non-finite value".into());
    }
    if t_eval.is_empty() {
        return Err("ODE t_eval cannot be empty".into());
    }
    if t_eval.iter().any(|t| !t.is_finite()) {
        return Err("ODE t_eval contains non-finite time".into());
    }
    for w in t_eval.windows(2) {
        if w[1] < w[0] {
            return Err("ODE t_eval must be non-decreasing".into());
        }
    }

    let n = y0.len();
    let t_start = t_eval[0];
    let t_end = *t_eval.last().unwrap();
    let mut states = Vec::with_capacity(t_eval.len());
    states.push(y0.to_vec());
    if t_eval.len() == 1 || t_end == t_start {
        for _ in 1..t_eval.len() {
            states.push(y0.to_vec());
        }
        return Ok(OdeSolution {
            times: t_eval.to_vec(),
            states,
            accepted_steps: 0,
            rejected_steps: 0,
            n_evals: 0,
            max_err_norm: 0.0,
        });
    }

    let err_order = match config.solver {
        RkSolver::Tsit5 => 5.0,
        RkSolver::Vern7 => 7.0,
        RkSolver::Vern9 => 9.0,
    };
    let alpha_pi = 0.7 / err_order;
    let beta_pi = 0.4 / err_order;

    let mut y = y0.to_vec();
    let mut y_new = vec![QComplex::ZERO; n];
    let mut y_tmp = vec![QComplex::ZERO; n];
    let mut err_vec = vec![QComplex::ZERO; n];
    let mut k_buf: Vec<Vec<QComplex>> = (0..16).map(|_| vec![QComplex::ZERO; n]).collect();
    let mut n_evals = 1usize;
    rhs(t_start, &y, &mut k_buf[0])?;

    let span = t_end - t_start;
    let mut dt = config
        .initial_dt
        .unwrap_or_else(|| {
            let f0_norm = rms_err_norm(&k_buf[0], &y, config.atol, config.rtol);
            let h0 = if f0_norm > 1e-12 && f0_norm.is_finite() {
                (0.05 / f0_norm).min(0.1 * span)
            } else {
                0.05 * span
            };
            h0.clamp(config.min_dt, config.max_dt.min(span))
        })
        .clamp(config.min_dt, config.max_dt.min(span));

    let mut t = t_start;
    let mut prev_err = 1e-4_f64;
    let mut accepted = 0usize;
    let mut rejected = 0usize;
    let mut max_err_norm = 0.0_f64;
    let mut next_eval_idx = 1usize;
    while next_eval_idx < t_eval.len() && t_eval[next_eval_idx] == t_start {
        states.push(y.clone());
        next_eval_idx += 1;
    }

    for _step in 0..config.max_steps {
        if next_eval_idx >= t_eval.len() {
            break;
        }
        let rem = t_end - t;
        if rem <= 0.0 {
            break;
        }
        let mut h = dt.min(rem).min(config.max_dt);
        // For Vern9, clamp step cleanly to hit requested output points at full 9th-order accuracy.
        if config.solver == RkSolver::Vern9 && next_eval_idx < t_eval.len() {
            let dist_next = t_eval[next_eval_idx] - t;
            if dist_next > 0.0 && dist_next < h {
                h = dist_next;
            }
        }
        if h < config.min_dt && h < rem - 1e-15 * span.max(1.0) {
            return Err(format!(
                "Adaptive ODE step size {h:.3e} fell below min_dt {:.3e} at t={t:.6e}",
                config.min_dt
            ));
        }

        let err_norm = match config.solver {
            RkSolver::Tsit5 => {
                for s in 1..7 {
                    for i in 0..n {
                        let mut sum = QComplex::ZERO;
                        for (j, &a_sj) in TSIT5_A[s].iter().enumerate().take(s) {
                            if a_sj != 0.0 {
                                sum = sum.c_add(k_buf[j][i].scale(a_sj));
                            }
                        }
                        y_tmp[i] = y[i].c_add(sum.scale(h));
                    }
                    rhs(t + TSIT5_C[s] * h, &y_tmp, &mut k_buf[s])?;
                    n_evals += 1;
                }
                y_new.copy_from_slice(&y_tmp); // FSAL: stage 6 used TSIT5_B weights
                for i in 0..n {
                    let mut e = QComplex::ZERO;
                    for (s, &bt) in TSIT5_BTILDE.iter().enumerate() {
                        if bt != 0.0 {
                            e = e.c_add(k_buf[s][i].scale(bt));
                        }
                    }
                    err_vec[i] = e.scale(h);
                }
                embedded_err_norm(&err_vec, &y, &y_new, config.atol, config.rtol)
            }
            RkSolver::Vern7 => {
                for s in 1..10 {
                    for i in 0..n {
                        let mut sum = QComplex::ZERO;
                        for (j, &a_sj) in VERN7_A[s].iter().enumerate().take(s) {
                            if a_sj != 0.0 {
                                sum = sum.c_add(k_buf[j][i].scale(a_sj));
                            }
                        }
                        y_tmp[i] = y[i].c_add(sum.scale(h));
                    }
                    rhs(t + VERN7_C[s] * h, &y_tmp, &mut k_buf[s])?;
                    n_evals += 1;
                }
                for i in 0..n {
                    let mut sum = QComplex::ZERO;
                    let mut e = QComplex::ZERO;
                    for s in 0..10 {
                        if VERN7_B[s] != 0.0 {
                            sum = sum.c_add(k_buf[s][i].scale(VERN7_B[s]));
                        }
                        if VERN7_BTILDE[s] != 0.0 {
                            e = e.c_add(k_buf[s][i].scale(VERN7_BTILDE[s]));
                        }
                    }
                    y_new[i] = y[i].c_add(sum.scale(h));
                    err_vec[i] = e.scale(h);
                }
                embedded_err_norm(&err_vec, &y, &y_new, config.atol, config.rtol)
            }
            RkSolver::Vern9 => {
                for s in 1..16 {
                    for i in 0..n {
                        let mut sum = QComplex::ZERO;
                        for (j, &a_sj) in VERN9_A[s].iter().enumerate().take(s) {
                            if a_sj != 0.0 {
                                sum = sum.c_add(k_buf[j][i].scale(a_sj));
                            }
                        }
                        y_tmp[i] = y[i].c_add(sum.scale(h));
                    }
                    rhs(t + VERN9_C[s] * h, &y_tmp, &mut k_buf[s])?;
                    n_evals += 1;
                }
                for i in 0..n {
                    let mut sum = QComplex::ZERO;
                    let mut e = QComplex::ZERO;
                    for s in 0..16 {
                        if VERN9_B[s] != 0.0 {
                            sum = sum.c_add(k_buf[s][i].scale(VERN9_B[s]));
                        }
                        if VERN9_BTILDE[s] != 0.0 {
                            e = e.c_add(k_buf[s][i].scale(VERN9_BTILDE[s]));
                        }
                    }
                    y_new[i] = y[i].c_add(sum.scale(h));
                    err_vec[i] = e.scale(h);
                }
                embedded_err_norm(&err_vec, &y, &y_new, config.atol, config.rtol)
            }
        };

        if !err_norm.is_finite() || y_new.iter().any(|c| !c.is_finite()) {
            return Err(format!("Adaptive ODE diverged (NaN/Inf) at t={t:.6e}"));
        }

        if err_norm <= 1.0 {
            let t_new = t + h;
            accepted += 1;
            max_err_norm = max_err_norm.max(err_norm);

            // Evaluate dense output lazily for any t_eval strictly inside (t, t_new].
            let mut vern7_extras_ready = false;
            let mut k_end_saved: Option<Vec<QComplex>> = None;
            while next_eval_idx < t_eval.len()
                && t_eval[next_eval_idx] <= t_new + 1e-14 * span.max(1.0)
            {
                let te = t_eval[next_eval_idx];
                if (te - t_new).abs() <= 1e-14 * span.max(1.0) {
                    states.push(y_new.clone());
                } else {
                    let theta = ((te - t) / h).clamp(0.0, 1.0);
                    let interp = match config.solver {
                        RkSolver::Tsit5 => {
                            let mut out = y.clone();
                            let t2 = theta * theta;
                            let t3 = t2 * theta;
                            let t4 = t3 * theta;
                            for (s, rc) in TSIT5_INTERP.iter().enumerate() {
                                let w = rc[0] * theta + rc[1] * t2 + rc[2] * t3 + rc[3] * t4;
                                if w != 0.0 {
                                    let wh = w * h;
                                    for i in 0..n {
                                        out[i] = out[i].c_add(k_buf[s][i].scale(wh));
                                    }
                                }
                            }
                            out
                        }
                        RkSolver::Vern7 => {
                            if !vern7_extras_ready {
                                for ex in 0..6 {
                                    let s = 10 + ex;
                                    for i in 0..n {
                                        let mut sum = QComplex::ZERO;
                                        for (j, &a_sj) in
                                            VERN7_EXTRA_A[ex].iter().enumerate().take(s)
                                        {
                                            if a_sj != 0.0 {
                                                sum = sum.c_add(k_buf[j][i].scale(a_sj));
                                            }
                                        }
                                        y_tmp[i] = y[i].c_add(sum.scale(h));
                                    }
                                    rhs(t + VERN7_EXTRA_C[ex] * h, &y_tmp, &mut k_buf[s])?;
                                    n_evals += 1;
                                }
                                vern7_extras_ready = true;
                            }
                            let mut out = y.clone();
                            let mut tp = [0.0_f64; 7];
                            tp[0] = theta;
                            for p in 1..7 {
                                tp[p] = tp[p - 1] * theta;
                            }
                            for (s, rc) in VERN7_INTERP.iter().enumerate() {
                                let mut w = 0.0_f64;
                                for p in 0..7 {
                                    w += rc[p] * tp[p];
                                }
                                if w != 0.0 {
                                    let wh = w * h;
                                    for i in 0..n {
                                        out[i] = out[i].c_add(k_buf[s][i].scale(wh));
                                    }
                                }
                            }
                            out
                        }
                        RkSolver::Vern9 => {
                            // Cubic Hermite fallback (only reached if floating rounding falls inside).
                            if k_end_saved.is_none() {
                                let mut ke = vec![QComplex::ZERO; n];
                                rhs(t_new, &y_new, &mut ke)?;
                                n_evals += 1;
                                k_end_saved = Some(ke);
                            }
                            let ke = k_end_saved.as_ref().unwrap();
                            let t2 = theta * theta;
                            let t3 = t2 * theta;
                            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
                            let h10 = t3 - 2.0 * t2 + theta;
                            let h01 = -2.0 * t3 + 3.0 * t2;
                            let h11 = t3 - t2;
                            (0..n)
                                .map(|i| {
                                    y[i].scale(h00)
                                        .c_add(k_buf[0][i].scale(h10 * h))
                                        .c_add(y_new[i].scale(h01))
                                        .c_add(ke[i].scale(h11 * h))
                                })
                                .collect()
                        }
                    };
                    states.push(interp);
                }
                next_eval_idx += 1;
            }

            // Advance state & FSAL derivative.
            let was_clamped = config.solver == RkSolver::Vern9 && h < dt - 1e-15;
            t = t_new;
            std::mem::swap(&mut y, &mut y_new);
            if config.solver == RkSolver::Tsit5 {
                let (k0_slice, k6_slice) = k_buf.split_at_mut(6);
                k0_slice[0].copy_from_slice(&k6_slice[0]);
            } else if let Some(ke) = k_end_saved {
                k_buf[0].copy_from_slice(&ke);
            } else if next_eval_idx < t_eval.len() {
                rhs(t, &y, &mut k_buf[0])?;
                n_evals += 1;
            }

            if !was_clamped {
                let err_safe = err_norm.max(1e-12);
                let fac = (0.9 * err_safe.powf(-alpha_pi) * prev_err.powf(beta_pi)).clamp(0.2, 5.0);
                dt = (h * fac).clamp(config.min_dt, config.max_dt);
                prev_err = err_safe.max(1e-4);
            }
        } else {
            rejected += 1;
            let fac = (0.9 * err_norm.powf(-1.0 / err_order)).clamp(0.1, 0.8);
            dt = (h * fac).max(config.min_dt * 0.5);
        }
    }

    if next_eval_idx < t_eval.len() {
        return Err(format!(
            "Adaptive ODE exceeded max_steps={} at t={t:.6e} (target {:.6e})",
            config.max_steps, t_end
        ));
    }

    Ok(OdeSolution {
        times: t_eval.to_vec(),
        states,
        accepted_steps: accepted,
        rejected_steps: rejected,
        n_evals,
        max_err_norm,
    })
}

fn rms_err_norm(v: &[QComplex], scale_ref: &[QComplex], atol: f64, rtol: f64) -> f64 {
    let mut sum = 0.0_f64;
    for (vi, ri) in v.iter().zip(scale_ref) {
        let sc = atol + rtol * ri.abs();
        let ratio = vi.abs() / sc;
        sum += ratio * ratio;
    }
    (sum / v.len() as f64).sqrt()
}

fn embedded_err_norm(
    err: &[QComplex],
    y: &[QComplex],
    y_new: &[QComplex],
    atol: f64,
    rtol: f64,
) -> f64 {
    let mut sum = 0.0_f64;
    for i in 0..err.len() {
        let sc = atol + rtol * y[i].abs().max(y_new[i].abs());
        let ratio = err[i].abs() / sc;
        sum += ratio * ratio;
    }
    (sum / err.len() as f64).sqrt()
}

// ---------------------------------------------------------------------------
// Time-Dependent Schrödinger & GKSL Lindblad Adaptive Drivers
// ---------------------------------------------------------------------------

/// Adaptive high-order time-dependent Schrödinger solver: `d|ψ⟩/dt = -i H(t)|ψ⟩`.
pub fn sesolve_adaptive(
    h_fn: impl Fn(f64) -> QObj,
    psi0: &[QComplex],
    t_eval: &[f64],
    config: &AdaptiveOdeConfig,
) -> Result<OdeSolution, String> {
    config.validate()?;
    if t_eval.is_empty() {
        return Err("sesolve t_eval cannot be empty".into());
    }
    let h0 = h_fn(t_eval[0]);
    if h0.dim != psi0.len() {
        return Err(format!(
            "sesolve dimension mismatch: H dim {} != psi0 len {}",
            h0.dim,
            psi0.len()
        ));
    }
    if !h0.is_hermitian(1e-9 * (1.0 + h0.frobenius_norm())) {
        return Err("sesolve requires Hermitian Hamiltonian H(t)".into());
    }
    let dims = h0.dims.clone();
    integrate_ode_complex(
        |t, psi, out| {
            let h = h_fn(t);
            if h.dims != dims {
                return Err("sesolve H(t) changed dims".into());
            }
            if !h.is_hermitian(1e-9 * (1.0 + h.frobenius_norm())) {
                return Err(format!("sesolve H(t) is non-Hermitian at t={t:.6e}"));
            }
            let hpsi = h.mat_vec(psi)?;
            for (o, &v) in out.iter_mut().zip(&hpsi) {
                *o = QComplex::new(v.im, -v.re); // -i * v
            }
            Ok(())
        },
        psi0,
        t_eval,
        config,
    )
}

/// Adaptive high-order GKSL Lindblad master equation solver with constant collapse operators.
pub fn mesolve_adaptive(
    h_fn: impl Fn(f64) -> QObj,
    c_ops: &[(f64, QObj)],
    rho0: &QObj,
    t_eval: &[f64],
    config: &AdaptiveOdeConfig,
) -> Result<LindbladTrajectory, String> {
    let owned_c: Vec<(f64, QObj)> = c_ops.to_vec();
    mesolve_time_dep(h_fn, move |_| owned_c.clone(), rho0, t_eval, config)
}

/// Adaptive high-order GKSL Lindblad solver with time-dependent `H(t)` and time-dependent
/// collapse rates/operators `(γ_k(t), L_k(t))`.
pub fn mesolve_time_dep(
    h_fn: impl Fn(f64) -> QObj,
    c_ops_fn: impl Fn(f64) -> Vec<(f64, QObj)>,
    rho0: &QObj,
    t_eval: &[f64],
    config: &AdaptiveOdeConfig,
) -> Result<LindbladTrajectory, String> {
    config.validate()?;
    if t_eval.is_empty() {
        return Err("mesolve t_eval cannot be empty".into());
    }
    let dims = rho0.dims.clone();
    let d = rho0.dim;
    let h0 = h_fn(t_eval[0]);
    if h0.dims != dims {
        return Err("mesolve H(t0) dims mismatch with rho0".into());
    }
    if !h0.is_hermitian(1e-9 * (1.0 + h0.frobenius_norm())) {
        return Err("mesolve requires Hermitian H(t)".into());
    }
    let c0 = c_ops_fn(t_eval[0]);
    for (g, op) in &c0 {
        if !g.is_finite() || *g < 0.0 {
            return Err(format!("mesolve negative/invalid decay rate gamma={g}"));
        }
        if op.dims != dims {
            return Err("mesolve collapse operator dims mismatch".into());
        }
    }
    let y0 = rho0.to_dense_vec();
    let sol = integrate_ode_complex(
        |t, y, out| {
            let h = h_fn(t);
            if h.dims != dims {
                return Err("mesolve H(t) changed dims".into());
            }
            if !h.is_hermitian(1e-9 * (1.0 + h.frobenius_norm())) {
                return Err(format!("mesolve H(t) non-Hermitian at t={t:.6e}"));
            }
            let c_ops = c_ops_fn(t);
            for (g, op) in &c_ops {
                if !g.is_finite() || *g < 0.0 {
                    return Err(format!("mesolve negative decay rate {g} at t={t:.6e}"));
                }
                if op.dims != dims {
                    return Err("mesolve collapse op dims mismatch".into());
                }
            }
            eval_lindblad_rhs_dense(&h, &c_ops, y, d, out);
            Ok(())
        },
        &y0,
        t_eval,
        config,
    )?;

    let mut states = Vec::with_capacity(sol.states.len());
    let mut max_trace_err = 0.0_f64;
    let mut max_herm_err = 0.0_f64;
    let mut min_eigenvalue = f64::INFINITY;
    for sv in sol.states {
        let rho = QObj::dense(dims.clone(), sv)?;
        max_trace_err = max_trace_err.max((rho.tr().re - 1.0).abs().hypot(rho.tr().im));
        max_herm_err = max_herm_err.max(rho.hermiticity_error());
        let (evals, _) = rho.eigh().unwrap_or_else(|_| (vec![f64::NAN], Vec::new()));
        if let Some(&lmin) = evals.first() {
            min_eigenvalue = min_eigenvalue.min(lmin);
        }
        states.push(rho);
    }

    Ok(LindbladTrajectory {
        times: sol.times,
        states,
        accepted_steps: sol.accepted_steps,
        rejected_steps: sol.rejected_steps,
        n_evals: sol.n_evals,
        max_trace_err,
        max_herm_err,
        min_eigenvalue,
    })
}

/// Evolve an arbitrary operator `X(0)` under a time-independent sparse Liouvillian `dX/dt = L X`
/// (used for Quantum Regression Theorem where `X(0) = B ρ_ss` is neither Hermitian nor unit-trace).
pub fn mesolve_superop_adaptive(
    l_csr: &SparseComplexCsr,
    dims: &[usize],
    x0: &QObj,
    t_eval: &[f64],
    config: &AdaptiveOdeConfig,
) -> Result<Vec<QObj>, String> {
    if x0.dims != dims {
        return Err("mesolve_superop x0 dims mismatch".into());
    }
    let d2 = x0.dim * x0.dim;
    if l_csr.rows != d2 || l_csr.cols != d2 {
        return Err("mesolve_superop Liouvillian shape mismatch".into());
    }
    let y0 = x0.to_dense_vec();
    let sol = integrate_ode_complex(
        |_t, y, out| {
            l_csr.mat_vec_into(y, out);
            Ok(())
        },
        &y0,
        t_eval,
        config,
    )?;
    sol.states
        .into_iter()
        .map(|sv| QObj::dense(dims.to_vec(), sv))
        .collect()
}

fn eval_lindblad_rhs_dense(
    h: &QObj,
    c_ops: &[(f64, QObj)],
    rho: &[QComplex],
    d: usize,
    out: &mut [QComplex],
) {
    let hd = h.to_dense_vec();
    out.fill(QComplex::ZERO);
    // -i [H, rho] = -i (H*rho - rho*H)
    for r in 0..d {
        for c in 0..d {
            let mut comm = QComplex::ZERO;
            for k in 0..d {
                comm = comm
                    .c_add(hd[r * d + k].c_mul(rho[k * d + c]))
                    .c_sub(rho[r * d + k].c_mul(hd[k * d + c]));
            }
            out[r * d + c] = QComplex::new(comm.im, -comm.re);
        }
    }
    if c_ops.is_empty() {
        return;
    }
    let mut tmp = vec![QComplex::ZERO; d * d];
    let mut ldl = vec![QComplex::ZERO; d * d];
    for &(gamma, ref l_op) in c_ops {
        if gamma == 0.0 {
            continue;
        }
        let ld = l_op.to_dense_vec();
        // tmp = L * rho
        tmp.fill(QComplex::ZERO);
        for r in 0..d {
            for k in 0..d {
                let lv = ld[r * d + k];
                if lv.norm_sq() == 0.0 {
                    continue;
                }
                for c in 0..d {
                    tmp[r * d + c] = tmp[r * d + c].c_add(lv.c_mul(rho[k * d + c]));
                }
            }
        }
        // out += gamma * tmp * L^dag
        for r in 0..d {
            for c in 0..d {
                let mut s = QComplex::ZERO;
                for k in 0..d {
                    s = s.c_add(tmp[r * d + k].c_mul(ld[c * d + k].conj()));
                }
                out[r * d + c] = out[r * d + c].c_add(s.scale(gamma));
            }
        }
        // ldl = L^dag * L
        ldl.fill(QComplex::ZERO);
        for r in 0..d {
            for c in 0..d {
                let mut s = QComplex::ZERO;
                for k in 0..d {
                    s = s.c_add(ld[k * d + r].conj().c_mul(ld[k * d + c]));
                }
                ldl[r * d + c] = s;
            }
        }
        // out -= 0.5 * gamma * (ldl * rho + rho * ldl)
        let hg = -0.5 * gamma;
        for r in 0..d {
            for c in 0..d {
                let mut ac = QComplex::ZERO;
                for k in 0..d {
                    ac = ac
                        .c_add(ldl[r * d + k].c_mul(rho[k * d + c]))
                        .c_add(rho[r * d + k].c_mul(ldl[k * d + c]));
                }
                out[r * d + c] = out[r * d + c].c_add(ac.scale(hg));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Krylov Subspace Time Propagation (Lanczos / Arnoldi + Padé expm)
// ---------------------------------------------------------------------------

/// Propagate statevector `exp(-i H dt)|ψ₀⟩` via full-reorthogonalization Lanczos (Hermitian)
/// or Arnoldi (general) Krylov projection with Saad error-controlled adaptive substepping.
pub fn krylov_evolve_state(
    h: &QObj,
    psi0: &[QComplex],
    dt: f64,
    krylov_dim: usize,
    tol: f64,
) -> Result<Vec<QComplex>, String> {
    if !dt.is_finite() || !tol.is_finite() || tol <= 0.0 {
        return Err("krylov_evolve_state requires finite dt and tol > 0".into());
    }
    if h.dim != psi0.len() {
        return Err("krylov_evolve_state dimension mismatch".into());
    }
    if krylov_dim == 0 {
        return Err("krylov_dim must be >= 1".into());
    }
    let m_cap = krylov_dim.min(h.dim);
    let is_herm = h.is_hermitian(1e-9 * (1.0 + h.frobenius_norm()));
    let mut psi = psi0.to_vec();
    if dt == 0.0 {
        return Ok(psi);
    }
    let mut t_rem = dt;
    let sign = if dt >= 0.0 { 1.0 } else { -1.0 };
    let mut sub_dt = dt;
    let mut steps = 0usize;

    while t_rem.abs() > 1e-15 * dt.abs().max(1.0) {
        steps += 1;
        if steps > 10_000 {
            return Err("krylov_evolve_state exceeded max substeps".into());
        }
        if sub_dt.abs() > t_rem.abs() {
            sub_dt = t_rem;
        }
        let beta0 = cvec_norm(&psi);
        if beta0 < 1e-30 {
            break;
        }
        let mut q0 = psi.clone();
        cvec_scale(&mut q0, 1.0 / beta0);

        let (basis, h_mat, m_eff, beta_tail) = if is_herm {
            build_lanczos_basis(|v| h.mat_vec(v), &q0, m_cap)?
        } else {
            build_arnoldi_basis(|v| h.mat_vec(v), &q0, m_cap)?
        };

        let gen = QObj::dense(
            vec![m_eff],
            h_mat
                .iter()
                .map(|c| QComplex::new(c.im * sub_dt, -c.re * sub_dt))
                .collect(),
        )?;
        let exp_hm = gen.expm()?.to_dense_vec();
        let err_est = if m_eff < h.dim {
            beta0 * sub_dt.abs() * beta_tail * exp_hm[(m_eff - 1) * m_eff].abs()
        } else {
            0.0
        };
        if err_est <= tol || m_eff == h.dim || sub_dt.abs() <= 1e-13 * dt.abs() {
            let mut next = vec![QComplex::ZERO; psi.len()];
            for (j, bj) in basis.iter().enumerate().take(m_eff) {
                let coeff = exp_hm[j * m_eff].scale(beta0);
                for (ni, &bv) in next.iter_mut().zip(bj) {
                    *ni = ni.c_add(bv.c_mul(coeff));
                }
            }
            psi = next;
            t_rem -= sub_dt;
            if err_est > 0.0 && err_est < 0.05 * tol {
                sub_dt = (sub_dt * 1.6).abs().min(t_rem.abs()) * sign;
            }
        } else {
            let shrink =
                (0.7 * (tol / err_est).powf(1.0 / (m_eff as f64).max(2.0))).clamp(0.2, 0.7);
            sub_dt *= shrink;
        }
    }
    Ok(psi)
}

/// Propagate `exp(L dt) v₀` for a sparse CSR matrix `L` via Arnoldi Krylov projection.
pub fn krylov_evolve_csr_vec(
    l_csr: &SparseComplexCsr,
    v0: &[QComplex],
    dt: f64,
    krylov_dim: usize,
    tol: f64,
) -> Result<Vec<QComplex>, String> {
    if l_csr.rows != l_csr.cols || l_csr.rows != v0.len() {
        return Err("krylov_evolve_csr_vec shape mismatch".into());
    }
    if !dt.is_finite() || !tol.is_finite() || tol <= 0.0 || krylov_dim == 0 {
        return Err("krylov_evolve_csr_vec invalid parameters".into());
    }
    let m_cap = krylov_dim.min(v0.len());
    let mut v = v0.to_vec();
    if dt == 0.0 {
        return Ok(v);
    }
    let mut t_rem = dt;
    let sign = if dt >= 0.0 { 1.0 } else { -1.0 };
    let mut sub_dt = dt;
    let mut tmp = vec![QComplex::ZERO; v0.len()];
    for _ in 0..10_000 {
        if t_rem.abs() <= 1e-15 * dt.abs().max(1.0) {
            return Ok(v);
        }
        if sub_dt.abs() > t_rem.abs() {
            sub_dt = t_rem;
        }
        let beta0 = cvec_norm(&v);
        if beta0 < 1e-30 {
            return Ok(v);
        }
        let mut q0 = v.clone();
        cvec_scale(&mut q0, 1.0 / beta0);
        let (basis, h_mat, m_eff, beta_tail) = build_arnoldi_basis(
            |x| {
                l_csr.mat_vec_into(x, &mut tmp);
                Ok(tmp.clone())
            },
            &q0,
            m_cap,
        )?;
        let gen = QObj::dense(vec![m_eff], h_mat.iter().map(|c| c.scale(sub_dt)).collect())?;
        let exp_hm = gen.expm()?.to_dense_vec();
        let err_est = if m_eff < v0.len() {
            beta0 * sub_dt.abs() * beta_tail * exp_hm[(m_eff - 1) * m_eff].abs()
        } else {
            0.0
        };
        if err_est <= tol || m_eff == v0.len() || sub_dt.abs() <= 1e-13 * dt.abs() {
            let mut next = vec![QComplex::ZERO; v0.len()];
            for (j, bj) in basis.iter().enumerate().take(m_eff) {
                let coeff = exp_hm[j * m_eff].scale(beta0);
                for (ni, &bv) in next.iter_mut().zip(bj) {
                    *ni = ni.c_add(bv.c_mul(coeff));
                }
            }
            v = next;
            t_rem -= sub_dt;
            if err_est > 0.0 && err_est < 0.05 * tol {
                sub_dt = (sub_dt * 1.6).abs().min(t_rem.abs()) * sign;
            }
        } else {
            let shrink =
                (0.7 * (tol / err_est).powf(1.0 / (m_eff as f64).max(2.0))).clamp(0.2, 0.7);
            sub_dt *= shrink;
        }
    }
    Err("krylov_evolve_csr_vec exceeded max substeps".into())
}

type KrylovBasis = (Vec<Vec<QComplex>>, Vec<QComplex>, usize, f64);

fn build_lanczos_basis(
    mut matvec: impl FnMut(&[QComplex]) -> Result<Vec<QComplex>, String>,
    q0: &[QComplex],
    m_cap: usize,
) -> Result<KrylovBasis, String> {
    let mut basis = vec![q0.to_vec()];
    let mut alphas = Vec::with_capacity(m_cap);
    let mut betas = Vec::with_capacity(m_cap);
    let mut tail = 0.0_f64;
    for j in 0..m_cap {
        let mut w = matvec(&basis[j])?;
        let alpha = cvec_inner(&basis[j], &w).re;
        alphas.push(alpha);
        if j > 0 {
            let bp = betas[j - 1];
            for (wi, &vi) in w.iter_mut().zip(&basis[j - 1]) {
                *wi = wi.c_sub(vi.scale(bp));
            }
        }
        for (wi, &vi) in w.iter_mut().zip(&basis[j]) {
            *wi = wi.c_sub(vi.scale(alpha));
        }
        for _ in 0..2 {
            for bv in &basis {
                let hij = cvec_inner(bv, &w);
                for (wi, &bi) in w.iter_mut().zip(bv) {
                    *wi = wi.c_sub(bi.c_mul(hij));
                }
            }
        }
        let beta = cvec_norm(&w);
        tail = beta;
        if beta < 1e-14 || j + 1 == m_cap {
            break;
        }
        betas.push(beta);
        cvec_scale(&mut w, 1.0 / beta);
        basis.push(w);
    }
    let m = alphas.len();
    let mut hm = vec![QComplex::ZERO; m * m];
    for i in 0..m {
        hm[i * m + i] = QComplex::from_re(alphas[i]);
        if i + 1 < m {
            hm[i * m + (i + 1)] = QComplex::from_re(betas[i]);
            hm[(i + 1) * m + i] = QComplex::from_re(betas[i]);
        }
    }
    Ok((basis, hm, m, tail))
}

fn build_arnoldi_basis(
    mut matvec: impl FnMut(&[QComplex]) -> Result<Vec<QComplex>, String>,
    q0: &[QComplex],
    m_cap: usize,
) -> Result<KrylovBasis, String> {
    let mut basis = vec![q0.to_vec()];
    let mut h_full = vec![QComplex::ZERO; m_cap * m_cap];
    let mut m_eff = m_cap;
    let mut tail = 0.0_f64;
    for j in 0..m_cap {
        let mut w = matvec(&basis[j])?;
        for _ in 0..2 {
            for (i, bi) in basis.iter().enumerate() {
                let hij = cvec_inner(bi, &w);
                h_full[i * m_cap + j] = h_full[i * m_cap + j].c_add(hij);
                for (wi, &bval) in w.iter_mut().zip(bi) {
                    *wi = wi.c_sub(bval.c_mul(hij));
                }
            }
        }
        let beta = cvec_norm(&w);
        tail = beta;
        if beta < 1e-14 || j + 1 == m_cap {
            m_eff = j + 1;
            break;
        }
        h_full[(j + 1) * m_cap + j] = QComplex::from_re(beta);
        cvec_scale(&mut w, 1.0 / beta);
        basis.push(w);
    }
    let mut hm = vec![QComplex::ZERO; m_eff * m_eff];
    for r in 0..m_eff {
        for c in 0..m_eff {
            hm[r * m_eff + c] = h_full[r * m_cap + c];
        }
    }
    Ok((basis, hm, m_eff, tail))
}

// ---------------------------------------------------------------------------
// Sparse Complex CSR Superoperator & Steady-State Nullspace Solver
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct SparseComplexCsr {
    pub rows: usize,
    pub cols: usize,
    pub row_ptr: Vec<usize>,
    pub col_idx: Vec<usize>,
    pub values: Vec<QComplex>,
}

impl SparseComplexCsr {
    pub fn from_triplets(rows: usize, cols: usize, triplets: &[(usize, usize, QComplex)]) -> Self {
        let mut per_row: Vec<BTreeMap<usize, QComplex>> = vec![BTreeMap::new(); rows];
        for &(r, c, v) in triplets {
            if r < rows && c < cols && v.norm_sq() > 0.0 {
                let e = per_row[r].entry(c).or_insert(QComplex::ZERO);
                *e = e.c_add(v);
            }
        }
        let mut row_ptr = Vec::with_capacity(rows + 1);
        let mut col_idx = Vec::new();
        let mut values = Vec::new();
        row_ptr.push(0);
        for row_map in per_row {
            for (c, v) in row_map {
                if v.abs() > 1e-16 {
                    col_idx.push(c);
                    values.push(v);
                }
            }
            row_ptr.push(values.len());
        }
        Self {
            rows,
            cols,
            row_ptr,
            col_idx,
            values,
        }
    }

    pub fn mat_vec_into(&self, x: &[QComplex], out: &mut [QComplex]) {
        for r in 0..self.rows {
            let mut sum = QComplex::ZERO;
            for k in self.row_ptr[r]..self.row_ptr[r + 1] {
                sum = sum.c_add(self.values[k].c_mul(x[self.col_idx[k]]));
            }
            out[r] = sum;
        }
    }

    pub fn diag(&self) -> Vec<QComplex> {
        let n = self.rows.min(self.cols);
        let mut d = vec![QComplex::ZERO; n];
        for (r, di) in d.iter_mut().enumerate().take(n) {
            for k in self.row_ptr[r]..self.row_ptr[r + 1] {
                if self.col_idx[k] == r {
                    *di = self.values[k];
                    break;
                }
            }
        }
        d
    }

    pub fn to_dense(&self) -> Vec<QComplex> {
        let mut out = vec![QComplex::ZERO; self.rows * self.cols];
        for r in 0..self.rows {
            for k in self.row_ptr[r]..self.row_ptr[r + 1] {
                out[r * self.cols + self.col_idx[k]] = self.values[k];
            }
        }
        out
    }

    pub fn nnz(&self) -> usize {
        self.values.len()
    }
}

/// Assemble the sparse GKSL Liouvillian superoperator in row-major `vec(ρ)` convention:
/// `L = -i(H ⊗ I - I ⊗ H^T) + Σ_k γ_k (L_k ⊗ L_k* - ½ L_k†L_k ⊗ I - ½ I ⊗ (L_k†L_k)^T)`.
pub fn build_liouvillian_csr(h: &QObj, c_ops: &[(f64, QObj)]) -> Result<SparseComplexCsr, String> {
    let d = h.dim;
    if !h.is_hermitian(1e-9 * (1.0 + h.frobenius_norm())) {
        return Err("build_liouvillian_csr requires Hermitian Hamiltonian".into());
    }
    let mut triplets = Vec::new();
    let hd = h.to_dense_vec();
    for r in 0..d {
        for c in 0..d {
            let v = hd[r * d + c];
            if v.abs() > 1e-16 {
                let neg_i_v = QComplex::new(v.im, -v.re);
                let pos_i_v = QComplex::new(-v.im, v.re);
                // -i H ⊗ I
                for j in 0..d {
                    triplets.push((r * d + j, c * d + j, neg_i_v));
                }
                // +i I ⊗ H^T (since (H^T)_{j,k} = H_{k,j})
                for i in 0..d {
                    triplets.push((i * d + c, i * d + r, pos_i_v));
                }
            }
        }
    }

    for &(gamma, ref l_op) in c_ops {
        if !gamma.is_finite() || gamma < 0.0 {
            return Err(format!("Negative or invalid decay rate gamma={gamma}"));
        }
        if l_op.dims != h.dims {
            return Err("Collapse operator dims mismatch with Hamiltonian".into());
        }
        if gamma == 0.0 {
            continue;
        }
        let ld = l_op.to_dense_vec();
        let mut nz = Vec::new();
        for r in 0..d {
            for c in 0..d {
                let v = ld[r * d + c];
                if v.abs() > 1e-16 {
                    nz.push((r, c, v));
                }
            }
        }
        // γ (L ⊗ L*)
        for &(r1, c1, v1) in &nz {
            let gv1 = v1.scale(gamma);
            for &(r2, c2, v2) in &nz {
                triplets.push((r1 * d + r2, c1 * d + c2, gv1.c_mul(v2.conj())));
            }
        }
        // -0.5 γ (L†L ⊗ I + I ⊗ (L†L)^T)
        let ldl = l_op.dag().mul(l_op)?.to_dense_vec();
        let hg = -0.5 * gamma;
        for r in 0..d {
            for c in 0..d {
                let v = ldl[r * d + c];
                if v.abs() > 1e-16 {
                    let s = v.scale(hg);
                    for j in 0..d {
                        triplets.push((r * d + j, c * d + j, s));
                    }
                    for i in 0..d {
                        triplets.push((i * d + c, i * d + r, s));
                    }
                }
            }
        }
    }

    Ok(SparseComplexCsr::from_triplets(d * d, d * d, &triplets))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteadyStateMethod {
    Auto,
    DirectLu,
    Gmres,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SteadyStateResult {
    pub rho_ss: QObj,
    pub liouvillian_residual: f64,
    pub trace_err: f64,
    pub herm_err: f64,
    pub min_eigenvalue: f64,
    pub method_used: SteadyStateMethod,
    pub iterations: usize,
}

/// Find the steady state `L ρ_ss = 0, Tr(ρ_ss) = 1` of a GKSL system.
pub fn steadystate_liouvillian(
    h: &QObj,
    c_ops: &[(f64, QObj)],
    method: SteadyStateMethod,
    tol: f64,
) -> Result<SteadyStateResult, String> {
    let l_csr = build_liouvillian_csr(h, c_ops)?;
    steadystate_from_liouvillian(&l_csr, &h.dims, method, tol)
}

/// Find the steady state of an assembled sparse Liouvillian superoperator.
pub fn steadystate_from_liouvillian(
    l_csr: &SparseComplexCsr,
    dims: &[usize],
    method: SteadyStateMethod,
    tol: f64,
) -> Result<SteadyStateResult, String> {
    if !tol.is_finite() || tol <= 0.0 {
        return Err("steadystate tol must be finite and > 0".into());
    }
    let d: usize = dims.iter().product();
    let d2 = d * d;
    if l_csr.rows != d2 || l_csr.cols != d2 {
        return Err("steadystate Liouvillian dimension mismatch".into());
    }

    // Replace row 0 (redundant by trace preservation sum_i L_{ii, ab} = 0) with sum_i rho_{ii} = 1.
    let mut triplets = Vec::with_capacity(l_csr.nnz() + d);
    for r in 1..d2 {
        for k in l_csr.row_ptr[r]..l_csr.row_ptr[r + 1] {
            triplets.push((r, l_csr.col_idx[k], l_csr.values[k]));
        }
    }
    for i in 0..d {
        triplets.push((0, i * d + i, QComplex::ONE));
    }
    let l_aug = SparseComplexCsr::from_triplets(d2, d2, &triplets);
    let mut rhs = vec![QComplex::ZERO; d2];
    rhs[0] = QComplex::ONE;

    let chosen = match method {
        SteadyStateMethod::Auto => {
            if d2 <= 256 {
                SteadyStateMethod::DirectLu
            } else {
                SteadyStateMethod::Gmres
            }
        }
        m => m,
    };

    let (x, iters) = match chosen {
        SteadyStateMethod::DirectLu => {
            let dense_a = l_aug.to_dense();
            (solve_complex_lu(&dense_a, &rhs, d2)?, 1)
        }
        SteadyStateMethod::Gmres | SteadyStateMethod::Auto => {
            let mut x0 = vec![QComplex::ZERO; d2];
            for i in 0..d {
                x0[i * d + i] = QComplex::from_re(1.0 / d as f64);
            }
            solve_gmres_restarted(&l_aug, &rhs, &x0, 40.min(d2), 30, tol)?
        }
    };

    let mut lrho = vec![QComplex::ZERO; d2];
    l_csr.mat_vec_into(&x, &mut lrho);
    let residual = cvec_norm(&lrho);
    if !residual.is_finite() || residual > tol.max(1e-9) * 10.0 {
        return Err(format!(
            "Steady-state residual ||L rho_ss||_F = {residual:.3e} exceeds tolerance"
        ));
    }

    let rho_ss = QObj::dense(dims.to_vec(), x)?;
    let trace_err = (rho_ss.tr().re - 1.0).abs().hypot(rho_ss.tr().im);
    let herm_err = rho_ss.hermiticity_error();
    let (evals, _) = rho_ss.eigh()?;
    let min_eigenvalue = evals.first().copied().unwrap_or(0.0);

    Ok(SteadyStateResult {
        rho_ss,
        liouvillian_residual: residual,
        trace_err,
        herm_err,
        min_eigenvalue,
        method_used: chosen,
        iterations: iters,
    })
}

fn solve_complex_lu(
    a_in: &[QComplex],
    b_in: &[QComplex],
    n: usize,
) -> Result<Vec<QComplex>, String> {
    let mut a = a_in.to_vec();
    let mut b = b_in.to_vec();
    for k in 0..n {
        let mut piv = k;
        let mut best = a[k * n + k].abs();
        for r in (k + 1)..n {
            let v = a[r * n + k].abs();
            if v > best {
                best = v;
                piv = r;
            }
        }
        if best < 1e-18 || !best.is_finite() {
            return Err("Singular Liouvillian system in direct LU steady-state solve".into());
        }
        if piv != k {
            for c in 0..n {
                a.swap(k * n + c, piv * n + c);
            }
            b.swap(k, piv);
        }
        let diag = a[k * n + k];
        for r in (k + 1)..n {
            let f = a[r * n + k].c_div(diag);
            if f.norm_sq() == 0.0 {
                continue;
            }
            for c in k..n {
                a[r * n + c] = a[r * n + c].c_sub(f.c_mul(a[k * n + c]));
            }
            b[r] = b[r].c_sub(f.c_mul(b[k]));
        }
    }
    let mut x = vec![QComplex::ZERO; n];
    for r in (0..n).rev() {
        let mut sum = b[r];
        for c in (r + 1)..n {
            sum = sum.c_sub(a[r * n + c].c_mul(x[c]));
        }
        x[r] = sum.c_div(a[r * n + r]);
    }
    Ok(x)
}

/// Restarted left-Jacobi-preconditioned GMRES(m) for sparse complex linear systems.
fn solve_gmres_restarted(
    a: &SparseComplexCsr,
    b: &[QComplex],
    x0: &[QComplex],
    restart: usize,
    max_restarts: usize,
    tol: f64,
) -> Result<(Vec<QComplex>, usize), String> {
    let n = a.rows;
    let m = restart.clamp(1, n);
    let diag = a.diag();
    let inv_d: Vec<QComplex> = diag
        .iter()
        .map(|&v| {
            if v.abs() > 1e-12 {
                QComplex::ONE.c_div(v)
            } else {
                QComplex::ONE
            }
        })
        .collect();

    let mut x = x0.to_vec();
    let mut ax = vec![QComplex::ZERO; n];
    let mut r = vec![QComplex::ZERO; n];
    let b_norm = cvec_norm(b).max(1.0);
    let mut total_iters = 0usize;

    for _cycle in 0..max_restarts {
        a.mat_vec_into(&x, &mut ax);
        for i in 0..n {
            r[i] = b[i].c_sub(ax[i]).c_mul(inv_d[i]);
        }
        let beta = cvec_norm(&r);
        let raw_res: f64 = (0..n)
            .map(|i| b[i].c_sub(ax[i]).norm_sq())
            .sum::<f64>()
            .sqrt();
        if raw_res <= tol * b_norm {
            return Ok((x, total_iters));
        }
        if beta < 1e-30 {
            break;
        }
        let mut q0 = r.clone();
        cvec_scale(&mut q0, 1.0 / beta);
        let mut vs = vec![q0];
        let mut h = vec![QComplex::ZERO; (m + 1) * m];
        let mut steps = 0usize;

        for j in 0..m {
            total_iters += 1;
            steps = j + 1;
            a.mat_vec_into(&vs[j], &mut ax);
            let mut w: Vec<QComplex> = (0..n).map(|i| ax[i].c_mul(inv_d[i])).collect();
            for _ in 0..2 {
                for (i, vi) in vs.iter().enumerate() {
                    let hij = cvec_inner(vi, &w);
                    h[i * m + j] = h[i * m + j].c_add(hij);
                    for (wi, &vval) in w.iter_mut().zip(vi) {
                        *wi = wi.c_sub(vval.c_mul(hij));
                    }
                }
            }
            let h_next = cvec_norm(&w);
            h[(j + 1) * m + j] = QComplex::from_re(h_next);
            if h_next < 1e-15 {
                break;
            }
            if j + 1 < m {
                cvec_scale(&mut w, 1.0 / h_next);
                vs.push(w);
            }
        }

        // Solve least-squares min ||H_{steps+1, steps} y - beta e_1|| via normal-free Givens QR.
        let mut r_ls = vec![QComplex::ZERO; (steps + 1) * steps];
        for row in 0..=steps {
            for col in 0..steps {
                r_ls[row * steps + col] = h[row * m + col];
            }
        }
        let mut g = vec![QComplex::ZERO; steps + 1];
        g[0] = QComplex::from_re(beta);
        for k in 0..steps {
            let xk = r_ls[k * steps + k];
            let yk = r_ls[(k + 1) * steps + k];
            let rr = (xk.norm_sq() + yk.norm_sq()).sqrt();
            if rr < 1e-30 {
                continue;
            }
            let c_r = xk.abs() / rr;
            let phase = if xk.abs() > 1e-30 {
                xk.scale(1.0 / xk.abs())
            } else {
                QComplex::ONE
            };
            let s_c = phase.c_mul(yk.conj()).scale(1.0 / rr);
            for col in k..steps {
                let u = r_ls[k * steps + col];
                let v = r_ls[(k + 1) * steps + col];
                r_ls[k * steps + col] = u.scale(c_r).c_add(s_c.c_mul(v));
                r_ls[(k + 1) * steps + col] = s_c.conj().c_neg().c_mul(u).c_add(v.scale(c_r));
            }
            let gu = g[k];
            let gv = g[k + 1];
            g[k] = gu.scale(c_r).c_add(s_c.c_mul(gv));
            g[k + 1] = s_c.conj().c_neg().c_mul(gu).c_add(gv.scale(c_r));
        }
        let mut y = vec![QComplex::ZERO; steps];
        for row in (0..steps).rev() {
            let diag_r = r_ls[row * steps + row];
            if diag_r.abs() < 1e-18 {
                continue;
            }
            let mut sum = g[row];
            for col in (row + 1)..steps {
                sum = sum.c_sub(r_ls[row * steps + col].c_mul(y[col]));
            }
            y[row] = sum.c_div(diag_r);
        }
        for (col, &yc) in y.iter().enumerate() {
            for (xi, &vval) in x.iter_mut().zip(&vs[col]) {
                *xi = xi.c_add(vval.c_mul(yc));
            }
        }
    }

    a.mat_vec_into(&x, &mut ax);
    let final_res: f64 = (0..n)
        .map(|i| b[i].c_sub(ax[i]).norm_sq())
        .sum::<f64>()
        .sqrt();
    if final_res <= tol * b_norm * 100.0 {
        return Ok((x, total_iters));
    }
    Err(format!(
        "GMRES failed to converge after {total_iters} iterations (residual {final_res:.3e})"
    ))
}

// ---------------------------------------------------------------------------
// Quantum Regression Theorem Two-Time Correlations, Resolvent & Radix-2 FFT
// ---------------------------------------------------------------------------

/// Compute `C(τ) = ⟨A(τ) B(0)⟩_ss` (optionally subtracting `⟨A⟩_ss ⟨B⟩_ss` for incoherent spectra).
pub fn two_time_correlation_ss(
    l_csr: &SparseComplexCsr,
    rho_ss: &QObj,
    op_a: &QObj,
    op_b: &QObj,
    taus: &[f64],
    subtract_steady: bool,
    config: &AdaptiveOdeConfig,
) -> Result<Vec<QComplex>, String> {
    if op_a.dims != rho_ss.dims || op_b.dims != rho_ss.dims {
        return Err("QRT operator dims mismatch with rho_ss".into());
    }
    let a_ss = op_a.mul(rho_ss)?.tr();
    let b_ss = op_b.mul(rho_ss)?.tr();
    let mut x0 = op_b.mul(rho_ss)?;
    if subtract_steady {
        x0 = x0.sub(&rho_ss.scale(b_ss))?;
    }
    let states = mesolve_superop_adaptive(l_csr, &rho_ss.dims, &x0, taus, config)?;
    let _ = a_ss;
    let mut corr = Vec::with_capacity(states.len());
    for st in states {
        corr.push(op_a.mul(&st)?.tr());
    }
    Ok(corr)
}

/// Exact resolvent spectrum cross-check: `S(ω) = -2 Re Tr[A (L - iωI)^{-1} (B ρ_ss - ⟨B⟩ ρ_ss)]`.
pub fn solve_resolvent_spectrum(
    l_csr: &SparseComplexCsr,
    rho_ss: &QObj,
    op_a: &QObj,
    op_b: &QObj,
    omegas: &[f64],
) -> Result<Vec<f64>, String> {
    let d = rho_ss.dim;
    let d2 = d * d;
    let b_ss = op_b.mul(rho_ss)?.tr();
    let rhs = op_b.mul(rho_ss)?.sub(&rho_ss.scale(b_ss))?.to_dense_vec();
    let a_d = op_a.to_dense_vec();
    let l_dense = l_csr.to_dense();
    let mut spec = Vec::with_capacity(omegas.len());
    for &w in omegas {
        let mut mat = l_dense.clone();
        for i in 0..d2 {
            mat[i * d2 + i] = mat[i * d2 + i].c_sub(QComplex::new(0.0, w));
        }
        let x = solve_complex_lu(&mat, &rhs, d2)?;
        // Tr(A * X) = sum_{r, c} A_{r, c} X_{c, r}
        let mut tr = QComplex::ZERO;
        for r in 0..d {
            for c in 0..d {
                tr = tr.c_add(a_d[r * d + c].c_mul(x[c * d + r]));
            }
        }
        spec.push(-2.0 * tr.re);
    }
    Ok(spec)
}

/// In-place iterative Cooley-Tukey radix-2 complex FFT (length must be a power of 2).
pub fn fft_radix2(buf: &mut [QComplex], inverse: bool) -> Result<(), String> {
    let n = buf.len();
    if n == 0 || !n.is_power_of_two() {
        return Err(format!("FFT length {n} must be a non-zero power of two"));
    }
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2usize;
    while len <= n {
        let ang = sign * TAU / (len as f64);
        let wlen = QComplex::new(ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let mut w = QComplex::ONE;
            let half = len / 2;
            for k in 0..half {
                let u = buf[start + k];
                let v = buf[start + k + half].c_mul(w);
                buf[start + k] = u.c_add(v);
                buf[start + k + half] = u.c_sub(v);
                w = w.c_mul(wlen);
            }
        }
        len <<= 1;
    }
    if inverse {
        let inv_n = 1.0 / (n as f64);
        for z in buf.iter_mut() {
            *z = z.scale(inv_n);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpectrumResult {
    pub omegas: Vec<f64>,
    pub psd: Vec<f64>,
    pub peak_omega: f64,
    pub peak_height: f64,
}

/// Compute `S(ω) = 2 Re[∫_0^∞ C(τ) e^{-iωτ} dτ]` from uniformly spaced `taus >= 0` using
/// zero-padded radix-2 FFT, returning frequencies ordered ascending from `-ω_nyq` to `+ω_nyq`.
pub fn spectrum_from_correlation(
    taus: &[f64],
    corr: &[QComplex],
    zero_pad_factor: usize,
) -> Result<SpectrumResult, String> {
    if taus.len() < 4 || taus.len() != corr.len() {
        return Err("spectrum_from_correlation requires >=4 matching (taus, corr) samples".into());
    }
    let dt = taus[1] - taus[0];
    if !dt.is_finite() || dt <= 0.0 {
        return Err("taus must be strictly increasing uniform samples".into());
    }
    for w in taus.windows(2) {
        if ((w[1] - w[0]) - dt).abs() > 1e-6 * dt {
            return Err("spectrum_from_correlation requires uniform tau spacing".into());
        }
    }
    let n_min = taus
        .len()
        .checked_mul(zero_pad_factor.max(1))
        .ok_or("FFT size overflow")?;
    let n_fft = n_min.next_power_of_two();
    let mut buf = vec![QComplex::ZERO; n_fft];
    for (i, &c) in corr.iter().enumerate() {
        let weight = if i == 0 { 0.5 } else { 1.0 };
        buf[i] = c.scale(weight);
    }
    fft_radix2(&mut buf, false)?;

    // Shift FFT output to ascending frequencies [-N/2, N/2 - 1] * (TAU / (N * dt)).
    let dw = TAU / (n_fft as f64 * dt);
    let half = n_fft / 2;
    let mut omegas = Vec::with_capacity(n_fft);
    let mut psd = Vec::with_capacity(n_fft);
    for idx in 0..n_fft {
        let fft_i = (idx + half) % n_fft;
        let k = idx as isize - half as isize;
        omegas.push(k as f64 * dw);
        psd.push(2.0 * dt * buf[fft_i].re);
    }
    let mut peak_idx = 0usize;
    for i in 1..psd.len() {
        if psd[i] > psd[peak_idx] {
            peak_idx = i;
        }
    }
    let (peak_omega, peak_height) = refine_peak_parabolic(&omegas, &psd, peak_idx);
    Ok(SpectrumResult {
        omegas,
        psd,
        peak_omega,
        peak_height,
    })
}

fn refine_peak_parabolic(x: &[f64], y: &[f64], idx: usize) -> (f64, f64) {
    if idx == 0 || idx + 1 >= y.len() {
        return (x[idx], y[idx]);
    }
    let ym = y[idx - 1];
    let y0 = y[idx];
    let yp = y[idx + 1];
    let denom = ym - 2.0 * y0 + yp;
    if denom.abs() < 1e-18 {
        return (x[idx], y0);
    }
    let delta = (0.5 * (ym - yp) / denom).clamp(-0.5, 0.5);
    let dx = x[idx + 1] - x[idx];
    let peak_y = y0 - 0.25 * (ym - yp) * delta;
    (x[idx] + delta * dx, peak_y)
}

fn measure_hwhm(omegas: &[f64], psd: &[f64], lo_idx: usize, hi_idx: usize, peak_idx: usize) -> f64 {
    let half = 0.5 * psd[peak_idx];
    let mut left_w = omegas[lo_idx];
    for i in (lo_idx..peak_idx).rev() {
        if psd[i] <= half {
            let t = (half - psd[i]) / (psd[i + 1] - psd[i]).max(1e-30);
            left_w = omegas[i] + t * (omegas[i + 1] - omegas[i]);
            break;
        }
    }
    let mut right_w = omegas[hi_idx];
    for i in peak_idx..hi_idx {
        if psd[i + 1] <= half {
            let t = (half - psd[i]) / (psd[i + 1] - psd[i]).min(-1e-30);
            right_w = omegas[i] + t * (omegas[i + 1] - omegas[i]);
            break;
        }
    }
    0.5 * (right_w - left_w)
}

// ---------------------------------------------------------------------------
// Physics Presets: Jaynes-Cummings Vacuum Rabi & Mollow Triplet
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JaynesCummingsReport {
    pub peak_minus_omega: f64,
    pub peak_plus_omega: f64,
    pub analytic_splitting: f64,
    pub liouvillian_residual: f64,
    pub trace_err: f64,
    pub herm_err: f64,
    pub min_eigenvalue: f64,
    pub sample_omegas: Vec<f64>,
    pub sample_psd: Vec<f64>,
}

/// Driven-damped resonant Jaynes-Cummings vacuum Rabi doublet via sparse steady state + QRT + FFT.
pub fn jaynes_cummings_rabi_spectrum(
    w0: f64,
    g: f64,
    kappa: f64,
    gamma: f64,
    probe: f64,
    n_cav: usize,
) -> Result<JaynesCummingsReport, String> {
    if !g.is_finite() || g <= 0.0 || kappa <= 0.0 || gamma <= 0.0 || probe <= 0.0 || n_cav < 2 {
        return Err("Invalid Jaynes-Cummings parameters".into());
    }
    if g <= 0.25 * (kappa - gamma).abs() {
        return Err("Jaynes-Cummings parameters not in strong-coupling Rabi regime".into());
    }
    let a = destroy(n_cav)?.kron(&pauli_i());
    let ad = create(n_cav)?.kron(&pauli_i());
    let id_c = QObj::identity(vec![n_cav])?;
    let sm = id_c.kron(&QObj::dense(
        vec![2],
        vec![
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ZERO,
        ],
    )?);
    let sp = sm.dag();
    let sz = id_c.kron(&pauli_z());
    let n_op = ad.mul(&a)?;

    // Rotating frame at w_probe = w0 (shifted back by w0 on output omegas).
    let h = n_op
        .scale(QComplex::ZERO)
        .add(&sz.scale(QComplex::ZERO))?
        .add(&ad.mul(&sm)?.add(&a.mul(&sp)?)?.scale(QComplex::from_re(g)))?
        .add(&a.add(&ad)?.scale(QComplex::from_re(probe)))?;
    let c_ops = vec![(kappa, a.clone()), (gamma, sm)];
    let l_csr = build_liouvillian_csr(&h, &c_ops)?;
    let ss = steadystate_from_liouvillian(&l_csr, &h.dims, SteadyStateMethod::DirectLu, 1e-12)?;

    let decay_rate = 0.25 * (kappa + gamma);
    let t_max = (14.0 / decay_rate).max(16.0 / g);
    let n_pts = 512usize;
    let dt = t_max / (n_pts as f64);
    let taus: Vec<f64> = (0..n_pts).map(|i| i as f64 * dt).collect();
    let ode_cfg = AdaptiveOdeConfig {
        solver: RkSolver::Tsit5,
        rtol: 1e-9,
        atol: 1e-11,
        ..AdaptiveOdeConfig::default()
    };
    let corr = two_time_correlation_ss(&l_csr, &ss.rho_ss, &ad, &a, &taus, true, &ode_cfg)?;
    let spec = spectrum_from_correlation(&taus, &corr, 8)?;

    let mid = spec.omegas.len() / 2;
    let mut idx_minus = 0usize;
    for i in 1..mid {
        if spec.psd[i] > spec.psd[idx_minus] {
            idx_minus = i;
        }
    }
    let mut idx_plus = mid;
    for i in (mid + 1)..spec.omegas.len() {
        if spec.psd[i] > spec.psd[idx_plus] {
            idx_plus = i;
        }
    }
    let (wm, _) = refine_peak_parabolic(&spec.omegas, &spec.psd, idx_minus);
    let (wp, _) = refine_peak_parabolic(&spec.omegas, &spec.psd, idx_plus);
    let analytic_splitting = (g * g - (0.25 * (kappa - gamma)).powi(2)).sqrt();

    let stride = (spec.omegas.len() / 64).max(1);
    let sample_omegas: Vec<f64> = spec
        .omegas
        .iter()
        .step_by(stride)
        .map(|&w| w + w0)
        .collect();
    let sample_psd: Vec<f64> = spec.psd.iter().step_by(stride).copied().collect();

    Ok(JaynesCummingsReport {
        peak_minus_omega: wm + w0,
        peak_plus_omega: wp + w0,
        analytic_splitting,
        liouvillian_residual: ss.liouvillian_residual,
        trace_err: ss.trace_err,
        herm_err: ss.herm_err,
        min_eigenvalue: ss.min_eigenvalue,
        sample_omegas,
        sample_psd,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MollowTripletReport {
    pub center_omega: f64,
    pub sideband_minus_omega: f64,
    pub sideband_plus_omega: f64,
    pub center_to_sideband_ratio: f64,
    pub center_hwhm: f64,
    pub sideband_hwhm: f64,
    pub liouvillian_residual: f64,
    pub sample_omegas: Vec<f64>,
    pub sample_psd: Vec<f64>,
}

/// Strongly driven two-level atom resonance fluorescence Mollow triplet spectrum via QRT + FFT.
pub fn mollow_triplet_spectrum(omega_rabi: f64, gamma: f64) -> Result<MollowTripletReport, String> {
    if !omega_rabi.is_finite() || omega_rabi <= 0.0 || !gamma.is_finite() || gamma <= 0.0 {
        return Err("Mollow triplet requires finite omega_rabi > 0 and gamma > 0".into());
    }
    let sx = crate::qobj::pauli_x();
    let sm = QObj::dense(
        vec![2],
        vec![
            QComplex::ZERO,
            QComplex::ONE,
            QComplex::ZERO,
            QComplex::ZERO,
        ],
    )?;
    let sp = sm.dag();
    let h = sx.scale(QComplex::from_re(0.5 * omega_rabi));
    let c_ops = vec![(gamma, sm.clone())];
    let l_csr = build_liouvillian_csr(&h, &c_ops)?;
    let ss = steadystate_from_liouvillian(&l_csr, &h.dims, SteadyStateMethod::DirectLu, 1e-12)?;

    let t_max = 32.0 / gamma;
    let n_pts = 2048usize;
    let dt = t_max / (n_pts as f64);
    let taus: Vec<f64> = (0..n_pts).map(|i| i as f64 * dt).collect();
    let ode_cfg = AdaptiveOdeConfig {
        solver: RkSolver::Vern7,
        rtol: 1e-10,
        atol: 1e-12,
        ..AdaptiveOdeConfig::default()
    };
    let corr = two_time_correlation_ss(&l_csr, &ss.rho_ss, &sp, &sm, &taus, true, &ode_cfg)?;
    let spec = spectrum_from_correlation(&taus, &corr, 8)?;

    let find_band_peak = |w_lo: f64, w_hi: f64| -> (usize, usize, usize) {
        let lo = spec
            .omegas
            .partition_point(|&w| w < w_lo)
            .min(spec.omegas.len() - 1);
        let hi = spec
            .omegas
            .partition_point(|&w| w <= w_hi)
            .saturating_sub(1)
            .max(lo);
        let mut p = lo;
        for i in (lo + 1)..=hi {
            if spec.psd[i] > spec.psd[p] {
                p = i;
            }
        }
        (lo, hi, p)
    };

    let hw = 0.45 * omega_rabi;
    let (cl, ch, cp) = find_band_peak(-hw, hw);
    let (ml, mh, mp) = find_band_peak(-omega_rabi - hw, -omega_rabi + hw);
    let (pl, ph, pp) = find_band_peak(omega_rabi - hw, omega_rabi + hw);

    let (wc, hc) = refine_peak_parabolic(&spec.omegas, &spec.psd, cp);
    let (wm, hm) = refine_peak_parabolic(&spec.omegas, &spec.psd, mp);
    let (wp, hp) = refine_peak_parabolic(&spec.omegas, &spec.psd, pp);
    let center_hwhm = measure_hwhm(&spec.omegas, &spec.psd, cl, ch, cp);
    let side_hwhm_m = measure_hwhm(&spec.omegas, &spec.psd, ml, mh, mp);
    let side_hwhm_p = measure_hwhm(&spec.omegas, &spec.psd, pl, ph, pp);
    let sideband_hwhm = 0.5 * (side_hwhm_m + side_hwhm_p);
    let ratio = hc / (0.5 * (hm + hp)).max(1e-30);

    let stride = (spec.omegas.len() / 64).max(1);
    Ok(MollowTripletReport {
        center_omega: wc,
        sideband_minus_omega: wm,
        sideband_plus_omega: wp,
        center_to_sideband_ratio: ratio,
        center_hwhm,
        sideband_hwhm,
        liouvillian_residual: ss.liouvillian_residual,
        sample_omegas: spec.omegas.iter().step_by(stride).copied().collect(),
        sample_psd: spec.psd.iter().step_by(stride).copied().collect(),
    })
}

// ---------------------------------------------------------------------------
// Internal Complex Vector Utilities
// ---------------------------------------------------------------------------

fn cvec_inner(a: &[QComplex], b: &[QComplex]) -> QComplex {
    a.iter().zip(b).fold(QComplex::ZERO, |acc, (ai, bi)| {
        acc.c_add(ai.conj().c_mul(*bi))
    })
}

fn cvec_norm(v: &[QComplex]) -> f64 {
    v.iter().map(|z| z.norm_sq()).sum::<f64>().sqrt()
}

fn cvec_scale(v: &mut [QComplex], s: f64) {
    for z in v.iter_mut() {
        *z = z.scale(s);
    }
}
