//! `ep-packager` — Sprint 3 Physical IC Macromodel Compiler & SKY130 ALU Signoff Gate.
//!
//! Zero external runtime dependencies (Law 8), `#![forbid(unsafe_code)]`, wasm32-compatible.

#![forbid(unsafe_code)]

pub mod alu_signoff;
pub mod epic;
pub mod ibis;
pub mod nldm;
pub mod package_rlgc;
pub mod thermomech;

pub use alu_signoff::{
    audit_six_alu_campaign, AluCampaignSummary, AluPhysicalReceipt, AluSignoffStatus,
    SIX_SKY130_ALUS,
};
pub use epic::{EpicBundle, EPIC_FORMAT};
pub use ibis::{
    estimate_ground_bounce_v, IbisBufferModel, IbisIvPoint, IbisKFactorPoint, IbisPinModel,
    IbisRampSpec, IbisVtPoint, IbisWaveformTable, PackageFootprint, PackageParasitics, PinRole,
};
pub use nldm::{
    characterize_cmos_corner, corner_effective_r_on, simulate_stage_point, CornerName, NldmSample,
    NldmTable, DEFAULT_LOADS_F, DEFAULT_SLEWS_PS,
};
pub use package_rlgc::{
    extract_interposer_tsv_rdl, extract_package_rlgc, rosa_greenhouse_self_l_h,
    simulate_die_package_pcb_ssn, verify_cholesky_spd, DieToBallPortMap, InterposerSpec,
    InterposerTsvRdlReport, PackageGeometrySpec, PackageRlgcReport, PackageStyle, PinSignalRole,
    PortMappingEntry, SsnScenarioConfig, SsnTransientReport, Vec3Mm, WirebondSpec,
};
pub use thermomech::{
    coffin_manson_fatigue_cycles, engelmaier_solder_fatigue_cycles,
    timoshenko_bimaterial_curvature, DispAxis, ElementStress, EngelmaierInputs, EngelmaierReport,
    ThermoElasticMaterial, ThermoMechFem3D, ThermoMechResult,
};
