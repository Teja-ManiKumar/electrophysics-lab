/**
 * WP-1.1 / WP-8.1 — typed contracts for the desktop shell IPC and shared Rust/WASM live kernel.
 */

export type DesktopRuntime = 'tauri-desktop' | 'browser';
export const KERNEL_PROTOCOL_VERSION = 'ep-kernel/live/1' as const;

export interface PingResponse {
  pong: boolean;
  echo: string | null;
  tsUnixMs: number;
  runtime: DesktopRuntime;
  error?: string;
}

export interface VersionInfo {
  appName: string | null;
  appVersion: string | null;
  tauriVersion: string | null;
  os: string | null;
  arch: string | null;
  family: string | null;
  webviewRuntime: string | null;
  kernelAttached: boolean;
  kernelProtocol?: string | null;
  mode: DesktopRuntime;
}

export interface AdmissionBudgets {
  quantumMaxQubits: number;
  mnaMaxNodes: number;
  mnaMaxVoltageSources: number;
  thermalMaxCols: number;
  thermalMaxRows: number;
  arenaMaxBytes: number;
}

export interface AdmissionStatus {
  admitted: boolean;
  mode: string | null;
  reason: string | null;
  budgets: AdmissionBudgets | null;
  budgetSource: string | null;
  available: boolean;
}

export type SolveWorkload =
  | { type: 'idle' }
  | { type: 'quantum'; qubits: number }
  | { type: 'mna'; nodes: number; voltageSources: number }
  | { type: 'thermal'; cols: number; rows: number };

export interface SolveRequest {
  workload: SolveWorkload;
}

export interface SolverFrameCircuit {
  id: string;
  nodeVoltages: number[];
  currents: number[];
  vgsMax?: number;
  vgsMaxNode?: string | null;
}

export interface SolverFrame {
  format: 'invention-lab/solver-frame/1';
  frameId: number;
  tSimS: number;
  live?: boolean;
  circuits: SolverFrameCircuit[];
  thermal: {
    gridMaxC: number;
    tiles?: Record<string, number>;
    traceC?: number;
    junctionC?: number;
    cryoK?: number;
  };
  provenance: { badge: string; solver?: string };
  note?: string;
}

export interface SolveOutcome {
  admitted: boolean;
  reason: string | null;
  frame: SolverFrame | null;
}

export interface FileDialogOptions {
  title?: string;
  filters?: Array<{ name: string; extensions: string[] }>;
  kind?: 'open-file' | 'save-file';
  defaultFileName?: string;
}

export interface ProjectFileWriteResult {
  available: boolean;
  ok: boolean;
  path: string | null;
  bytes: number;
  reason: string | null;
}

export interface ProjectFileReadResult {
  available: boolean;
  ok: boolean;
  name: string;
  text: string;
  bytes: number;
  reason: string | null;
}

export interface FileDialogResult {
  available: boolean;
  accepted: boolean;
  path: string | null;
  cancelled: boolean;
  reason: string | null;
}

// ---------------------------------------------------------------------------
// WP-8.1 shared Native Rust IPC / WASM live dispatcher contracts
// ---------------------------------------------------------------------------

export type KernelBackendKind = 'native-rust' | 'wasm' | 'starting' | 'error';

export type CircuitElementInput =
  | { kind: 'resistor'; a: string; b: string; r: number; label: string }
  | { kind: 'vSource'; a: string; b: string; v: number; label: string }
  | { kind: 'iSource'; a: string; b: string; i: number; label: string }
  | {
      kind: 'mosfet';
      mosType: 'n' | 'p';
      g: string;
      d: string;
      s: string;
      vth: number;
      kp: number;
      lambda: number;
      label: string;
    };

export type KernelAdmissionRequest =
  | { kind: 'quantum_interactive'; nQubits: number }
  | { kind: 'mna'; nodes: number; voltageSources: number }
  | { kind: 'thermal_grid'; cols: number; rows: number }
  | { kind: 'arena'; bytes: number };

