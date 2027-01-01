//! `ep-pcb` — Sprint 4 Physically Predictive PCB & Solderless Breadboard Engine.
//!
//! Zero external runtime dependencies (Law 8), `#![forbid(unsafe_code)]`, wasm32-compatible.

#![forbid(unsafe_code)]

pub mod astar_router;
pub mod breadboard;
pub mod drc;
pub mod drc_rules_engine;
pub mod eda_exchange;
pub mod footprints;
pub mod hierarchical_system;
pub mod ipc2581;
pub mod kicad_io;
pub mod kicad_sch;
pub mod manufacturing;
pub mod multilayer_stackup;
pub mod parasitics;
pub mod pdn_thermal;
pub mod pns_router;
pub mod polygon_pour;
pub mod pours;
pub mod router;
pub mod schematic_erc;
pub mod sipi;
pub mod stackup;
pub mod step_io;
pub mod touchstone;
pub mod zip_writer;

pub use breadboard::{BreadboardNetParasitics, BreadboardProfile};
pub use drc::{
    ipc2152_delta_t_c, ipc2152_max_current_a, ipc2221_min_clearance_mm, ipc2221b_min_clearance_mm,
    onderdonk_fusing_current_a, run_drc, DrcRules, DrcViolation, DrcViolationKind,
    Ipc2221LayerClass,
};
pub use drc_rules_engine::{
    build_5000_seg_8layer_benchmark_board, build_adversarial_dfm_board, evaluate_declarative_drc,
    parse_declarative_drc_rules, parse_sexpr_document, parse_sexpr_located, run_signoff_drc_dfm,
    ConstraintContext, ConstraintMetric, CopperSliverIsland, DeclarativeDrcReport,
    DeclarativeDrcRule, DeclarativeDrcViolation, DeclarativeRuleSet, LocatedSExpr, RuleSeverity,
    SExpr, SignoffBoardSpec, SignoffDiffPairRule, SignoffDrcReport, SignoffDrcViolation,
    SignoffPad, SignoffRuleConfig, SignoffSegment, SignoffSilkLine, SignoffVia,
    ThermalReliefPadCheck, UnplatedSlot,
};
pub use eda_exchange::{
    build_reference_eda_artifacts, export_footprint_module, export_open_sexpr_board,
    export_open_sexpr_schematic, export_symbol_library, open_sexpr_board_max_delta_nm,
    parse_footprint_module, parse_open_sexpr_board, parse_open_sexpr_schematic,
    parse_symbol_library, run_drc_eda_preset, DrcEdaPresetReport, EdaFootprintModule,
    EdaLibraryRoundtripReport, EdaModuleLine, EdaModulePad, EdaSymbolDef, EdaSymbolLibrary,
    EdaSymbolPin, EdaSymbolProperty, OpenSexprArc, OpenSexprBoard, OpenSexprCutout,
    OpenSexprDiffPair, OpenSexprFootprint, OpenSexprNetClass, OpenSexprPad, OpenSexprPowerFlag,
    OpenSexprSchLabel, OpenSexprSchPin, OpenSexprSchSymbol, OpenSexprSchWire, OpenSexprSchematic,
    OpenSexprTrack, OpenSexprVia, OpenSexprZone, STANDARD_DECLARATIVE_DRC_RULES,
};
pub use footprints::{
    place_footprint, AbsolutePad, FootprintPackage, LocalPad, PadKind, PadShape, PlacedFootprint,
    SilkLine,
};
pub use hierarchical_system::{
    route_diff_pair_meander, run_hierarchical_pcb_system, BoardOutlinePolygon, CustomFootprintDef,
    CustomPadDef, CustomSymbolDef, DiffPairRouteRequest, DiffPairRouteResult,
    HierarchicalPcbSystemReport, HierarchicalPcbSystemRequest, HierarchicalSheet, StackupLayerDef,
    SystemAssemblySpec,
};
pub use ipc2581::{
    default_copper_layer_names, export_ipc2581_xml, validate_ipc2581_xml, Ipc2581ExportOptions,
    Ipc2581ValidationReport,
};
pub use kicad_io::{
    export_fabrication_bundle, export_kicad_pcb, export_kicad_pcb_assembly, parse_kicad_pcb,
    parse_kicad_pcb_assembly, parse_kicad_pcb_assembly_with_diagnostics, FabricationBundle,
    KicadImportDiagnostic,
};
pub use manufacturing::{
    emit_excellon_npth_with_slots, emit_excellon_pth_with_slots, emit_gerber_x2_annotated,
    export_bom_csv, export_cpl_csv, export_jlcpcb_zip, export_manufacturing_bundle,
    export_production_fab_package, run_assembly_drc, validate_excellon_drl,
    validate_excellon_strict, validate_gerber_rs274x, validate_gerber_x2, AssemblyDrcKind,
    AssemblyDrcReport, AssemblyDrcViolation, BoardCutoutRect, BoardSlot, ExcellonValidationReport,
    FabPackageRequest, GerberX2ValidationReport, NpthHole, PcbAssembly, PcbManufacturingBundle,
    ProductionFabPackage,
};
pub use multilayer_stackup::{
    analyze_via_stub, compute_copper_roughness, coupled_microstrip_zdiff, djordjevic_sarkar_eps,
    microstrip_thick_z0, stripline_thick_z0, synthesize_diff_pair_width,
    synthesize_single_ended_width, DispersiveEpsSample, ImpedanceSynthesisResult,
    LayerMaterialKind, MultiLayerStackup, RoughnessSample, StackupLayerEntry, ViaSpanDef,
    ViaSpanKind, ViaStubAnalysisReport, WarpageAuditReport, UM_PER_CU_OZ,
};
pub use parasitics::{
    copper_resistivity, extract_parallel_crosstalk, extract_trace_parasitics,
    extract_via_parasitics, microstrip_hammerstad_jensen, skin_depth_m, stamp_trace_into_transient,
    trace_ac_resistance_ohm, trace_dc_resistance_ohm, CrosstalkPair, StampModel, TraceParasitics,
    ViaParasitics,
};
pub use pdn_thermal::{
    analyze_pdn_ac_sweep, decap_anti_resonance_hz, evaluate_trace_pdn_thermal,
    export_plane_ir_spice_netlist, optimize_pdn_decaps, solve_plane_ir_drop, PdnAcConfig,
    PdnAcSweepReport, PdnDecapCandidate, PdnOptimizationReport, PlaneCurrentSink, PlaneIrProblem,
    PlaneIrReport, PlaneVerticalViaLink, PlaneViaTap, TraceThermalReport,
};
pub use pours::{
    evaluate_copper_pour, extract_perforated_plane_mesh, AntiPadVoid, CopperPour,
    PerforatedPlaneMesh, PourAnalysis, ThermalReliefSpec,
};
pub use router::{
    compute_ratsnest, route_octilinear_45, stitch_ground_vias, NetClass, RatsnestAirwire,
};
pub use schematic_erc::{
    run_schematic_erc, SchematicComponent, SchematicErcIssue, SchematicErcReport,
    SchematicErcSeverity,
};
pub use sipi::{
    analyze_diff_pair, analyze_pdn_impedance, compute_channel_sparams_and_tdr,
    coupled_microstrip_z_diff, evaluate_cascade_sparam, generate_prbs_bits, high_precision_erfc,
    run_pcb_sipi_signoff, simulate_cascade_step_tdr, simulate_coupled_next_fext,
    simulate_prbs_eye_and_bathtub, ChannelSipiAnalysis, ComplexSParamMatrix, CoupledLineSegment,
    CrosstalkWaveReport, DecapSpec, DiffPairAnalysis, DiffPairSpec, EyeBathtubReport,
    PcbSipiSignoffConfig, PcbSipiSignoffReport, PdnAnalysis, PdnImpedancePoint, PrbsKind,
    SParamPoint, StepTdrProfileReport, TdrPoint,
};
pub use stackup::{CopperLayer, PcbBoard, PcbStackup, TraceSegment, Via};
pub use zip_writer::{build_stored_zip, crc32_ieee, encode_base64, verify_stored_zip_crc32};

