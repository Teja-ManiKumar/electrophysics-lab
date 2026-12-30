//! `ep-chip` — WP-4.1 cycle-accurate RV32IM/Custom-ISA CPU kernel.
//!
//! Provenance: every execution surface in this crate is a
//! [`ep_core::ProvenanceBadge::SimulatedArchitecturalModel`] architectural
//! model — a deterministic, bounded, functional execution engine. It is NOT a
//! timing-closed RTL model, a cycle/power silicon measurement, or an ISA
//! certification (Builder Rule 5).
//!
//! Modules:
//! - [`isa`]: RV32IM field extraction + the exact encoders used by the
//!   reference harnesses (`packages/chip-engine/src/rv32.mjs` `asm` helpers).
//! - [`cpu`]: strict bounded RV32I 2.1 + M 2.0 single-hart core — register
//!   semantics, traps (misaligned/illegal/access-fault/ecall/ebreak), atomic
//!   commit, opt-in M extension, explicit CSR rejection (ECALL/EBREAK stop
//!   semantics), deterministic little-endian flat-RAM memory image. This is
//!   the Rust mirror of the Phase 0 IL-8/RV32IM bounded reference
//!   (`js/labs/rv32i/rv32i.js`), which CI differentiates against real
//!   QEMU user-mode on the bounded ISA subset (Phase 8 protocol).
//! - [`twin`]: the Bay-3 digital-twin CPU — a bit-exact port of
//!   `packages/chip-engine/src/rv32.mjs` including its declared cycle model
//!   (1 CPI ALU, 2 loads/stores, +1 taken branch) and its documented
//!   reference-harness behaviors (see the module docs for the exact list).
//! - [`power`]: dynamic power accounting `P_dyn = α·C·V²·f`
//!   (`03_PHYSICS_MATH_FUNDAMENTALS.md` §3) over instruction-class switching
//!   activity, using `ep-core` SI units.
//! - [`custom`]: the custom-ISA hook — deterministic, fail-closed dispatch of
//!   the RISC-V custom-0/custom-1 opcode space to a registered handler.
//! - [`tpu`]: WP-4.3 weight-stationary systolic TPU — INT8/per-axis-QDQ
//!   quantized GEMM with exact INT32 accumulation (saturating + documented
//!   overflow events, fail-closed `K_max = 2³¹/(255·255)` admission), the
//!   exact §3 wave-front cycle/utilization equations
//!   `cycles = ceil(M/P)·ceil(N/P)·(K + 2P − 2)`, an EXPERIMENTAL Q4
//!   multi-radix mode (2 digits/byte packing + nearest-partition dequant pass
//!   onto the verified Q4 LDO levels), and per-tile MAC activity & switching
//!   power telemetry for the 64-tile 3D SoC heatmap. Bit-exact against the
//!   `packages/chip-engine/src/accelerators.mjs` oracle (§5: TPU GEMM oracle
//!   = exact INT8 reference math, tolerance bit-exact).
//!
//! - [`soc`]: WP-4.4 Apple-M-class unified-memory SoC interposer composer —
//!   the NoC fabric (1 cycle/hop over the sealed `02` floorplan routes),
//!   LPDDR5/HBM/PCIe memory stacks from the SHA-256-verified 07 vault
//!   payload, the unified zero-copy vs discrete-PCIe DMA comparison engine
//!   (bit-exact vs the `packages/chip-engine` oracle), §3 Roofline +
//!   Little's Law bounds, and the closed-loop DVFS thermal-throttle
//!   controller (125 °C stepwise / ±5 °C hysteresis / 200 °C
//!   `si_thermal_runaway` latch) coupled to `ep-thermal` tile temps.
//!
//! - [`gpu`]: WP-4.2 SIMT GPU warp-execution engine — configurable warp
//!   width (bit-packed per-lane predicate masks, `u64`), reconvergence
//!   stack, shared-memory bank-conflict accounting (classic
//!   `banks = warp_width` model with the broadcast exception), §3 occupancy
//!   (`active lanes / warp width`), vector ALU ops, and
//!   `P_dyn = α·C·V²·f` scaled by active lanes. The scheduler surface is
//!   bit-exact against `packages/chip-engine/src/accelerators.mjs ::
//!   simulateWarpKernel` (§3: divergent warp costs 2× the uniform warp —
//!   cycle counts identical, asserted against the committed golden fixture).
//!
//! Oracle calibration (`03_PHYSICS_MATH_FUNDAMENTALS.md` §5): RV32IM
//! execution is bit-exact against the Phase 0 harness. The QEMU user-mode
//! differential reuses the Phase 8 protocol on the same bounded program and
//! SKIPs with an explicit unavailability note when `qemu-riscv32` is absent
//! (never silently passes).