export type LivePayload =
  | {
      kind: 'quantumFullStack'
  | {
      kind: "foundryFullDrc"
  | {
      kind: "floorplanPdnSignoff";
      preset?: "sky130a_rv32_tile" | "sky130a_starved_met4" | "sky130a_missing_vias" | string;
      totalStaticCurrentA?: number;
      dynamicPeakMultiplier?: number;
      met4StripeWidthNm?: number;
      omitCenterViaPillars?: boolean;
      vddV?: number;
      floorplanConfig?: Record<string, unknown>;
      pdnConfig?: Record<string, unknown>;
      signoffConfig?: Record<string, unknown>;
    };
      processNode?: "SKY130A" | "GF180MCU";
      preset?: string;
      met5TailLengthNm?: number;
      includeAntennaDiode?: boolean;
      options?: Record<string, unknown>;
      cell?: Record<string, unknown>;
    };
      modality:
        | 'superconducting_transmon'
        | 'fluxonium'
        | 'neutral_atom_rb87'
        | 'trapped_ion_yb171'
        | 'silicon_spin_28si'
        | 'photonic_soi';
      codeFamily?: 'rotated_surface' | 'color_code_2d' | 'bivariate_bicycle_qldpc';
      decoder?: 'erasure_aware_matching' | 'union_find';
      distance?: number;
      rounds?: number;
      shots?: number;
      seed?: number;
      workloadName?: string;
      logicalQubits?: number;
      toffoliEquivalent?: number;
      reactionDepth?: number;
      targetAlgorithmError?: number;
      numMagicFactories?: number;
      overrideP2q?: number;
    }
  | { kind: 'idle' }
  | {
      kind: 'placementCts';
      preset?: 'sky130a_demo_block' | 'custom' | string;
      cellCount?: number;
      netCount?: number;
      sinkCount?: number;
      targetSkewPs?: number;
      maxSlewPs?: number;
      seed?: number;
      floorplanConfig?: Record<string, unknown>;
      cells?: Record<string, unknown>[];
      nets?: Record<string, unknown>[];
      placementConfig?: Record<string, unknown>;
      clockSinks?: Record<string, unknown>[];
      ctsConfig?: Record<string, unknown>;
    }
  | {
      kind: 'asicRoute';
      preset?: 'alu8_multilayer' | 'sky130a_antenna_repair' | 'custom' | string;
      netCount?: number;
      bitWidth?: number;
      nets?: Record<string, unknown>[];
      routerConfig?: Record<string, unknown>;
    }
  | {
      kind: 'timingClosure';
      preset?:
        | 'sky130a_underbuffered_setup'
        | 'sky130a_setup_and_hold'
        | 'sky130a_impossible_period'
        | 'custom'
        | string;
      clockPeriodPs?: number;
      maxCapFf?: number;
      maxSlewPs?: number;
      nodes?: Record<string, unknown>[];
      nets?: Record<string, unknown>[];
      closureConfig?: Record<string, unknown>;
    }
  | {
      kind: 'hierarchicalLvs';
      preset?:
        | 'alu8_hierarchical'
        | 'sky130a_fingered_reduction'
        | 'sky130a_adversarial_width_mismatch'
        | 'sky130a_multi_device_showcase'
        | string;
      bitWidth?: number;
      reductionConfig?: Record<string, unknown>;
    }
  | {
      kind: 'rcxExtract';
      preset?: 'sky130a_5metal_coupon' | string;
      corner?: 'min' | 'nom' | 'max' | string;
      includeCoupling?: boolean;
    }
  | {
      kind: 'hierarchicalAluSignoff';
      bitWidth?: 8 | 16 | 32 | number;
      arch?: 'ripple' | 'prefix' | string;
    }
  | {
      kind: 'statisticalPdkCampaign';
      pdk?: 'sky130a' | 'gf180mcu' | string;
      mcMmSwitch?: 'process_only' | 'mismatch_only' | 'process_and_mismatch' | string;
      primitiveTrials?: number;
      aluTrials?: number;
      seed?: number;
    }
  | {
      kind: 'socFabricCompose';
      preset?: 'ep_v3_reference_soc' | 'overlap_negative_control' | string;
      stressRounds?: number;
    }
  | {
      kind: 'riscvCoreBoot';
      banner?: string;
      maxSteps?: number;
    }
  | {
      kind: 'customHdlEmit';
      preset?: 'mac_crc_bitperm_8bit' | 'systolic_2x2' | 'overlap_negative_control' | string;
      clockMhz?: number;
    }
  | {
      kind: 'simtTensorRun';
      kernel?: 'vector_add' | 'tiled_gemm' | string;
      dtype?: 'fp32' | 'fp16' | 'bf16' | 'int8' | string;
      dim?: number;
    }
  | {
      kind: 'lockstepDvCampaign';
      seed?: number;
      targetInstructions?: number;
    }
  | {
      kind: 'mcuPeripheralBench';
      deadTimeCycles?: number;
      canPayloadBytes?: number;
    }
  | {
      kind: 'fpgaPrototypeExport';
      soc?: Record<string, unknown>;
      board?: Record<string, unknown>;
      socRtl?: string;
    }
  | {
      kind: 'socThermalDvfsCosim';
      config?: Record<string, unknown>;
    }
  | {
      kind: 'pcbStackupAnalyze';
      copperLayers?: number;
      highSpeed?: boolean;
      stackupSexpr?: string;
      targetZ0Ohm?: number;
      targetZDiffOhm?: number;
      backdrillStubMm?: number;
    }
  | {
      kind: 'pcbAutoroutePns';
      preset?: string;
      boardWidthMm?: number;
      boardHeightMm?: number;
      nets?: Record<string, unknown>[];
      keepouts?: Record<string, unknown>[];
    }
  | {
      kind: 'pcbDrcDfmSignoff';
      preset?: string;
      board?: Record<string, unknown>;
      rules?: Record<string, unknown>;
    }
  | {
      kind: 'siEyeIbisAnalyze';
      preset?: string;
      bitRateGbps?: number;
      aggressorCount?: number;
      mismatchOhm?: number;
    }
  | {
      kind: 'pcbPdnOptimize';
      config?: Record<string, unknown>;
      initialDecaps?: Record<string, unknown>[];
      catalog?: Record<string, unknown>[];
    }
  | {
      kind: 'packageInterposerCoDesign';
      style?: 'qfn' | 'bga' | 'wlcsp' | 'flip_chip_c4' | 'interposer_2p5d';
      signalToGndRatio?: number;
      hasExposedThermalPad?: boolean;
      siConductivitySPerM?: number;
      freqHz?: number;
      ssnConfig?: Record<string, unknown>;
    }
  | {
      kind: 'pcbFabPackageExport';
      layerCount?: number;
      injectShort?: boolean;
      allowUnverifiedDraft?: boolean;
      stepAp242?: boolean;
    }
  | {
      kind: 'closedLoopPowerCosim';
      config?: Record<string, unknown>;
    }
  | {
      kind: 'quantumHamiltonianSpectrum';
      modality: 'transmon' | 'fluxonium' | 'rydberg' | 'spin_qubit';
      ecGhz?: number;
      ejGhz?: number;
      elGhz?: number;
      phiExtRad?: number;
      nG?: number;
      cutoff?: number;
    }
  | {
      kind: 'quantumOpenSystem';
      preset: 'jaynes_cummings_rabi' | 'mollow_triplet';
      g?: number;
      kappa?: number;
      gamma?: number;
      probe?: number;
      nCav?: number;
      omegaRabi?: number;
    }
  | {
      kind: 'quantumNonMarkovian';
      preset: 'bosonic_heom' | 'floquet_markov' | 'rouchon_sme' | 'one_over_f_echo';
      eta?: number;
    }
  | {
      kind: 'qpuEmQuantize';
      preset: 'coupled_transmon_resonator';
      ljNh?: number;
    }
  | {
      kind: 'quantumOptimalControl';
      preset: 'transmon_xpi2_grape' | 'transmon_xpi2_crab' | 'coupled_cz' | 'coupled_iswap';
      uMax?: number;
    }
  | {
      kind: 'quantumRfReadoutDsp';
      mode?: 'full_preset' | 'eight_tone_pfb' | 'amp_cascade';
      paNAddPhotons?: number;
      phaseSensitive?: boolean;
      freqHz?: number;
    }
  | {
      kind: 'quantumCharacterization';
      mode?: 'full_preset' | 'fit_t1_csv';
      csvLog?: string;
    }
  | {
      kind: 'quantumPtmExtract';
      mode?: 'full_preset' | 'lindblad_d3' | 'leakage_hook_qec';
      gamma1?: number;
      gammaPhi?: number;
      gammaLeak?: number;
      duration?: number;
    }
  | {
      kind: 'qpuYieldSignoff';
      sigmaRn?: number;
      nTrials?: number;
      seed?: number;
      pTh?: number;
      forceQuench?: boolean;
    }
  | {
      kind: 'quantumCircuitIr';
      mode?: 'roundtrip' | 'gradient';
      qasm: string;
      bindings?: Record<string, number>;
    }
  | {
      kind: 'quantumTranspileSynth';
      mode?: 'route_heavy_hex_20q' | 'ross_selinger';
      trials?: number;
      seed?: number;
      theta?: number;
      epsilon?: number;
    }
  | { kind: 'admissionCheck'; request: KernelAdmissionRequest }
  | { kind: 'circuitDc'; nodes: string[]; elements: CircuitElementInput[] }
  | { kind: 'thermalStep'; cols: number; rows: number; dtS: number; steps: number; powerW: number; drivePowerW?: number }
  | { kind: 'logicAnalyze'; radix: number; gate: string }
  | { kind: 'logicAlu'; family: 'binary' | 'balanced_ternary' | 'unbalanced_ternary' | 'q4' }
  | { kind: 'chipStep'; programWords?: number[]; maxCycles?: number; m?: number; n?: number; k?: number; tileTempsC?: number[] }
  | { kind: 'chipGpu'; lanes: number; warpWidth?: number; seed?: number; divergentMod?: number }
  | { kind: 'chipTpu'; mode: 'int8' | 'q4'; m?: number; n?: number; k?: number; gridP?: number }
  | { kind: 'quantumQasm'; qasm: string; seed?: number; readoutFidelity?: number }
  | {
      kind: 'quantumHybrid';
      program: 'feedback' | 'bell' | 'ghz';
      nQubits?: number;
      clockMhz?: number;
      drivePowerW?: number;
      seed?: number;
      readoutFidelity?: number;
    }
  | {
      kind: 'quantumQec';
      code: 'bitflip' | 'surface' | 'rotated_surface' | 'surface_frame';
      p: number;
      trials: number;
      seed?: number;
      distance?: number;
      nQubits?: number;
      decoder?: 'mwpm' | 'union_find' | 'lookup';
    }
  | {
      kind: 'quantumMps';
      nQubits: number;
      chiMax: number;
      circuit?: 'ghz' | 'random' | 'product';
      layers?: number;
      seed?: number;
    }
  | {
      kind: 'coInventor';
      domain: CoInventorDomain;
      seed?: number;
      spsaIterations?: number;
      nmIterations?: number;
      evalBudget?: number;
      initialParams?: number[];
    }
  | {
      kind: 'circuitCornerEval';
      device: 'sky130a_nfet' | 'sky130a_pfet' | 'freepdk45_nfet' | 'freepdk45_pfet' | 'asap7_nfet' | 'asap7_pfet';
      corner: 'TT' | 'SS' | 'FF';
      tempC: number;
      vgsV: number;
      vdsV: number;
      wUm?: number;
      lUm?: number;
      seed?: number | null;
      resistorTol?: 'pct_1' | 'pct_5' | 'pct_10' | null;
      supplyRipple?: 'pct_5' | 'pct_10' | null;
    }
  | {
      kind: 'monteCarloSweep';
      deviceFamily?: 'sky130a' | 'freepdk45' | 'asap7';
      trials: number;
      seed: number;
      cornerMode?: 'ALL' | 'TT' | 'SS' | 'FF';
      nominalTempC?: number;
      tempSigmaC?: number;
      nominalVddV?: number;
      supplyRipple?: 'pct_5' | 'pct_10' | 'none' | null;
      resistorTol?: 'pct_1' | 'pct_5' | 'pct_10' | 'none' | null;
      capacitorTol?: 'pct_1' | 'pct_5' | 'pct_10' | 'none' | null;
      includeMismatch?: boolean;
      loadROhm?: number;
      loadCFf?: number;
      clockMhz?: number;
      maxDelayPs?: number;
      maxPowerUw?: number;
      nodes?: number;
      voltageSources?: number;
      startTrial?: number;
      chunkSize?: number;
      includeSamples?: boolean;
      maxWorkers?: number;
      arenaBytesOverride?: number;
    }
  | {
      kind: 'yieldReport';
      deviceFamily?: 'sky130a' | 'freepdk45' | 'asap7';
      trials: number;
      seed: number;
      cornerMode?: 'ALL' | 'TT' | 'SS' | 'FF';
      nominalTempC?: number;
      tempSigmaC?: number;
      nominalVddV?: number;
      supplyRipple?: 'pct_5' | 'pct_10' | 'none' | null;
      resistorTol?: 'pct_1' | 'pct_5' | 'pct_10' | 'none' | null;
      capacitorTol?: 'pct_1' | 'pct_5' | 'pct_10' | 'none' | null;
      maxDelayPs?: number;
      radix?: number;
      minNoiseMarginV?: number;
      traceTempC?: number | null;
      pcbTempC?: number | null;
      junctionTempC?: number | null;
      cryoLoadW?: number | null;
      uncalibratedComponents?: string[];
      labScope?: 'logic' | 'silicon' | 'chips_soc' | 'pcb' | 'quantum' | 'full_system';
      drcLvsViolations?: number | null;
      socMaxPowerW?: number | null;
      socPowerBudgetW?: number | null;
      pcbSiPiViolations?: number | null;
      qecPhysicalErrorRate?: number | null;
      qecThresholdRate?: number | null;
      activeDesign?: {
        designId?: string;
        devices: Array<{
          componentId: string;
          netId: string;
          kind?: string;
          vStressV?: number;
          soaLimitV?: number;
          calibrated?: boolean;
          position3d?: [number, number, number];
        }>;
        traces: Array<{
          traceId: string;
          netId: string;
          currentA: number;
          widthMm?: number;
          thicknessUm?: number;
          ampacityLimitA?: number;
          position3d?: [number, number, number];
        }>;
      };
      verifiedCalibrationSha256?: string | null;
    }
  | {
      kind: 'mcuRun';
      firmware?: string;
      vRefV?: number;
      adcVoltagesV?: number[];
      gpioInputsV?: Record<string, number>;
      echoUs?: number;
      maxSteps?: number;
    }
  | {
      kind: 'sensorEval';
      moduleId?: string;
      environment?: Record<string, unknown>;
    }
  | {
      kind: 'mixedSignalRun';
      preset?: 'ring_oscillator' | 'bus_contention' | 'q4_staircase' | 'inductive_flyback';
      endPs?: number;
      vddV?: number;
      rOhm?: number;
      cF?: number;
      maxPinCurrentA?: number;
    }
  | {
      kind: 'mixedSignalCosim';
      driverKind?: 'avr_pwm' | 'avr_hex' | 'verilog_rtl';
      intelHex?: string | null;
      avrPort?: string;
      pwmDuty?: number;
      avrCycles?: number;
      verilogSource?: string | null;
      rtlOutputPin?: string | null;
      clockPeriodPs?: number;
      endPs?: number;
      vddV?: number;
      loadTopology?: 'rc_lowpass' | 'rc_divider' | 'rl_inductive';
      rOhm?: number;
      cF?: number;
      lH?: number;
      ambientTempC?: number;
      rThetaCW?: number;
      cThermalJPerC?: number;
    }
  | {
      kind: 'avrRun';
      intelHex?: string | null;
      preset?: 'blink_toggle' | 'timer0_pwm' | 'adc_read' | 'usart_hello';
      maxCycles?: number;
      vCcV?: number;
      bodLevel?: 'disabled' | '1.8' | '2.7' | '4.3';
      adcChannels?: Array<{ channel: number; voltageV: number; sourceImpedanceOhm?: number }>;
    }
  | {
      kind: 'avrSessionStart';
      intelHex: string;
      boardProfile?: 'uno_r3' | 'nano' | 'pro_mini_3v3';
      vCcV?: number;
      bodLevel?: 'disabled' | '1.8' | '2.7' | '4.3';
      spiLoopback?: boolean;
      twiSlaves?: Record<number, number[]>;
    }
  | {
      kind: 'avrSessionStep';
      cycles?: number;
      singleStep?: boolean;
      serialRx?: string | null;
      digitalInputs?: Record<string, boolean | null>;
      adcChannels?: Array<{ channel: number; voltageV: number; sourceImpedanceOhm?: number }>;
      vCcV?: number;
      breakpoints?: number[];
    }
  | {
      kind: 'avrSessionReset';
    }
  | {
      kind: 'spiceAnalyze';
      mode?: 'op' | 'dcSweep' | 'acBode' | 'tran' | 'noise' | 'fft' | 'step';
      spiceSource: string;
      sweepSource?: string;
      probeNode?: string;
      startV?: number;
      stopV?: number;
      points?: number;
      fStartHz?: number;
      fStopHz?: number;
      tStopS?: number;
      dtS?: number;
      tempC?: number;
      fundamentalHz?: number;
      stepParam?: string;
      stepValues?: number[];
      stepAnalysis?: 'op' | 'dcSweep' | 'acBode' | 'tran';
    }
  | {
      kind: 'logicTimingHdl';
      preset?: 'pipeline_sta' | 'tff_divider' | 'q4_mod4_counter' | 'q4_moore_fsm' | 'custom_verilog';
      verilogSource?: string;
      clockPeriodPs?: number;
      gateDelayPs?: number;
      tHoldPs?: number;
      maxTicks?: number;
    }
  | {
      kind: 'siliconTapeout';
      cellKind?: 'sky130_inv1' | 'sky130_nand2' | 'sky130_nor2' | 'sky130_buf2' | 'sky130_and2' | 'sky130_or2' | 'sky130_inv3_chain';
      wNNm?: number;
      wPNm?: number;
      lNm?: number;
      injectDrcDefect?: boolean;
      injectLvsMismatch?: boolean;
    }
  | {
      kind: 'rtlToGds';
      verilogSource: string;
      clockPeriodPs?: number;
      targetRows?: number;
      wNNm?: number;
      wPNm?: number;
      lNm?: number;
      injectDrcDefect?: boolean;
    }
  | {
      kind: 'pcbAnalyze';
      board: Record<string, unknown>;
      tempC?: number;
      signalRiseTimeNs?: number;
      segmentCurrentsA?: Record<string, number>;
      includeFabricationBundle?: boolean;
      breadboardMode?: boolean;
    }
  | {
      kind: 'pcbManufacture';
      assembly: Record<string, unknown>;
      rules?: Record<string, unknown>;
      includeZipBase64?: boolean;
    }
  | {
      kind: 'pcbSipiSignoff';
      assembly: Record<string, unknown>;
      config?: Record<string, unknown>;
      rules?: Record<string, unknown>;
      includeZipBase64?: boolean;
    }
  | {
      kind: 'pcbKicadRoundtrip';
      mode: 'export' | 'import';
      assembly?: Record<string, unknown>;
      kicadPcb?: string;
      boardName?: string;
    }
  | {
      kind: 'schematicErc';
      supplyV?: number;
      components: Array<{
        id: string;
        kind: string;
        label: string;
        valueOhm?: number;
        netA: string;
        netB: string;
      }>;
    }
  | {
      kind: 'pcbRoute45';
      idPrefix?: string;
      net: string;
      layer: 'FCu' | 'In1Cu' | 'In2Cu' | 'BCu';
      widthMm?: number;
      isPowerNet?: boolean;
      maxVoltageV?: number;
      x1Mm: number;
      y1Mm: number;
      x2Mm: number;
      y2Mm: number;
      horizFirst?: boolean;
    }
  | {
      kind: 'packagerCompile';
      name?: string;
      radix?: 'binary' | 'ternary' | 'q4';
      footprint?: 'dip8' | 'dip14' | 'dip16' | 'dip28' | 'soic8' | 'soic16' | 'qfn32';
      vDdV?: number;
      rOnTt25cOhm?: number;
      cIntF?: number;
      leakageW?: number;
      ssoSwitchingOutputs?: number;
      aluReceipts?: Array<Record<string, unknown>>;
    }

  | {
      kind: 'quantumCryoStack';
      driveLine?: Record<string, unknown>;
      iqImbalance?: Record<string, unknown>;
      readoutParams?: Record<string, unknown> | null;
    }

  | {
      kind: 'customDeviceSweep';
      name: string;
      equation: string;
      vMin?: number;
      vMax?: number;
      points?: number;
      state?: number;
      params?: Record<string, number>;
    }
  | {
      kind: 'logic7State';
      inputs?: Record<string, string>;
      gates?: Array<{ id: string; op: string; inputs: string[]; outputNet: string }>;
    }
  | {
      kind: 'logicCustomAlgebra';
      preset?: string;
      alphabet?: { name: string; symbols: string[]; voltagesV?: number[]; order?: number[] };
      operators?: Array<{
        name: string;
        arity: number;
        definition: { kind: 'table'; outputs: number[] } | { kind: 'expr'; source: string };
      }>;
      gates?: Array<{ id: string; op: string; inputs: string[] }>;
      inputs?: Record<string, number>;
    }
  | {
      kind: 'multiRadixSynth';
      preset?: 'ternary_fa_unbalanced' | 'ternary_fa_balanced' | 'ternary_4trit_alu' | 'q4_4quat_alu';
      request?: {
        name: string;
        radix: number;
        inputNames: string[];
        symbols?: string[];
        outputs: Array<number | null>;
      };
      style?: 'multi_threshold_cmos' | 'pass_transistor' | 'current_mode';
      strategy?: 'exact_quine_mc_cluskey' | 'heuristic_cover' | 'auto';
      corners?: Array<{
        name: string;
        vddV: number;
        tempC: number;
        vthShiftV: number;
        transitionHalfWidthV: number;
        outputRailDropV: number;
        noiseV: number;
      }>;
      verifyMna?: boolean;
    }  | {
      kind: 'compiledSim';
      preset?: 'sdf_pipeline';
      mode?: 'cycle' | 'event';
      netlist?: Record<string, unknown>;
      sdfSource?: string;
      sdfCorner?: 'min' | 'typ' | 'max';
      stimulus?: Array<{ net: string; timePs: number; value: string }>;
      assertions?: Array<Record<string, unknown>>;
      maxTimePs?: number;
    }  | {
      kind: 'mcmmSta';
      verilog?: string;
      netlist?: Record<string, unknown>;
      libertySource?: string;
      spefSource?: string;
      sdcSource?: string;
      clockTree?: Record<string, unknown>;
      corners?: Array<Record<string, unknown>>;
      modeName?: string;
    }  | {
      kind: 'formalVerify';
      mode: 'cec' | 'bmc' | 'k_induction' | 'smt2';
      specVerilog?: string;
      implVerilog?: string;
      btor2Source?: string;
      smt2Source?: string;
      maxK?: number;
      maxConflicts?: number;
      recordDrat?: boolean;
    }  | {
      kind: 'logicEquivalence';
      radix: number;
      lhs: {
        inputs: string[];
        gates: Array<{ id: string; op: string; inputs: string[]; constValue?: number }>;
        outputs: Record<string, string>;
      };
      rhs: {
        inputs: string[];
        gates: Array<{ id: string; op: string; inputs: string[]; constValue?: number }>;
        outputs: Record<string, string>;
      };
      alphabet?: { name: string; symbols: string[]; voltagesV?: number[]; order?: number[] };
      customOperators?: Array<{
        name: string;
        arity: number;
        definition: { kind: 'table'; outputs: number[] } | { kind: 'expr'; source: string };
      }>;
    }
  | {
      kind: 'mcuCircuitCosim';
      intelHex: string;
      boardProfile?: 'uno_r3' | 'nano' | 'pro_mini_3v3';
      supplyV?: number;
      supplySeriesOhm?: number;
      bodLevel?: 'disabled' | '1.8v' | '2.7v' | '4.3v';
      dieTempC?: number;
      nodes: string[];
      elements: Array<
        | { kind: 'resistor'; a: string; b: string; r: number; label: string }
        | { kind: 'vSource'; a: string; b: string; v: number; label: string }
        | { kind: 'iSource'; a: string; b: string; i: number; label: string }
        | {
            kind: 'mosfet';
            mosType: 'n' | 'p';
            g: string;
            d: string;
            s: string;
            vth: number;
            kp: number;
            lambda: number;
            label: string;
          }
      >;
      pinMap: Record<string, string>;
      probeNets?: string[];
      windowCount?: number;
      cyclesPerWindow?: number;
    }
  | {
      kind: 'componentInventionSim';
      component: {
        name: string;
        terminals: string[];
        params?: Array<{ name: string; value: number; unit?: string }>;
        states?: Array<{
          name: string;
          initial: number;
          unit?: string;
          odeExpr: string;
          min?: number | null;
          max?: number | null;
        }>;
        algebraicVars?: Array<{
          name: string;
          initial: number;
          unit?: string;
          residualExpr: string;
        }>;
        terminalCurrents: Record<string, string>;
        strictUnits?: boolean;
      };
      sweepTerminal?: string | null;
      vStart?: number;
      vEnd?: number;
      sweepPoints?: number;
      fixedVoltages?: Record<string, number>;
      tempC?: number;
      transientDrive?: {
        kind: 'dc' | 'sine' | 'pulse' | 'ramp' | string;
        amplitudeV: number;
        offsetV?: number;
        freqHz?: number;
      } | null;
      dtS?: number;
      transientSteps?: number;
    }
  | {
      kind: 'progressiveAgingSim';
      tAmbC?: number;
      dtHours?: number;
      steps?: number;
      components: Array<{
        id: string;
        mechanism: 'interconnect_em' | 'gate_oxide_tddb' | 'mosfet_bti';
        r0Ohm?: number;
        currentA?: number;
        crossSectionUm2?: number;
        lengthUm?: number;
        blechCritAPerCm?: number;
        emAHours?: number;
        emN?: number;
        emEaEv?: number;
        oxideFieldMvPerCm?: number;
        tddbAHours?: number;
        tddbGammaCmPerMv?: number;
        tddbEaEv?: number;
        btiAV?: number;
        btiTimeExp?: number;
        btiEaEv?: number;
        vthShiftLimitV?: number;
        rThCPerW?: number;
        tMaxC?: number;
        emResistanceGain?: number;
      }>;
      edges?: Array<{
        from: string;
        to: string;
        coupling:
          | { kind: 'current_redistribution'; multiplier: number }
          | { kind: 'thermal_coupling'; deltaTCPerW: number }
          | { kind: 'voltage_surge'; fieldMultiplier: number }
          | { kind: 'rail_dependency' };
      }>;
    }
  | {
      kind: 'customArchSim';
      isa: {
        name: string;
        wordBits?: number;
        regCount?: number;
        r0HardwiredZero?: boolean;
        pipelineStages?: number;
        forwarding?: boolean;
        ramWords?: number;
        vddV?: number;
        clockHz?: number;
        cEffFPerOp?: number;
        instructions: Array<{
          mnemonic: string;
          opcode: number;
          semantics: string;
          latencyCycles?: number;
        }>;
      };
      assembly: string;
      maxCycles?: number;
      breakpoints?: number[];
      floorplan?: {
        dieWMm: number;
        dieHMm: number;
        blocks: Array<{
          id: string;
          kind: string;
          xMm: number;
          yMm: number;
          wMm: number;
          hMm: number;
          powerMw?: number;
        }>;
      } | null;
    }
  | {
      kind: 'freeformLayoutSim';
      cellName: string;
      ports?: string[];
      devices: Array<{
        name: string;
        channel: 'NMOS' | 'PMOS' | string;
        gate: string;
        src: string;
        drn: string;
        wNm: number;
        lNm: number;
      }>;
      extraRects?: Array<{
        layer: string;
        rect: { x0: number; y0: number; x1: number; y1: number };
      }>;
      extraLabels?: Array<{
        layer: string;
        xNm: number;
        yNm: number;
        text: string;
      }>;
    }
  | {
      kind: 'hierarchicalPcbSystemSim';
      rootSheetId: string;
      sheets: Array<{
        id: string;
        title: string;
        ports?: string[];
        components?: Array<{
          refdes: string;
          symbolId: string;
          footprintId?: string | null;
          value: string;
          pinNets: Record<string, string>;
        }>;
        subsheets?: Array<{
          instanceName: string;
          sheetId: string;
          portMap: Record<string, string>;
        }>;
      }>;
      symbols?: Array<{
        id: string;
        name: string;
        pins: Array<{
          number: string;
          name: string;
          direction: string;
          xMm: number;
          yMm: number;
        }>;
      }>;
      footprints?: Array<{
        id: string;
        name: string;
        courtyardWMm: number;
        courtyardHMm: number;
        pads: Array<{
          number: string;
          xMm: number;
          yMm: number;
          wMm: number;
          hMm: number;
          drillMm?: number;
          layer?: string;
        }>;
      }>;
      outline: {
        verticesMm: Array<[number, number] | number[]>;
        cutoutCircles?: Array<[number, number, number] | number[]>;
      };
      stackup: Array<{
        name: string;
        kind: string;
        thicknessUm: number;
        er?: number;
        tanDelta?: number;
      }>;
      diffPairRoutes?: Array<{
        id: string;
        netP: string;
        netN: string;
        layerName: string;
        startMm: [number, number] | number[];
        endMm: [number, number] | number[];
        traceWidthMm: number;
        gapMm: number;
        targetLengthMm: number;
        maxSkewMm?: number;
      }>;
      systemAssembly?: {
        enclosureInnerMm: [number, number, number] | number[];
        boards: Array<{
          boardId: string;
          offsetMm: [number, number, number] | number[];
          sizeMm: [number, number, number] | number[];
          powerW?: number;
        }>;
        interconnects?: Array<{
          id: string;
          fromBoard: string;
          toBoard: string;
          lengthMm: number;
          awg: number;
          currentA: number;
        }>;
      } | null;
    }
  | {
      kind: 'arbitraryHamiltonianSim';
      nQubits: number;
      terms: Array<{
        coeffGhz: number;
        pauli: string;
      }>;
      initialBasisState?: number;
      durationNs: number;
      steps?: number;
    }
  | {
      kind: 'qpuDesignSim';
      transmon: {
        id: string;
        padWUm: number;
        padHUm: number;
        padGapUm: number;
        jjIcNa: number;
        substrateEr?: number;
      };
      resonator: {
        lengthMm: number;
        z0Ohm?: number;
        couplingCapFf: number;
        qExternal?: number;
      };
      couplerCapFf?: number;
      cryo: {
        driveLines: number;
        drivePowerDbmAt300k: number;
        totalAttenuationDb: number;
        mixingChamberMk: number;
        mxcCoolingCapacityUw?: number;
      };
    }
  | {
      kind: 'topologyCoInventorSim';
      domain: 'analog_filter_ladder' | 'qpu_coupler_graph';
      seed: number;
      generations?: number;
      populationSize?: number;
      targetMetric: number;
      maxElements?: number;
    }
  | {
      kind: 'spiceBatchSolve';
      mode: 'dc_homotopy' | 'tran_adaptive';
      spiceSource: string;
      probeNodes?: string[];
      tolerance?: number;
      gmin?: number;
      tStopS?: number;
      hMaxS?: number;
      hInitS?: number;
      hMinS?: number;
      reltol?: number;
      maxAcceptedSteps?: number;
    }
  | {
      kind: 'pcbBooleanPour';
      assembly: Record<string, unknown>;
      pourId?: string;
      config?: Record<string, unknown>;
    }
  | {
      kind: 'pcbAstarRoute';
      assembly: Record<string, unknown>;
      config?: Record<string, unknown>;
      mergeIntoAssembly?: boolean;
    }
  | {
      kind: 'pcbStepRoundtrip';
      assembly?: Record<string, unknown>;
      stepText?: string;
    }
  | {
      kind: 'elfDebugInspect';
      elfBase64: string;
    }
  | {
      kind: 'elfDebugRun';
      elfBase64: string;
      mode?: 'continue' | 'step_line' | 'step_instruction';
      maxCycles?: number;
      fCpuHz?: number;
      breakpointLines?: Array<{ file: string; line: number }>;
      breakpointSymbols?: string[];
      watchpoints?: Array<{ id: string; symbol?: string; addr?: number; len?: number }>;
      i2cSlaves?: Array<{ addr7bit: number; rxBytes: number[] }>;
    }
  | {
      kind: 'pcbKicadSchRoundtrip';
      schematic?: Record<string, unknown>;
      kicadSchText?: string;
    }
  | {
      kind: 'hierarchicalAluCompile';
      bitWidth: number;
      designName?: string;
      injectDrcDefect?: boolean;
    }
  | {
      kind: 'emFieldSolve';
      mode: 'tline_2d' | 'transmon_3d';
      tline?: {
        kind: 'microstrip' | 'stripline' | 'differential_microstrip' | 'coplanar_waveguide';
        traceWidthMm: number;
        copperThicknessMm?: number;
        substrateHeightMm: number;
        upperHeightMm?: number;
        spacingMm?: number;
        substrateEr: number;
        tanDelta?: number;
        lengthMm?: number;
        freqGhz?: number;
        gridNx?: number;
        gridNy?: number;
      };
      transmon?: {
        padWUm: number;
        padHUm: number;
        padGapUm: number;
        substrateEr: number;
        pocketMarginUm?: number;
        substrateThicknessUm?: number;
        airHeightUm?: number;
        gridNxy?: number;
        gridNz?: number;
      };
    }
  | {
      kind: 'rtlCompile';
      preset?: string;
      verilog?: string;
      verilogSource?: string;
      files?: Record<string, string>;
      rootFiles?: string[];
      defines?: Record<string, string>;
      strictSynthesis?: boolean;
      fsmEncoding?: 'binary' | 'one_hot' | 'gray';
      topModule?: string;
      clockPeriodPs?: number;
    }
  | {
      kind: 'accelPipeline';
      preset?: string;
      tpu?: Record<string, unknown>;
      gpu?: Record<string, unknown>;
    }
  | {
      kind: 'busFabricDebug';
      preset?: string;
      fabricSpec?: Record<string, unknown>;
      gdbSession?: {
        programWords: number[];
        memoryBytes?: number;
        baseAddr?: number;
        startPc?: number;
        commands: string[];
      };
    }
  | {
      kind: 'pnsRoute';
      preset?: string;
      customRoute?: {
        board: Record<string, unknown>;
        request: Record<string, unknown>;
        config?: Record<string, unknown>;
        rules?: Record<string, unknown>;
        teardropFilletRatio?: number;
      };
    }
  | {
      kind: 'drcConstraints';
      preset?: string;
      customDrc?: {
        assembly: Record<string, unknown>;
        rulesText: string;
        context?: Record<string, unknown>;
      };
    }
  | {
      kind: 'quantumTranspile';
      preset?: string;
      qasmSource?: string;
      customGates?: { numQubits: number; gates: Array<{ op: Record<string, unknown>; qubits: number[] }> };
      target?: Record<string, unknown>;
      config?: Record<string, unknown>;
    }
  | {
      kind: 'quantumTrajectory';
      preset?: string;
      qasmSource?: string;
      customGates?: { numQubits: number; gates: Array<{ op: Record<string, unknown>; qubits: number[] }> };
      simConfig?: Record<string, unknown>;
    }
  | {
      kind: 'quantumStatevectorHybrid';
      mode?: 'fused_porter_thomas' | 'hybrid_feynman_32q';
      numQubits?: number;
      depth?: number;
      maxFusionQubits?: number;
      seed?: number;
    }
  | {
      kind: 'quantumTensorNetwork';
      mode?: 'ghz_cluster_ising_64q' | 'mpdo_noisy_4q';
      numQubits?: number;
      seed?: number;
      gamma?: number;
      depolarizing?: number;
    }
  | {
      kind: 'quantumTableauQec';
      mode?: 'surface_d17_throughput' | 'dem_mc_verify' | 'circuit_text';
      distance?: number;
      rounds?: number;
      shots?: number;
      pData?: number;
      pMeas?: number;
      seed?: number;
      circuitText?: string;
    }
  | {
      kind: 'quantumQecDecodeSuite';
      mode?: 'surface_d50_sparse_blossom' | 'surface_d50_union_find' | 'qldpc_bp_osd' | 'negative_weight_check';
      distance?: number;
      rounds?: number;
      pError?: number;
      shots?: number;
      seed?: number;
    }
  | {
      kind: 'quantumLatticeSurgery';
      mode?: 'hook_distance_check' | 'spacetime_scene' | 'cnot_t_compile' | 'hypergraph_cdcl_verify';
      distance?: number;
      rounds?: number;
      brokenHookSchedule?: boolean;
      maxWeight?: number;
    }
  | {
      kind: 'quantumFtChemCompile';
      mode?: 'subroutine_scaling' | 'molecular_h2_lih' | 'full_ft_bridge';
      bitWidth?: number;
      qromEntries?: number;
      qromLambda?: number;
    }
  | {
      kind: 'quantumFtArchOptimize';
      workload?: 'chemistry_lih' | 'chemistry_h2' | 'factoring_256' | 'factoring_64';
      pPhys?: number;
      pTh?: number;
      epsTotal?: number;
      maxFactories?: number;
      cycleTimeNs?: number;
      maxMxcPowerUw?: number;
      maxWallPlugWatts?: number;
      trials?: number;
    }
  | {
      kind: 'qecDemDecode';
      preset?: string;
      circuitText?: string;
      demText?: string;
      detectorEvents?: number[];
      shots?: number;
      seed?: number;
      distance?: number;
      rounds?: number;
    }
  | {
      kind: 'quantumCalibrationFt';
      preset?: string;
      xeb?: { numQubits: number; depths: number[]; pIncoh: number; pCoh: number; seed?: number };
      readoutMitigation?: {
        perQubitErrors: Array<[number, number]>;
        measuredProbs: number[];
        referenceIdealProbs?: number[];
      };
      ftProgram?: Record<string, unknown>;
    }
  | {
      kind: 'acausalDaeCompile';
      preset?: string;
      spec?: Record<string, unknown>;
      options?: Record<string, unknown>;
      sourceText?: string;
      tEndS?: number;
      dtS?: number;
    }
  | {
      kind: 'daeSymbolicCompile';
      mode?: 'pendulum_360' | 'ladder_sparse';
      stages?: number;
      revolutions?: number;
    }
  | {
      kind: 'hybridDaeSolve';
      mode?: 'robertson_radau' | 'robertson_bdf' | 'pendulum_index3' | 'bouncing_ball' | 'switched_buck';
    }
  | {
      kind: 'fmi3MasterCosim';
      mode?: 'coupled_3fmu' | 'compare_schemes' | 'xml_roundtrip' | 'model_exchange_clocked';
    }
  | {
      kind: 'flowEngineRun';
      mode?: 'silicon_replay' | 'cached_sweep' | 'six_domain';
      clockPeriodNs?: number;
    }
  | {
      kind: 'verificationAdapterAudit';
      mode?: 'manifest_seal_audit' | 'argument_guard_audit';
    }
  | {
      kind: 'labMeasurementImport';
      format: 'touchstone' | 'mdm' | 'oscilloscope_csv' | 'scpi_trace' | 'qpu_histogram';
      payload: string;
      nPorts?: number;
    }
  | {
      kind: 'bayesianCalibrateFit';
      dataset: Record<string, unknown>;
      model: Record<string, unknown>;
      config: Record<string, unknown>;
    }
  | {
      kind: 'publicCalibrationScorecard';
    }
  | {
      kind: 'siliconWaferCalibration';
      deviceId?: 'sky130_nfet' | 'sky130_pfet' | 'ihp_nfet' | 'ihp_pmos';
    }
  | {
      kind: 'pcbTouchstoneCompare';
      touchstoneText: string;
      ports?: number;
      simPoints?: Array<{
        freqMhz: number;
        s11Mag: number;
        s11Db: number;
        s21Mag: number;
        s21Db: number;
        passiveSum: number;
      }>;
    }
  | {
      kind: 'globalUqSobol';
      benchmark: 'ishigami' | 'bandgap_ptat' | 'pcb_zdiff' | 'transmon_f01';
      nBaseSamples?: number;
      seed?: number;
      nBootstrap?: number;
    }
  | {
      kind: 'yieldToleranceCentering';
      domain: 'sky130_diff_amp' | 'pcb_pdn_decap';
      seed?: number;
      optMcTrials?: number;
      verifyMcTrials?: number;
      populationSize?: number;
      generations?: number;
      gpBoIterations?: number;
    }
  | {
      kind: 'fmiCoSim';
      preset?: string;
      modelDescriptionXml?: string;
      customSpec?: Record<string, unknown>;
      tEndS?: number;
      stepSizeS?: number;
      integrator?: 'rk4' | 'bdf1';
      probeVariables?: string[];
    }
  | {
      kind: 'multiScaleHandoff';
      fromLevel: 'system' | 'pcb' | 'package' | 'die' | 'device';
      toLevel: 'system' | 'pcb' | 'package' | 'die' | 'device';
      canonicalNet: string;
      mappedPorts: string[];
      vUpperV: number;
      zPkgOhm?: number;
      tUpperC?: number;
      rThIntCPerW?: number;
      transistorWUm?: number;
      transistorLUm?: number;
      deviceCount?: number;
      vthV?: number;
      kNAPerV2?: number;
      tArrDiePs?: number;
      tIoPs?: number;
      tFlightTracePs?: number;
      boundaryRevision?: number;
      expectedRevision?: number;
    }
  | {
      kind: 'logicHazardSynth';
      hazardSim?: Record<string, unknown>;
      qmMinimize?: Record<string, unknown>;
      fsmSynth?: Record<string, unknown>;
    }
  | {
      kind: 'verilogACompile';
      source: string;
      params?: Record<string, number>;
      tempK?: number;
      vStart?: number;
      vStop?: number;
      points?: number;
      fixedPortVoltages?: number[];
      acFreqHz?: number;
    }
  | {
      kind: 'signoffDossierGenerate';
      dossier?: Record<string, unknown>;
      projectId?: string;
      labScope?: string;
      commitSha?: string;
    };

