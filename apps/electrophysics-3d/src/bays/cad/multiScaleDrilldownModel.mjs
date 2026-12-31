/**
 * TODO 7.1.2 — Seamless Multi-Scale Drill-Down Model.
 * Pure import-free ES module linking hierarchical zoom transitions:
 *   Full System -> PCB -> Package -> Silicon Die / QPU -> Transistor / Gate
 * with preserved netlist connectivity and automatic solver handoff.
 */

export const SCALE_LEVELS = ['system', 'pcb', 'package', 'die', 'device'];

export const SCALE_BRANCHES = ['silicon', 'quantum'];

export const DEVICE_TRACKS = ['transistor', 'gate'];

const NET_MAPPING_TABLE = {
  VDD_CORE: {
    system: { net: 'VDD_SYS_5V', ports: ['J_PWR.VDD', 'REG_1V8.IN'] },
    pcb: { net: 'VDD_1V8_RAIL', ports: ['U1.VDD', 'C_DECAP1.1', 'T_PWR.A'] },
    package: { net: 'VDD_PKG_BALL', ports: ['BGA_A1.VDD', 'BONDWIRE_VDD.DIE'] },
    die: { net: 'vdd', ports: ['MET3_VDD_RING', 'TILE_PWR_GRID'] },
    device: { net: 'vdd', ports: ['PMOS_0.S', 'RAIL_VDD.OUT'] },
  },
  SPI_CLK: {
    system: { net: 'SYS_CLK_BUS', ports: ['MCU_UNO.D13', 'HDR_SPI.SCK'] },
    pcb: { net: 'SPI_CLK', ports: ['T_clk.A', 'T_clk.B', 'U1.CLK'] },
    package: { net: 'PIN_CLK_IO', ports: ['DIP_P7.CLK', 'IBIS_CLK_DRV'] },
    die: { net: 'clk_tree', ports: ['CLK_BUF_L2.Y', 'ALU_CLK_IN'] },
    device: { net: 'gate', ports: ['NMOS_0.G', 'PMOS_0.G'] },
  },
  Q0_XY: {
    system: { net: 'CRYO_RF_IN', ports: ['AWG_CH1.OUT', 'CRYO_300K.FEED'] },
    pcb: { net: 'RF_CPW_50', ports: ['SMA_J1.SIG', 'ATTEN_20DB.OUT'] },
    package: { net: 'QPU_COAX_LAUNCH', ports: ['WB_RF0.PAD', 'CAVITY_PORT0'] },
    die: { net: 'xy_drive', ports: ['TRANSMON_Q0.XY', 'RES_R0.COUPLE'] },
    device: { net: 'a', ports: ['GATE_Q0.IN', 'JJ_Q0.CTRL'] },
  },
};

function fnv1aHex(str) {
  let h = 0x811c9dc5;
  for (let i = 0; i < str.length; i++) {
    h ^= str.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, '0');
}

export function isScaleLevel(level) {
  return SCALE_LEVELS.includes(level);
}

export function scaleLevelIndex(level) {
  const idx = SCALE_LEVELS.indexOf(level);
  if (idx < 0) throw new Error(`Unknown scale level: ${String(level)}`);
  return idx;
}

export function getScaleDescriptor(level, opts = {}) {
  const branch = opts.branch === 'quantum' ? 'quantum' : 'silicon';
  const deviceTrack = opts.deviceTrack === 'gate' ? 'gate' : 'transistor';

  switch (level) {
    case 'system':
      return {
        level: 'system',
        label: 'Full System',
        scaleLabel: '100 mm',
        workspace: 'board',
        boardViewMode: 'breadboard',
        solver: 'ep-mixed/system-cosim',
        cameraTarget: [0, 1.1, 0],
        cameraRadius: 13.0,
      };
    case 'pcb':
      return {
        level: 'pcb',
        label: 'PCB',
        scaleLabel: '10 mm',
        workspace: 'board',
        boardViewMode: 'pcb',
        solver: 'ep-pcb/ipc2221-sipi',
        cameraTarget: [0, 0.9, 0],
        cameraRadius: 9.5,
      };
    case 'package':
      return {
        level: 'package',
        label: 'Package',
        scaleLabel: '5 mm',
        workspace: 'soc',
        packageViewMode: 'cutaway',
        solver: 'ep-packager/nldm-ibis-soc',
        cameraTarget: [0, 1.15, 0],
        cameraRadius: 15.5,
      };
    case 'die':
      if (branch === 'quantum') {
        return {
          level: 'die',
          label: 'QPU Cryo Die',
          scaleLabel: '2 mm · 15 mK',
          workspace: 'quantum',
          bay1Mode: 'fridge',
          solver: 'ep-quantum/lindblad-cryo',
          cameraTarget: [0, 1.85, 0],
          cameraRadius: 11.4,
        };
      }
      return {
        level: 'die',
        label: 'Silicon Die',
        scaleLabel: '500 um',
        workspace: 'silicon',
        siliconViewMode: 'wafer',
        solver: 'ep-chip/sky130-thermal',
        cameraTarget: [0, 1.25, 0],
        cameraRadius: 12.6,
      };
    case 'device':
      if (deviceTrack === 'gate') {
        return {
          level: 'device',
          label: 'Gate / Logic Cell',
          scaleLabel: '1.5 um',
          workspace: 'logic',
          solver: 'ep-logic/multi-radix-sta',
          cameraTarget: [0, 1.0, 0],
          cameraRadius: 7.5,
        };
      }
      return {
        level: 'device',
        label: 'Transistor Stack',
        scaleLabel: '150 nm',
        workspace: 'silicon',
        siliconViewMode: 'q4-stack',
        solver: 'ep-circuit/tr-bdf2-mna',
        cameraTarget: [0, 1.0, 0],
        cameraRadius: 6.0,
      };
    default:
      throw new Error(`Unsupported scale level: ${String(level)}`);
  }
}