pub mod alu_pnr;
pub mod asic_router;
pub mod bus_fabric;
pub mod cpu;
pub mod cts;
pub mod custom;
pub mod custom_arch;
pub mod drc_geometry;
pub mod elf_debugger;
pub mod floorplan;
pub mod foundry_rules;
pub mod fpga_export;
pub mod freeform_layout;
pub mod gdb_rsp;
pub mod gdsii;
pub mod gpu;
pub mod gpu_pipeline;
pub mod hdl_emit;
pub mod isa;
pub mod layout;
pub mod lef_def;
pub mod lockstep_dv;
pub mod logic_capture;
pub mod lvs;
pub mod mcu32_peripherals;
pub mod mmu_cache;
pub mod pdk_stats;
pub mod pdn_ir;
pub mod peripherals;
pub mod placement;
pub mod power;
pub mod rcx;
pub mod rv64gc;
pub mod rvfi_pmp;
pub mod sensors;
pub mod simt_tensor;
pub mod soc;
pub mod soc_composer;
pub mod timing_closure;
pub mod tpu;
pub mod tpu_decoupled;
pub mod twin;

pub use alu_pnr::{
    build_sky130_well_tap, compile_hierarchical_alu, place_and_cts_block,
    route_hierarchical_alu_multilayer, run_hierarchical_alu_closure, six_hierarchical_alu_specs,
    well_tap_width_nm, AluCarryArch, AluCornerSta, AluMultiCornerStaReport,
    HierarchicalAluClosureSpec, HierarchicalAluPnrSummary, HierarchicalAluRequest,
    HierarchicalAluResult, HierarchicalAluSignoffReport, StaCorner, StdCellKind,
};
pub use asic_router::{
    build_hierarchical_alu_routing_netlist, build_synthetic_routing_benchmark,
    materialize_routed_layout, route_asic, AsicRouteResult, InsertedAntennaDiode, RouteLayer,
    RouteNet, RoutePin, RoutedVia, RouterConfig, WireSegment,
};
pub use bus_fabric::{
    audit_fabric_cdc, audit_verilog_ready_valid_loops, axi4_next_addr, compile_csr_and_memory_map,
    default_soc_fabric_spec, generate_fabric_rtl, run_multi_master_contention_stress,
    simulate_wormhole_noc, verify_noc_cdg_deadlock_free, Axi4Interconnect, AxiBurstKind,
    AxiReadBeat, AxiResp, AxiWriteResp, BusFabricSim, BusFabricSpec, BusMasterSpec, BusProtocol,
    BusSlaveSpec, BusTxnRecord, CdcAuditReport, CdcCrossingReport, CdcSynchronizerKind,
    ClockDomainSpec, CompiledCsrBundle, ContentionStressReport, CsrAccessPolicy, CsrBitAccess,
    CsrBitFieldSpec, CsrFieldSpec, CsrRegisterBankSim, CsrRegisterSpec, FlitKind,
    GeneratedFabricArtifact, MemoryRegionSpec, NocCdgAuditReport, NocFlit, NocSimReport,
    NocTopology, ResolvedMemoryRegion, SocMasterRole, SocSlaveRole, StreamChannelSpec,
    WishboneB4Bus, WishboneReq, WishboneResp,
};
pub use cpu::{Cpu, CpuError, CpuIsa, RunResult, StepOutcome, Trace, Trap};
pub use cts::{
    synthesize_clock_tree, ClockSink, CtsConfig, CtsNode, CtsNodeKind, CtsResult, CtsSegment,
};
pub use custom::{CustomEffect, CustomIsaHook, ExtendedCustomIsaHook};
pub use custom_arch::{
    run_custom_arch, BlankChipFloorplanSpec, CustomArchReport, CustomArchRequest, CustomIsaSpec,
    CustomOpDef, DieBlockSpec, OpSemantics,
};
pub use drc_geometry::{
    check_enclosure, check_end_of_line_spacing, check_latchup_tap_distance, check_min_area,
    check_min_enclosed_hole_area, check_min_width, check_sliding_window_density,
    check_spacing_and_notch, check_wide_metal_slotting, check_wide_metal_spacing,
    octilinear_boolean, BBoxNm, BoolOp, GeomViolationMarker, OctiBooleanResult, OctiTrapezoid2x,
    OrthoRegion, OrthoSlab, PointNm, PolygonNm, RTreeNm,
};
pub use floorplan::{
    synthesize_floorplan, synthesize_pdn_mesh, Floorplan, FloorplanConfig, IoPadPlacement,
    IoPadRole, IoPadSpec, IoSide, MacroPlacement, MacroSpec, PdnConfig, PdnLayer, PdnMesh,
    PdnPowerPad, PdnStripe, PdnViaPillar, PowerNet, RowOrientation, StandardCellRow,
};
pub use foundry_rules::{
    build_sky130_foundry_5metal_coupon, extract_foundry_rcx, load_full_foundry_deck_from_dir,
    run_cumulative_antenna_check, run_foundry_antenna_check, run_foundry_drc, run_full_foundry_drc,
    run_sky130a_foundry_signoff, verify_and_parse_foundry_rule_pack,
    verify_and_parse_full_foundry_deck, AntennaAreaMode, AntennaReport, AntennaRule,
    AntennaViolation, CumulativeAntennaReport, CumulativeAntennaViolation, FoundryManifestEntry,
    FoundryRcxTables, FoundryRuleEntry, FoundryRuleManifest, FoundrySignoffReport, FullDrcOptions,
    FullDrcReport, FullDrcViolation, FullFoundryRuleDeck, GdsLayerSpec, InterlayerCapEntry,
    LayerEnclosureRule, LayerGeometryRule, RuleSeverity, Sky130FoundryRulePack,
    FOUNDRY_FULL_DRC_DECK_FORMAT, FOUNDRY_RULE_MANIFEST_FORMAT, FOUNDRY_RULE_PACK_FORMAT,
};
pub use fpga_export::{
    export_fpga_prototype, reference_rv32_uart_spi_soc_spec, FpgaArchFamily, FpgaBoardSpec,
    FpgaPrototypeBundle, PinConstraint, PortDirKind, SocPortSpec, SocTopModuleSpec,
};
pub use freeform_layout::{
    compile_transistor_schematic_to_layout, run_freeform_layout, FreeformLayoutReport,
    FreeformLayoutRequest,
};
pub use gdb_rsp::{
    decode_u64_le_hex, encode_u64_le_hex, frame_rsp_packet, gdb_demo_program, parse_rsp_packet,
    rsp_checksum, run_gdb_rsp_demo_session, GdbRspStub, GdbRspStub64, GdbSessionSummary,
};
pub use gdsii::{
    build_fabrication_bundle, f64_to_ibm_real8, ibm_real8_to_f64, read_gdsii, sha256_hex,
    write_gdsii, FabricationBundle, GdsError,
};
pub use gpu::{
    bank_conflicts, ops_per_cycle, BranchOutcome, GpuConfig, GpuError, KernelRunResult,
    LaneOutcome, ReconvergenceFrame, SharedAccess, VectorAluOp, WarpExecution, WarpRunTelemetry,
    WarpScheduler, CAP_PER_LANE_EVENT_F, DEFAULT_SHARED_BANKS, DEFAULT_VDD, DEFAULT_WARP_WIDTH,
    GPU_BADGE, MAX_WARP_WIDTH, POWER_TDP_W, TEMP_MAX_C, TEMP_MIN_C, WARP_WIDTH_AMD,
    WARP_WIDTH_INTEL, WARP_WIDTH_NVIDIA,
};
pub use gpu_pipeline::{
    run_accel_pipeline_preset, AccelPresetResult, SimtAluOp, SimtInst, SimtPipeline,
    SimtPipelineConfig, SimtPipelineReport, SimtSchedulerPolicy,
};
pub use hdl_emit::{
    emit_custom_isa_hdl, emit_systolic_mac_2x2_hdl, eval_custom_op, reference_mac_crc_bitperm_spec,
    run_custom_isa_golden_trace, validate_custom_isa_hdl, CustomEncodingSpec, CustomHdlMode,
    CustomIsaHdlSpec, CustomOpKind, CustomTraceEntry, EmittedHdlArtifact, PipelineStageSpec,
    STANDARD_RV32I_OPCODES,
};
pub use isa::{expand_rvc, nan_box_f32, unbox_f32, CANONICAL_QNAN_F32, CANONICAL_QNAN_F64};
pub use layout::{
    build_sky130_and2_library, build_sky130_buf2_library, build_sky130_inv1,
    build_sky130_inv3_chain_library, build_sky130_nand2, build_sky130_nor2,
    build_sky130_or2_library, run_drc, ArrayRef, CellRef, DrcReport, DrcViolation, LayoutCell,
    LayoutLabel, LayoutLibrary, LayoutRect, RectNm, Sky130Layer,
};
pub use lef_def::{
    parse_def, parse_lef, write_def, write_lef, DefComponent, DefDesign, DefNet, DefPin,
    DefRouteSeg, DefRow, DefTrack, LefDirection, LefLayer, LefLayerKind, LefLibrary, LefMacro,
    LefPin, LefRect, LefSite, LEF_DEF_UNITS_PER_MICRON,
};
pub use lockstep_dv::{
    run_lockstep_dv_campaign, run_mutant_kill_suite, DutMutantKind, FunctionalCoverageReport,
    LockstepDivergenceReport, LockstepDvConfig, LockstepDvReport, MutantSuiteReport, RvfiPacket64,
};
pub use logic_capture::{
    BridgeTxnKind, BridgeTxnRecord, CaptureReport, CaptureState, CapturedSample, OnChipTraceBuffer,
    SignalProbe, TriggerCondition, VirtualHostBridge,
};
pub use lvs::{
    audit_layout_topology, build_hierarchical_alu_lvs_design, build_multi_device_showcase_coupon,
    extract_layout_netlist, extract_multi_device_netlist, foundry_lvs_device_families,
    reduce_multi_device_netlist, run_hierarchical_lvs, run_lvs, run_multi_device_lvs,
    schematic_and2, schematic_buf2, schematic_inv1, schematic_inv3_chain, schematic_nand2,
    schematic_nor2, schematic_or2, DeviceMarker, ExtractedDeviceKind, ExtractedNetlist,
    FoundryLvsFamilySpec, HierarchicalLvsCell, HierarchicalLvsDesign, HierarchicalLvsReport,
    HierarchicalSubcellInst, LayoutTopologyAudit, LvsDevice, LvsMismatchDetail, LvsMismatchKind,
    LvsOptions, LvsPrimitiveKind, LvsReductionConfig, LvsReport, LvsSchematic, MosChannelType,
    MultiDevice, MultiDeviceLvsReport, MultiDeviceNetlist,
};
pub use mcu32_peripherals::{
    canfd_crc, run_scatter_gather_dma, CanFdController, CanFdFrame, ComplementaryPwmUnit, Dac12Bit,
    DmaDescriptor, DmaTransferReport, PioInst, PioStateMachine, QuadratureEncoder, SarAdc12Bit,
};
pub use mmu_cache::{
    BranchPredictor, BranchPredictorStats, CacheConfig, CacheStats, Clint, CoherentCacheHierarchy,
    CoherentMesiCluster, MesiState, MmuAccessKind, MmuFault, MmuFaultKind, MmuMode, MmuStats,
    MmuTransCtx, MmuUnit, Plic, Pmp64Entry, Pmp64Unit, SetAssocCache, TlbEntry, TlbSet, CLINT_BASE,
    PAGE_SIZE, PLIC_BASE, UART0_BASE,
};
pub use pdk_stats::{
    estimate_high_sigma_tail, run_statistical_pdk_campaign, sample_correlated_process_vectors,
    PdkCampaignConfig, PdkStatsProfile, StatisticalPdkCampaignReport, PROCESS_PARAM_NAMES,
};
pub use pdn_ir::{
    build_spice_netlist_for_pdn_net, extract_single_net_pdn_graph, generate_uniform_cell_taps,
    run_pdn_ir_signoff, DynamicIrSample, InstanceIrResult, PdnBranch, PdnIrSignoffReport, PdnNode,
    PdnSignoffConfig, SegmentEmTelemetry, SingleNetPdnGraph,
};
pub use peripherals::{
    compile_board_firmware, BusTraceEvent, ElectricalPinFault, GpioMode, GpioPinState, McuCore,
    McuRunReport, PeripheralBus, PeripheralError, PwmChannelState, DEFAULT_CLOCK_HZ,
    DEFAULT_GPIO_MAX_V, MMIO_BASE, MMIO_END, REG_ADC_BASE, REG_ADC_FAULT, REG_GPIO_DEBOUNCE,
    REG_GPIO_DIR, REG_GPIO_FAULT, REG_GPIO_IN, REG_GPIO_OUT, REG_GPIO_PULLUP, REG_I2C_ADDR,
    REG_I2C_RX, REG_I2C_TX, REG_OW_CMD, REG_OW_RX, REG_PWM_DUTY_BASE, REG_PWM_PERIOD_BASE,
    REG_SPI_CS, REG_SPI_TXRX, REG_TIMER_CTRL, REG_TIMER_ECHO_US, REG_UART_BAUD, REG_UART_RX,
    REG_UART_TX,
};
pub use placement::{
    abacus_legalize_cells, build_synthetic_placement_benchmark, place_and_legalize,
    relegalize_incremental, FreeSubSegment, InfraCellKind, LegalizedCoords, PlacedCell,
    PlacedInfraCell, PlacementCellSpec, PlacementConfig, PlacementNet, PlacementNetPin,
    PlacementResult,
};
pub use power::{
    compute_tile_power, fmax_derated_mhz, DynamicPowerModel, Farad, Hertz, InstancePowerTap,
    InstructionMix, IrStaDerating, PowerError, TilePowerParams, TilePowerReport,
};
pub use rcx::{
    export_extracted_spef, export_extracted_spice, export_pex_spice_25d, export_spef_25d,
    extract_rcx, extract_rcx_25d, extract_rcx_multicorner, CornerSegmentR, CouplingCap,
    CouplingCap25D, ElectrostaticCrossingCalibration, MultiCornerRcxReport, NetParasitics,
    NetRcx25D, Rcx25DReport, RcxCorner, RcxReport, SpefPinConn, SKY130_COX_FF_PER_UM2,
};
pub use rv64gc::{
    CoreStepOutcome, CoreTelemetry, CsrBank, Rv64GcConfig, Rv64GcCore, RvXlen, FFLAG_DZ, FFLAG_NV,
    FFLAG_NX, FFLAG_OF, FFLAG_UF,
};
pub use rvfi_pmp::{
    run_lockstep_differential, run_rv32im_compliance_suite, verify_rvfi_invariants,
    ComplianceSuiteReport, LockstepReport, PmpAccessKind, PmpAddrMode, PmpEntry, PmpFault, PmpUnit,
    PrivilegeMode, RvfiCpu, RvfiRecord, RvfiStepOutcome,
};
pub use sensors::{
    evaluate_all_sensors, evaluate_sensor, EnvironmentState, SensorError, SensorEvalResult,
    ALL_SENSOR_IDS,
};
pub use soc::{
    alpha_energy, bytes_per_cycle, compare_architectures, copy_time_cycles, littles_law, roofline,
    submission_latency_cycles, ArchResult, CacheHierarchy, CompareDelta, CompareOptions,
    CompareResult, DvfsAction, DvfsController, DvfsEvent, FloorplanBlock, Hbm, InterposerReference,
    Lpddr5, MemoryKind, NoCFabric, Pcie, RooflineBound, RooflineResult, SocBaselines, SocError,
    SocFloorplan, DVFS_HYSTERESIS_C, DVFS_STEP_PCT, RUNAWAY_THRESHOLD_C, SOC_BADGE,
    THROTTLE_THRESHOLD_C,
};
pub use tpu::{
    pack_q4, unpack_q4, OverflowEvent, OverflowPolicy, Q4DequantTable, Q4Packed, Q4Result,
    QdqScales, SystolicResult, SystolicTpu, TileTelemetry, TpuConfig, TpuError,
};
pub use tpu_decoupled::{
    BankedMemoryStats, DecoupledTpu, DecoupledTpuConfig, DecoupledTpuReport, TpuDataflow,
};
pub use twin::{TwinCpu, TwinWindowActivity};