export interface SensorEvalResultData {
  id: string;
  name: string;
  category: string;
  interface: string;
  pins: string[];
  analogV: number | null;
  analogAuxV: number | null;
  adc12bit: number | null;
  adc24bit: number | null;
  digitalHigh: boolean | null;
  quadratureAb: [number, number] | null;
  echoUs: number | null;
  protocolBytes: number[];
  readoutSummary: string;
  safetyWarnings: string[];
  citation: string;
}

export interface McuElectricalFault {
  kind: string;
  pinLabel: string;
  appliedV: number;
  maxSafeV: number;
  message: string;
}

export interface McuBusTraceEvent {
  t: number;
  channel: string;
  value: number;
  edge: string;
}

export interface McuRunReportData {
  stepsExecuted: number;
  totalCycles: number;
  clockHz: number;
  registers: number[];
  serialMonitor: string;
  adcCodes: number[];
  pwmChannels: Array<{
    channel: number;
    periodCycles: number;
    dutyCycles: number;
    dutyRatio: number;
    frequencyHz: number;
  }>;
  gpioOutMask: number;
  gpioInMask: number;
  timerEchoUs: number;
  onewireLastRx: number;
  i2cLastRx: number;
  spiLastRx: number;
  faults: McuElectricalFault[];
  traceEvents: McuBusTraceEvent[];
}