pub use astar_router::{
    route_assembly_astar_ripup, route_multinet_pathfinder, AStarRouteReport, AStarRouterConfig,
    MultiLayerRouteNetRequest, MultiNetPathfinderConfig, MultiNetPathfinderReport,
};
pub use kicad_sch::{
    export_kicad_sch, parse_kicad_sch, parse_kicad_sch_with_diagnostics, KicadSchLabel,
    KicadSchSymbol, KicadSchWire, KicadSchematic,
};
pub use pns_router::{
    audit_board_clearances_nm, generate_teardrops, generate_via_stitching_fence,
    generate_via_stitching_fence_rf, max_stitch_via_pitch_mm, mm_to_nm, nm_to_mm,
    point_to_segment_closer_than_nm, route_and_tune_diff_pair, route_coupled_diff_pair,
    route_push_and_shove, route_push_and_shove_cascade, route_walkaround,
    run_mcu_ddr_spi_4layer_benchmark, run_pns_router_preset, segment_to_rect_closer_than_nm,
    segment_to_segment_closer_than_nm, segments_intersect_nm, BBoxNm, CoupledDiffPairReport,
    CoupledDiffPairRequest, DiffPairPhaseReport, DiffPairPhaseRequest, KeepoutZoneNm,
    McuDdrSpiBoardReport, PnsExtendedRequest, PnsFailureRegion, PnsMode, PnsPresetReport,
    PnsRouteReport, PnsRouteRequest, PnsRouterConfig, RfViaStitchReport, SpatialGeomNm,
    SpatialIndexNm, SpatialItemKind, SpatialItemNm, TeardropShape, ViaStitchReport, NM_PER_MM,
};
pub use polygon_pour::{
    audit_pour_island_clearances, compute_copper_pour_polygons, extract_pour_clearance_bboxes_nm,
    Point2D, Polygon2D, PourBooleanConfig, PourBooleanResult, PourClearanceAudit, PourSlabBBoxNm,
};
pub use step_io::{
    check_assembly_step_collisions, component_step_aabb_mm, export_assembly_step,
    export_assembly_step_with_cutouts, parse_step_sandboxed, validate_step_brep_solids,
    StepBoundingBoxMm, StepBrepValidationReport, StepCollisionKind, StepCollisionReport,
    StepCollisionViolation, StepReadReport, MAX_STEP_BYTES, MAX_STEP_ENTITIES,
};
pub use touchstone::{
    compare_touchstone_to_simulated, parse_touchstone_snp, ComplexS, TouchstoneComparisonReport,
    TouchstoneFormatKind, TouchstoneResidualPoint, TouchstoneSample, TouchstoneSnpReport,
};