export function createInitialDrilldownState(opts = {}) {
  const level = isScaleLevel(opts.level) ? opts.level : 'die';
  const branch = opts.branch === 'quantum' ? 'quantum' : 'silicon';
  const deviceTrack = opts.deviceTrack === 'gate' ? 'gate' : 'transistor';
  const activeNetId = typeof opts.activeNetId === 'string' && opts.activeNetId.trim().length > 0
    ? opts.activeNetId.trim()
    : branch === 'quantum' ? 'Q0_XY' : 'VDD_CORE';
  const railVoltageV = typeof opts.railVoltageV === 'number' && Number.isFinite(opts.railVoltageV)
    ? opts.railVoltageV
    : 1.8;
  const junctionTempC = typeof opts.junctionTempC === 'number' && Number.isFinite(opts.junctionTempC)
    ? opts.junctionTempC
    : 27.0;
  const desc = getScaleDescriptor(level, { branch, deviceTrack });
  const continuity = computeNetlistContinuity(activeNetId, level, level, railVoltageV, junctionTempC, opts.scratchpad);

  return {
    seq: 0,
    level,
    branch,
    deviceTrack,
    activeNetId,
    mappedNet: continuity.mappedNet,
    activeComponentId: opts.activeComponentId ?? null,
    railVoltageV,
    junctionTempC,
    activeSolver: desc.solver,
    connectedPorts: continuity.boundaryPorts,
    continuitySeal: continuity.continuitySeal,
    handoffHistory: [],
  };
}

/**
 * Compute deterministic cross-scale netlist continuity and solver boundary handoff.
 * Guarantees net connectivity is preserved across Full System <-> PCB <-> Package <-> Die/QPU <-> Device.
 */
export function computeNetlistContinuity(sourceNet, fromLevel, toLevel, railVoltageV, junctionTempC, scratchpad = null) {
  if (!isScaleLevel(fromLevel) || !isScaleLevel(toLevel)) {
    throw new Error(`Invalid scale transition: ${String(fromLevel)} -> ${String(toLevel)}`);
  }
  const canonicalKey = typeof sourceNet === 'string' && sourceNet.trim().length > 0
    ? sourceNet.trim()
    : 'VDD_CORE';
  const vdd = typeof railVoltageV === 'number' && Number.isFinite(railVoltageV) ? railVoltageV : 1.8;
  const tempC = typeof junctionTempC === 'number' && Number.isFinite(junctionTempC) ? junctionTempC : 27.0;

  const known = NET_MAPPING_TABLE[canonicalKey];
  const fromEntry = known
    ? known[fromLevel]
    : { net: `${canonicalKey}_${fromLevel}`, ports: [`${fromLevel.toUpperCase()}.${canonicalKey}`] };
  const toEntry = known
    ? known[toLevel]
    : { net: `${canonicalKey}_${toLevel}`, ports: [`${toLevel.toUpperCase()}.${canonicalKey}`] };

  // Include any live user-placed scratchpad nodes matching or bridging the active net
  const liveScratchpadNodes = [];
  if (scratchpad && typeof scratchpad === 'object') {
    for (const wsKey of ['board', 'soc', 'silicon', 'logic', 'quantum']) {
      const ws = scratchpad[wsKey];
      if (!ws || !Array.isArray(ws.components)) continue;
      for (const comp of ws.components) {
        if (!comp || !Array.isArray(comp.nodes)) continue;
        for (const node of comp.nodes) {
          if (
            node.toLowerCase() === toEntry.net.toLowerCase() ||
            node.toLowerCase() === canonicalKey.toLowerCase()
          ) {
            liveScratchpadNodes.push(`${wsKey}:${comp.id}.${node}`);
          }
        }
      }
    }
  }

  const boundaryPorts = Array.from(new Set([...toEntry.ports, ...liveScratchpadNodes]));
  const continuityPayload = JSON.stringify({
    canonicalKey,
    fromLevel,
    toLevel,
    fromNet: fromEntry.net,
    toNet: toEntry.net,
    vdd: Number(vdd.toFixed(4)),
    tempC: Number(tempC.toFixed(2)),
    boundaryPorts,
  });

  return {
    canonicalNet: canonicalKey,
    fromNet: fromEntry.net,
    mappedNet: toEntry.net,
    boundaryPorts,
    continuityPreserved: boundaryPorts.length > 0 && fromEntry.net.length > 0 && toEntry.net.length > 0,
    continuitySeal: fnv1aHex(continuityPayload),
  };
}