pub use elf_debugger::{
    build_minimal_elf64_with_dwarf, build_sv39_uart_boot_elf64, parse_elf64, Dwarf64LineEntry,
    Elf64Image, Elf64LoadSegment, Elf64Symbol, Rv32DebugStepReport, Rv32DebugStopReason,
    Rv32ElfDebugger, Rv32ExceptionRecord, Rv32IrqEvent, Rv32PrivilegeMode, Rv32SourceLocation,
    Rv32Watchpoint, Rv32WatchpointHit, IRQ_BIT_DMA, IRQ_BIT_I2C, IRQ_BIT_SPI, IRQ_BIT_TIMER,
    IRQ_BIT_UART, MCAUSE_BREAKPOINT, MCAUSE_ECALL_M_MODE, MCAUSE_ECALL_U_MODE,
    MCAUSE_ILLEGAL_INSTR, MCAUSE_INTERRUPT_BIT, MCAUSE_MISALIGNED_ACCESS, MCAUSE_PRIV_MMIO_FAULT,
    RV32_MMIO_DMA_CTRL, RV32_MMIO_DMA_DST, RV32_MMIO_DMA_LEN, RV32_MMIO_DMA_SRC,
    RV32_MMIO_DMA_STATUS, RV32_MMIO_I2C_ADDR, RV32_MMIO_I2C_RX, RV32_MMIO_I2C_TX,
    RV32_MMIO_IRQ_ENABLE, RV32_MMIO_IRQ_PENDING, RV32_MMIO_MCAUSE, RV32_MMIO_MEPC,
    RV32_MMIO_PRIV_MODE, RV32_MMIO_SPI_RX, RV32_MMIO_SPI_STATUS, RV32_MMIO_SPI_TX,
    RV32_MMIO_TIM_CMP, RV32_MMIO_TIM_CNT, RV32_MMIO_TIM_CTRL, RV32_MMIO_UART_TX,
};
pub use simt_tensor::{
    bf16_bits_to_f32, f16_bits_to_f32, f32_to_bf16_bits, f32_to_f16_bits,
    global_coalescing_metrics, run_simt_divergent_reduction_fp32, run_simt_vector_add_fp32,
    run_tensor_conv2d, run_tensor_tiled_gemm, shared_bank_access_cycles, Conv2dSpec,
    RooflineBottleneck, RooflineReport, SimtCoreParams, SimtKernelReport, StallBreakdown,
    TensorDtype, TensorGemmReport, TiledGemmSpec, TimelineEvent,
};
pub use soc_composer::{
    compose_custom_soc, compose_custom_soc_with_fabric, CustomSocReport, CustomSocSpec,
    HeterogeneousTileKind, SocCornerThermalReport, SocFabricComposeSpec, SocFabricLink,
    SocThermalCorner, SocTileSpec, TileThermalTelemetry, SOC_COMPOSER_PROVENANCE,
};
pub use timing_closure::{
    build_setup_plus_hold_benchmark, build_underbuffered_setup_benchmark, run_timing_closure,
    CornerClosureMetrics, TimingClosureConfig, TimingClosureResult, TimingCorner, TimingGateFunc,
    TimingNet, TimingNode,
};