export interface RankedFailureAttribution {
  rank: number;
  domain: string;
  label: string;
  componentId: string;
  nodeId: string;
  failingTrials: number;
  failureRate: number;
  worstCorner: string;
  maxMarginShortfall: number;
  unit: string;
  citation: string;
}

export interface PhysicsBuildSuccessReportData {
  labScope: 'logic' | 'silicon' | 'chips_soc' | 'pcb' | 'quantum' | 'full_system';
  validationTier: 'MODEL_PREDICTED_PRE_HARDWARE' | 'HARDWARE_CALIBRATED' | 'PHYSICALLY_QUALIFIED';
  predictedBuildSuccessPct: number;
  wilson95LowerPct: number;
  wilson95UpperPct: number;
  wilson95HalfWidthPct: number;
  passedTrials: number;
  failedTrials: number;
  totalTrials: number;
  dominantFailureModes: RankedFailureAttribution[];
  unmodeledRiskDisclosures: string[];
}

export interface YieldReportData {
  format: 'invention-lab/yield-report/1';
  conditionalSimulatedYield: {
    status: 'CALIBRATED' | 'UNKNOWN';
    buildSuccessPct: number | null;
    wilson95LowerPct: number | null;
    wilson95UpperPct: number | null;
    passedTrials: number;
    failedTrials: number;
    totalTrials: number;
    unknownReason: string | null;
    uncalibratedComponents: string[];
    testedEnvelope: {
      pdk: string;
      corners: string[];
      tempMinC: number;
      tempMaxC: number;
      vddNominalV: number;
      supplyRipplePct: number;
      seed: number;
    };
  };
  physicsBuildSuccess?: PhysicsBuildSuccessReportData;
  rankedFailures: RankedFailureAttribution[];
  domainFailureCounts: Record<string, number>;
  physicalHardwareQualification: {
    status: 'UNQUALIFIED_NO_GO' | 'AUTHENTICATED_PHYSICAL_PASS';
    note: string;
    authenticatedMeasurementSha256: string | null;
  };
}