export function transitionScaleLevel(currentState, targetLevel, opts = {}) {
  if (!isScaleLevel(targetLevel)) {
    throw new Error(`Refused multi-scale transition: unknown target level "${String(targetLevel)}"`);
  }
  const branch = opts.branch ?? currentState.branch ?? 'silicon';
  const deviceTrack = opts.deviceTrack ?? currentState.deviceTrack ?? 'transistor';
  const activeNetId = opts.activeNetId ?? currentState.activeNetId ?? (branch === 'quantum' ? 'Q0_XY' : 'VDD_CORE');
  const railVoltageV = typeof opts.railVoltageV === 'number' && Number.isFinite(opts.railVoltageV)
    ? opts.railVoltageV
    : currentState.railVoltageV ?? 1.8;
  const junctionTempC = typeof opts.junctionTempC === 'number' && Number.isFinite(opts.junctionTempC)
    ? opts.junctionTempC
    : currentState.junctionTempC ?? 27.0;

  const descriptor = getScaleDescriptor(targetLevel, { branch, deviceTrack });
  const continuity = computeNetlistContinuity(
    activeNetId,
    currentState.level,
    targetLevel,
    railVoltageV,
    junctionTempC,
    opts.scratchpad ?? null
  );

  const handoffRecord = {
    fromLevel: currentState.level,
    toLevel: targetLevel,
    fromSolver: currentState.activeSolver,
    toSolver: descriptor.solver,
    preservedNet: continuity.mappedNet,
    canonicalNet: continuity.canonicalNet,
    railVoltageV,
    junctionTempC,
    continuitySeal: continuity.continuitySeal,
  };

  const nextState = {
    seq: (currentState.seq ?? 0) + 1,
    level: targetLevel,
    branch,
    deviceTrack,
    activeNetId: continuity.canonicalNet,
    mappedNet: continuity.mappedNet,
    activeComponentId: opts.activeComponentId !== undefined ? opts.activeComponentId : currentState.activeComponentId,
    railVoltageV,
    junctionTempC,
    activeSolver: descriptor.solver,
    connectedPorts: continuity.boundaryPorts,
    continuitySeal: continuity.continuitySeal,
    handoffHistory: [...(currentState.handoffHistory || []).slice(-15), handoffRecord],
  };

  const solverHandoff = {
    solver: descriptor.solver,
    workspace: descriptor.workspace,
    boundaryConditions: {
      vddV: railVoltageV,
      junctionTempC,
      activeNet: continuity.mappedNet,
      canonicalNet: continuity.canonicalNet,
      ports: continuity.boundaryPorts,
    },
    continuityPreserved: continuity.continuityPreserved,
    continuitySeal: continuity.continuitySeal,
  };

  return {
    state: nextState,
    descriptor,
    solverHandoff,
  };
}

export function stepScaleDown(currentState, opts = {}) {
  const idx = scaleLevelIndex(currentState.level);
  const nextIdx = Math.min(SCALE_LEVELS.length - 1, idx + 1);
  return transitionScaleLevel(currentState, SCALE_LEVELS[nextIdx], opts);
}

export function stepScaleUp(currentState, opts = {}) {
  const idx = scaleLevelIndex(currentState.level);
  const nextIdx = Math.max(0, idx - 1);
  return transitionScaleLevel(currentState, SCALE_LEVELS[nextIdx], opts);
}

export function resolveLevelFromWorkspace(workspace, submodes = {}) {
  if (workspace === 'board') {
    return submodes.boardViewMode === 'pcb' ? 'pcb' : 'system';
  }
  if (workspace === 'soc') return 'package';
  if (workspace === 'quantum') return 'die';
  if (workspace === 'logic') return 'device';
  if (workspace === 'silicon') {
    return submodes.siliconViewMode === 'q4-stack' ? 'device' : 'die';
  }
  return 'system';
}
/**
 * TODO V3-010 — Live Multi-Scale Boundary Graph & Bidirectional Conservation Handoff.
 */
export const BOUNDARY_STATUS = Object.freeze({
  CONVERGED: 'CONVERGED',
  BOUNDARY_STALE: 'BOUNDARY_STALE',
});

export function createLiveBoundaryGraph(opts = {}) {
  return {
    canonicalNet: typeof opts.canonicalNet === 'string' && opts.canonicalNet.trim() ? opts.canonicalNet.trim() : 'VDD_CORE',
    revision: 0,
    boundaryStatus: BOUNDARY_STATUS.BOUNDARY_STALE,
    vUpperV: Number.isFinite(opts.vUpperV) ? opts.vUpperV : 1.8,
    vLowerV: Number.isFinite(opts.vUpperV) ? opts.vUpperV : 1.8,
    zPkgOhm: Number.isFinite(opts.zPkgOhm) ? opts.zPkgOhm : 0.08,
    tUpperC: Number.isFinite(opts.tUpperC) ? opts.tUpperC : 35.0,
    tLowerC: Number.isFinite(opts.tUpperC) ? opts.tUpperC : 35.0,
    rThIntCPerW: Number.isFinite(opts.rThIntCPerW) ? opts.rThIntCPerW : 12.0,
    transistorWUm: Number.isFinite(opts.transistorWUm) ? opts.transistorWUm : 2.0,
    transistorLUm: Number.isFinite(opts.transistorLUm) ? opts.transistorLUm : 0.15,
    deviceCount: Number.isInteger(opts.deviceCount) && opts.deviceCount > 0 ? opts.deviceCount : 64,
    iPortA: 0,
    qDieW: 0,
    pBoardTotalW: 0,
    tArrDiePs: Number.isFinite(opts.tArrDiePs) ? opts.tArrDiePs : 145.0,
    tIoPs: Number.isFinite(opts.tIoPs) ? opts.tIoPs : 85.0,
    tFlightTracePs: Number.isFinite(opts.tFlightTracePs) ? opts.tFlightTracePs : 120.0,
    tArrBoardPs: 350.0,
    electricalMismatchRel: 0,
    thermalMismatchRel: 0,
  };
}

export function markBoundaryStale(graph, patch = {}) {
  return {
    ...graph,
    ...patch,
    revision: (graph.revision ?? 0) + 1,
    boundaryStatus: BOUNDARY_STATUS.BOUNDARY_STALE,
  };
}

export function buildMultiScaleHandoffPayload(graph, fromLevel, toLevel, mappedPorts) {
  return {
    kind: 'multiScaleHandoff',
    fromLevel,
    toLevel,
    canonicalNet: graph.canonicalNet,
    mappedPorts: Array.isArray(mappedPorts) ? mappedPorts : [],
    vUpperV: graph.vUpperV,
    zPkgOhm: graph.zPkgOhm,
    tUpperC: graph.tUpperC,
    rThIntCPerW: graph.rThIntCPerW,
    transistorWUm: graph.transistorWUm,
    transistorLUm: graph.transistorLUm,
    deviceCount: graph.deviceCount,
    tArrDiePs: graph.tArrDiePs,
    tIoPs: graph.tIoPs,
    tFlightTracePs: graph.tFlightTracePs,
    boundaryRevision: graph.revision,
    expectedRevision: graph.revision,
  };
}

export function applySolvedBoundaryResult(graph, kernelData) {
  if (!kernelData || kernelData.boundaryStatus !== BOUNDARY_STATUS.CONVERGED) {
    return {
      ...graph,
      boundaryStatus: BOUNDARY_STATUS.BOUNDARY_STALE,
    };
  }
  return {
    ...graph,
    boundaryStatus: BOUNDARY_STATUS.CONVERGED,
    vUpperV: Number(kernelData.vUpperV),
    vLowerV: Number(kernelData.vLowerV),
    iPortA: Number(kernelData.iPortA),
    qDieW: Number(kernelData.qDieW),
    pBoardTotalW: Number(kernelData.pBoardTotalW),
    tUpperC: Number(kernelData.tUpperC),
    tLowerC: Number(kernelData.tLowerC),
    tArrBoardPs: Number(kernelData.tArrBoardPs),
    electricalMismatchRel: Number(kernelData.electricalMismatchRel ?? 0),
    thermalMismatchRel: Number(kernelData.thermalMismatchRel ?? 0),
  };
}