export interface MonteCarloMetricSummary {
  min: number;
  p05: number;
  p50: number;
  p95: number;
  max: number;
  mean: number;
  stdDev: number;
}

export interface MonteCarloHistogramBin {
  lo: number;
  hi: number;
  passCount: number;
  failCount: number;
}

export interface MonteCarloSweepData {
  pdk: string;
  seed: number;
  totalTrials: number;
  startTrial: number;
  endTrial: number;
  completedTrials: number;
  cancelled: boolean;
  workersUsed: number;
  passed: number;
  failed: number;
  survivalRate: number;
  failures: {
    soaOverstress: number;
    delayViolation: number;
    powerViolation: number;
    envelopeViolation: number;
  };
  delayPs: MonteCarloMetricSummary;
  powerUw: MonteCarloMetricSummary;
  delayHistogram: MonteCarloHistogramBin[];
  citation: string;
  digestSha256: string;
  delaySamples?: number[];
  powerSamples?: number[];
  passFlags?: boolean[];
}

export interface CornerEvalData {
  device: string;
  pdk: string;
  deviceLabel: string;
  corner: 'TT' | 'SS' | 'FF';
  tempC: number;
  vgsV: number;
  vdsV: number;
  wUm: number;
  lUm: number;
  idA: number;
  idUa: number;
  gmS: number;
  gmUs: number;
  gdsS: number;
  cgsF: number;
  cgdF: number;
  region: string;
  soa: {
    status: string;
    vgsV: number;
    ceilingV: number;
    marginV: number;
    violated: boolean;
    warn: boolean;
  } | null;
  perturbation: { deltaVthV: number; mobilityMult: number; toxMult: number };
  seed: number | null;
  passiveMultiplier: number;
  supplyMultiplier: number;
  citation: string;
  envelope: {
    tnomC: number;
    tempMinC: number;
    tempMaxC: number;
    voltageMinV: number;
    voltageMaxV: number;
  };
}

export type CoInventorDomain = 'quantum' | 'silicon' | 'soc';

export interface CoInventorTracePoint {
  phase: 'baseline' | 'spsa' | 'nelder-mead';
  step: number;
  objective: number;
  fidelity: number;
}

export interface CoInventorResult {
  domain: CoInventorDomain;
  seed: number;
  objectiveLabel: string;
  objectiveUnits: string;
  paramNames: string[];
  paramUnits: string[];
  bounds: Array<[number, number]>;
  initialParams: number[];
  optimizedParams: number[];
  optimizedParamsNamed: Record<string, number>;
  initialObjective: number;
  optimizedObjective: number;
  initialFidelity: number;
  optimizedFidelity: number;
  totalEvaluations: number;
  spsaIterations: number;
  nmIterations: number;
  evalBudget: number;
  trace: CoInventorTracePoint[];
  citation: string;
  bundle: Record<string, unknown>;
}

export type ExecutionProfile = 'browser_interactive' | 'native_desktop' | 'native_signoff';

export interface LiveRequest {
  version: typeof KERNEL_PROTOCOL_VERSION;
  requestId: string;
  workspaceId: string;
  executionProfile?: ExecutionProfile;
  payload: LivePayload;
}

export interface LiveResponse {
  version: string;
  requestId: string;
  workspaceId: string;
  backend: string;
  admitted: boolean;
  reason: string | null;
  referenceVerified: boolean;
  provenance: { badge: string; solver: string };
  frame: SolverFrame | null;
  data: Record<string, unknown> | null;
}

export interface KernelStatus {
  backend: KernelBackendKind;
  state: 'starting' | 'ready' | 'refused' | 'error';
  label: string;
  referenceVerified: boolean;
  lastRequestId: string | null;
  lastWorkspaceId: string | null;
  lastRefusalReason: string | null;
  lastFrame: SolverFrame | null;
  lastResponse: LiveResponse | null;
  error: string | null;
}

export interface ArduinoCompileResult {
  available: boolean;
  ok: boolean;
  toolchain: string;
  intelHex: string | null;
  reason: string | null;
  diagnostics: string[];
}
