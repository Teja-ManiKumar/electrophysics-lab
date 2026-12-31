import React, { useEffect, useRef, useState } from 'react';
import { worldRef } from '../../worldRef.js';
import { kernelClient } from '../../desktop/kernelClient.js';
import { physicsClient } from '../../physics/physicsClient.js';
import { store, flashToast } from '../../state/store.js';
import { SiliconTapeoutPanel } from './SiliconTapeoutPanel.js';
import { CustomArchAndLayoutPanel } from './CustomArchAndLayoutPanel.js';
import { V3SocEnginesPanel } from './V3SocEnginesPanel.js';
import * as chipEngine from '@chip/index.mjs';

type StudioTab = 'cpu' | 'gpu' | 'tpu' | 'noc' | 'tapeout' | 'custom_isa' | 'freeform_layout' | 'v3_engines';

const panelBox: React.CSSProperties = {
  background: 'var(--ep-bg-elevated)',
  border: '1px solid var(--ep-border-hairline)',
  borderRadius: 'var(--ep-radius-md)',
  padding: 10,
  marginBottom: 12,
  fontFamily: 'var(--ep-font-sans)',
};

const labelStyle: React.CSSProperties = {
  color: 'var(--ep-text-secondary)',
  fontSize: 10,
  fontWeight: 600,
  letterSpacing: '0.06em',
  marginBottom: 6,
  fontFamily: 'var(--ep-font-sans)',
};

const smallBtn = (active: boolean, _color = '#38bdf8'): React.CSSProperties => ({
  background: active ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-panel)',
  color: active ? '#e0f2fe' : 'var(--ep-text-secondary)',
  border: active ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
  borderRadius: 'var(--ep-radius-sm)',
  padding: '4px 8px',
  fontSize: 11,
  fontFamily: 'var(--ep-font-sans)',
  fontWeight: active ? 600 : 500,
  cursor: 'pointer',
});

const primaryCtaBtn: React.CSSProperties = {
  background: 'var(--ep-accent)',
  color: '#081018',
  border: '1px solid var(--ep-accent)',
  borderRadius: 'var(--ep-radius-sm)',
  padding: '4px 10px',
  fontSize: 11,
  fontFamily: 'var(--ep-font-sans)',
  fontWeight: 700,
  cursor: 'pointer',
};

const inputStyle: React.CSSProperties = {
  background: 'var(--ep-bg-input)',
  color: 'var(--ep-text-primary)',
  border: '1px solid var(--ep-border-strong)',
  borderRadius: 'var(--ep-radius-sm)',
  padding: '3px 6px',
  fontSize: 11,
  fontFamily: 'var(--ep-font-mono)',
  fontVariantNumeric: 'tabular-nums',
  width: 66,
};

function rv32ProgramWords(kind: 'asm' | 'cbinary'): number[] {
  const { asm } = chipEngine;
  if (kind === 'cbinary') {
    return [
      asm.opImm(0, 5, 0, 0),
      asm.opImm(0, 6, 0, 5),
      asm.opImm(0, 7, 0, 2),
      asm.R(1, 6, 7, 0, 7, 0x33),
      asm.R(0, 7, 5, 0, 5, 0x33),
      asm.opImm(0, 6, 6, -1),
      asm.B(-16, 0, 6, 1, 0x63),
      asm.S(512, 5, 0, 2, 0x23),
      asm.halt(),
    ];
  }
  return [
    asm.opImm(0, 5, 0, 0),
    asm.opImm(0, 6, 0, 10),
    asm.S(256, 5, 0, 2, 0x23),
    asm.I(256, 0, 2, 7, 0x03),
    asm.R(0, 6, 5, 0, 5, 0x33),
    asm.opImm(0, 6, 6, -1),
    asm.B(-16, 0, 6, 1, 0x63),
    asm.halt(),
  ];
}

export const ChipStudio = React.memo(function ChipStudio(): React.ReactElement {
  const savedChip = store.get().studioConfigs?.chip;
  const [tab, setTab] = useState<StudioTab>(savedChip?.tab ?? 'cpu');
  const [runCounter, setRunCounter] = useState(0);
  const [refusal, setRefusal] = useState<string | null>(null);

  // RV32IM CPU state
  const [cpuProg, setCpuProg] = useState<'asm' | 'cbinary'>(savedChip?.cpuProg ?? 'asm');
  const [cpuMaxCycles, setCpuMaxCycles] = useState(savedChip?.cpuMaxCycles ?? '128');
  const [cpuRun, setCpuRun] = useState<{
    runId: number;
    program: string;
    stepsExecuted: number;
    pc: number;
    cycles: number;
    regs: number[];
    solver: string;
  } | null>(null);

  // SIMT GPU state
  const [gpuLanes, setGpuLanes] = useState(savedChip?.gpuLanes ?? '64');
  const [gpuWarpWidth, setGpuWarpWidth] = useState(savedChip?.gpuWarpWidth ?? '32');
  const [gpuSeed, setGpuSeed] = useState(savedChip?.gpuSeed ?? '42');
  const [gpuDivMod, setGpuDivMod] = useState(savedChip?.gpuDivMod ?? '2');
  const [gpuRun, setGpuRun] = useState<{
    runId: number;
    lanes: number;
    warpWidth: number;
    seed: number;
    divergentMod: number;
    cycles: number;
    divergenceEvents: number;
    occupancy: number;
    switchingEvents: number;
    dynamicPowerW: number;
    sampleValues: number[];
  } | null>(null);

  // Systolic TPU state
  const [tpuMode, setTpuMode] = useState<'int8' | 'q4'>(savedChip?.tpuMode ?? 'int8');
  const [tpuM, setTpuM] = useState(savedChip?.tpuM ?? '16');
  const [tpuN, setTpuN] = useState(savedChip?.tpuN ?? '16');
  const [tpuK, setTpuK] = useState(savedChip?.tpuK ?? '16');
  const [tpuGridP, setTpuGridP] = useState(savedChip?.tpuGridP ?? '8');
  const [tpuRun, setTpuRun] = useState<{
    runId: number;
    mode: 'int8' | 'q4';
    m: number;
    n: number;
    k: number;
    cycles: number;
    computeCycles?: number;
    dequantCycles?: number;
    utilization: number;
    macOps: number;
    dynamicPowerW: number;
    checksum: number;
    sampleOutputs: number[];
    sampleDigits?: number[];
    sampleVoltagesV?: number[];
  } | null>(null);

  // NoC & DVFS state
  const [nocArch, setNocArch] = useState<'unified' | 'discrete'>(savedChip?.nocArch ?? 'unified');
  const [nocDim, setNocDim] = useState(savedChip?.nocDim ?? '32');
  const [dvfsTempC, setDvfsTempC] = useState(savedChip?.dvfsTempC ?? '65');
  const chipOpenedSeqRef = useRef<number>(store.get().projectStatus?.seq ?? 0);
  useEffect(() => {
    const nextCfg = { tab, cpuProg, cpuMaxCycles, gpuLanes, gpuWarpWidth, gpuSeed, gpuDivMod, tpuMode, tpuM, tpuN, tpuK, tpuGridP, nocArch, nocDim, dvfsTempC };
    const cur = store.get().studioConfigs ?? {};
    if (JSON.stringify(cur.chip) !== JSON.stringify(nextCfg)) {
      store.set({ studioConfigs: { ...cur, chip: nextCfg } });
    }
  }, [tab, cpuProg, cpuMaxCycles, gpuLanes, gpuWarpWidth, gpuSeed, gpuDivMod, tpuMode, tpuM, tpuN, tpuK, tpuGridP, nocArch, nocDim, dvfsTempC]);
  useEffect(() => store.subscribe(() => {
    const st = store.get();
    if (st.projectStatus?.kind === 'opened' && st.projectStatus.seq !== chipOpenedSeqRef.current) {
      chipOpenedSeqRef.current = st.projectStatus.seq;
      const cfg = st.studioConfigs?.chip;
      if (!cfg) return;
      setTab(cfg.tab);
      setCpuProg(cfg.cpuProg);
      setCpuMaxCycles(cfg.cpuMaxCycles);
      setGpuLanes(cfg.gpuLanes);
      setGpuWarpWidth(cfg.gpuWarpWidth);
      setGpuSeed(cfg.gpuSeed);
      setGpuDivMod(cfg.gpuDivMod);
      setTpuMode(cfg.tpuMode);
      setTpuM(cfg.tpuM);
      setTpuN(cfg.tpuN);
      setTpuK(cfg.tpuK);
      setTpuGridP(cfg.tpuGridP);
      setNocArch(cfg.nocArch);
      setNocDim(cfg.nocDim);
      setDvfsTempC(cfg.dvfsTempC);
    }
  }), []);
  const [nocRun, setNocRun] = useState<{
    runId: number;
    arch: 'unified' | 'discrete';
    unifiedInt8Cycles: number;
    discreteInt8Cycles: number;
    unifiedQ4Cycles: number;
    unifiedBandwidthGBps: number;
    discreteBandwidthGBps: number;
    cycleReductionPct: number;
    energyReductionPct: number;
    dvfsAction: string;
    freqBeforeMhz: number;
    freqAfterMhz: number;
    tJunctionC: number;
  } | null>(null);

  const selectTile = (id: 'cpu' | 'gpu' | 'tpu' | 'mem', label: string) => {
    worldRef.current?.bay3.setSelected({
      tileId: id,
      label,
      kind: 'chiplet',
      chipletId: id,
    });
  };

  const nextRunId = () => {
    const next = runCounter + 1;
    setRunCounter(next);
    return next;
  };

  const runCpuKernel = async () => {
    setRefusal(null);
    const maxCycles = Number(cpuMaxCycles);
    if (!Number.isInteger(maxCycles) || maxCycles < 1 || maxCycles > 1024) {
      setRefusal(`RV32IM cycle limit refused: "${cpuMaxCycles}" must be an integer in 1..=1024`);
      return;
    }
    const bay = worldRef.current?.bay3;
    bay?.resetRunTelemetry();
    const runner = bay?.ensureLiveRunner();
    runner?.loadProgram(cpuProg);

    const words = rv32ProgramWords(cpuProg);
    const res = await kernelClient.dispatch('soc', {
      kind: 'chipStep',
      programWords: words,
      maxCycles,
      m: 16,
      n: 16,
      k: 16,
      tileTempsC: [68],
    });
    if (!res.admitted || !res.data) {
      setRefusal(res.reason ?? 'RV32IM kernel execution refused');
      return;
    }
    const id = nextRunId();
    const regs = Array.isArray(res.data.regs) ? (res.data.regs as number[]) : [];
    setCpuRun({
      runId: id,
      program: cpuProg,
      stepsExecuted: Number(res.data.stepsExecuted ?? 0),
      pc: Number(res.data.pc ?? 0),
      cycles: Number(res.data.cycles ?? 0),
      regs,
      solver: res.provenance.solver,
    });
    selectTile('cpu', 'CPU Cluster (8× RV32IM)');
    bay?.setBusActivity([0.75, 0.1, 0.05, 0.15, 0.05]);
    flashToast(`RV32IM run #${id} verified via ${res.backend} (x5=${regs[5] ?? 0})`);
  };

  const runGpuKernel = async () => {
    setRefusal(null);
    const lanes = Number(gpuLanes);
    const warpWidth = Number(gpuWarpWidth);
    const seed = Number(gpuSeed);
    const divergentMod = Number(gpuDivMod);
    const bay = worldRef.current?.bay3;
    bay?.resetRunTelemetry();

    const res = await kernelClient.dispatch('soc', {
      kind: 'chipGpu',
      lanes: Number.isFinite(lanes) ? Math.trunc(lanes) : 0,
      warpWidth: Number.isFinite(warpWidth) ? Math.trunc(warpWidth) : 32,
      seed: Number.isFinite(seed) ? Math.max(0, Math.trunc(seed)) : 42,
      divergentMod: Number.isFinite(divergentMod) ? Math.max(0, Math.trunc(divergentMod)) : 0,
    });
    if (!res.admitted || !res.data) {
      setRefusal(res.reason ?? 'SIMT GPU kernel refused');
      return;
    }
    const id = nextRunId();
    const occupancy = Number(res.data.occupancy ?? 0);
    const warpCount = Math.max(1, Number(res.data.warpCount ?? 1));
    const divergenceEvents = Number(res.data.divergenceEvents ?? 0);
    const dynamicPowerW = Number(res.data.dynamicPowerW ?? 0);
    setGpuRun({
      runId: id,
      lanes: Number(res.data.lanes ?? lanes),
      warpWidth: Number(res.data.warpWidth ?? warpWidth),
      seed: Number(res.data.seed ?? seed),
      divergentMod: Number(res.data.divergentMod ?? divergentMod),
      cycles: Number(res.data.cycles ?? 0),
      divergenceEvents,
      occupancy,
      switchingEvents: Number(res.data.switchingEvents ?? 0),
      dynamicPowerW,
      sampleValues: Array.isArray(res.data.sampleValues) ? (res.data.sampleValues as number[]) : [],
    });
    selectTile('gpu', 'SIMT GPU (96 EUs)');
    bay?.setGpuOccupancy(occupancy, divergenceEvents / warpCount);
    const runner = bay?.ensureLiveRunner() as unknown as { gpuDispatch?: (n: number) => unknown[] } | undefined;
    if (runner?.gpuDispatch) {
      bay?.injectLiveEvents(runner.gpuDispatch(Math.min(8, warpCount)) as never[]);
    }
    bay?.setBusActivity([0.2, 0.1, 0.85, 0.15, 0.55]);
    if (Number.isFinite(dynamicPowerW)) physicsClient.setTilePower(Math.min(180, Math.max(0, dynamicPowerW)));
    flashToast(`SIMT GPU run #${id}: ${res.data.cycles} cycles, ${divergenceEvents} divergent warps`);
  };

  const runTpuKernel = async () => {
    setRefusal(null);
    const m = Number(tpuM);
    const n = Number(tpuN);
    const k = Number(tpuK);
    const gridP = Number(tpuGridP);
    const bay = worldRef.current?.bay3;
    bay?.resetRunTelemetry();

    const res = await kernelClient.dispatch('soc', {
      kind: 'chipTpu',
      mode: tpuMode,
      m: Number.isFinite(m) ? Math.trunc(m) : 0,
      n: Number.isFinite(n) ? Math.trunc(n) : 0,
      k: Number.isFinite(k) ? Math.trunc(k) : 0,
      gridP: Number.isFinite(gridP) ? Math.trunc(gridP) : 8,
    });
    if (!res.admitted || !res.data) {
      setRefusal(res.reason ?? 'Systolic TPU kernel refused');
      return;
    }
    const id = nextRunId();
    const activity = Array.isArray(res.data.tileActivity) ? (res.data.tileActivity as number[]) : [];
    const heatmap64 = Array.from({ length: 64 }, (_, i) => {
      if (activity.length === 0) return 0.5;
      return Math.max(0.05, Math.min(1, Number(activity[i % activity.length] ?? 0.5)));
    });
    const dynamicPowerW = Number(res.data.dynamicPowerW ?? 0);
    setTpuRun({
      runId: id,
      mode: tpuMode,
      m: Number(res.data.m ?? m),
      n: Number(res.data.n ?? n),
      k: Number(res.data.k ?? k),
      cycles: Number(res.data.cycles ?? 0),
      computeCycles: typeof res.data.computeCycles === 'number' ? res.data.computeCycles : undefined,
      dequantCycles: typeof res.data.dequantCycles === 'number' ? res.data.dequantCycles : undefined,
      utilization: Number(res.data.utilization ?? 0),
      macOps: Number(res.data.macOps ?? 0),
      dynamicPowerW,
      checksum: Number(res.data.checksum ?? 0),
      sampleOutputs: Array.isArray(res.data.sampleOutputs) ? (res.data.sampleOutputs as number[]) : [],
      sampleDigits: Array.isArray(res.data.sampleDigits) ? (res.data.sampleDigits as number[]) : undefined,
      sampleVoltagesV: Array.isArray(res.data.sampleVoltagesV) ? (res.data.sampleVoltagesV as number[]) : undefined,
    });
    selectTile('tpu', 'Systolic TPU (8×8 MAC)');
    bay?.setTpuTileActivity(heatmap64);
    const runner = bay?.ensureLiveRunner();
    if (runner) bay?.injectLiveEvents(runner.systolicDispatch(6));
    bay?.setBusActivity([0.35, 0.85, 0.25, 0.9, 0.5]);
    if (Number.isFinite(dynamicPowerW)) physicsClient.setTilePower(Math.min(180, Math.max(0, dynamicPowerW)));
    store.set({ soc: { ...store.get().soc, radix: tpuMode } });
    flashToast(`Systolic TPU (${tpuMode.toUpperCase()}) run #${id}: ${res.data.cycles} cycles`);
  };

  const runNocDvfs = async () => {
    setRefusal(null);
    const dim = Number(nocDim);
    const tempC = Number(dvfsTempC);
    if (!Number.isInteger(dim) || dim < 1 || dim > 1024) {
      setRefusal(`NoC workload dimension refused: "${nocDim}" must be an integer in 1..=1024`);
      return;
    }
    if (!Number.isFinite(tempC) || tempC < -40 || tempC > 400) {
      setRefusal(`DVFS junction temperature refused: "${dvfsTempC}" °C out of physical sensor range (-40..=400 °C)`);
      return;
    }
    const bay = worldRef.current?.bay3;
    bay?.resetRunTelemetry();

    const res = await kernelClient.dispatch('soc', {
      kind: 'chipStep',
      programWords: [],
      maxCycles: 4,
      m: dim,
      n: dim,
      k: dim,
      tileTempsC: [tempC, tempC * 0.9, tempC * 0.85, tempC * 0.8],
    });
    if (!res.admitted || !res.data) {
      setRefusal(res.reason ?? 'NoC / DVFS kernel step refused');
      return;
    }
    const id = nextRunId();
    const soc = (res.data.soc ?? {}) as Record<string, number>;
    const dvfs = (res.data.dvfs ?? {}) as Record<string, unknown>;
    const action = String(dvfs.action ?? res.data.dvfsAction ?? 'Hold');
    setNocRun({
      runId: id,
      arch: nocArch,
      unifiedInt8Cycles: Number(soc.unifiedInt8Cycles ?? 0),
      discreteInt8Cycles: Number(soc.discreteInt8Cycles ?? 0),
      unifiedQ4Cycles: Number(soc.unifiedQ4Cycles ?? 0),
      unifiedBandwidthGBps: Number(soc.unifiedBandwidthGBps ?? 0),
      discreteBandwidthGBps: Number(soc.discreteBandwidthGBps ?? 0),
      cycleReductionPct: Number(soc.cycleReductionPct ?? 0),
      energyReductionPct: Number(soc.energyReductionPct ?? 0),
      dvfsAction: action,
      freqBeforeMhz: Number(dvfs.freqBeforeMhz ?? 1800),
      freqAfterMhz: Number(dvfs.freqAfterMhz ?? 1800),
      tJunctionC: Number(dvfs.tJunctionC ?? tempC),
    });
    selectTile('mem', 'Unified Memory (LPDDR5 / HBM)');
    bay?.setTileTemps({ cpu: tempC, tpu: tempC * 0.95, gpu: tempC * 0.9, mem: tempC * 0.8 });
    bay?.setBusActivity(nocArch === 'unified' ? [0.85, 0.9, 0.8, 0.7, 0.65] : [0.45, 0.4, 0.35, 0.25, 0.2]);
    store.set({ soc: { ...store.get().soc, arch: nocArch } });
    flashToast(`NoC/DVFS run #${id}: ${action} @ ${tempC.toFixed(0)} °C`);
  };

  return (
    <div data-testid="chip-studio-panel" style={panelBox}>
      <div style={labelStyle}>SOC ARCHITECTURE STUDIO</div>
      <div className="ep-mono-num" style={{ color: 'var(--ep-text-secondary)', fontSize: 10.5, marginBottom: 8 }}>
        badge: SIMULATED_ARCHITECTURAL_MODEL · run #{runCounter}
      </div>

      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 4, marginBottom: 8 }}>
        <button data-testid="chip-tab-cpu" style={smallBtn(tab === 'cpu')} onClick={() => setTab('cpu')}>RV32IM CPU</button>
        <button data-testid="chip-tab-gpu" style={smallBtn(tab === 'gpu')} onClick={() => setTab('gpu')}>SIMT GPU</button>
        <button data-testid="chip-tab-tpu" style={smallBtn(tab === 'tpu')} onClick={() => setTab('tpu')}>Systolic TPU</button>
        <button data-testid="chip-tab-noc" style={smallBtn(tab === 'noc')} onClick={() => setTab('noc')}>NoC &amp; DVFS</button>
        <button data-testid="chip-tab-tapeout" style={smallBtn(tab === 'tapeout')} onClick={() => setTab('tapeout')}>SKY130A</button>
        <button data-testid="chip-tab-custom-isa" style={smallBtn(tab === 'custom_isa')} onClick={() => setTab('custom_isa')}>Custom ISA</button>
        <button data-testid="chip-tab-freeform-layout" style={smallBtn(tab === 'freeform_layout')} onClick={() => setTab('freeform_layout')}>Freeform SKY130A Layout</button>
        <button data-testid="chip-tab-v3-engines" style={smallBtn(tab === 'v3_engines')} onClick={() => setTab('v3_engines')}>V3 Accel &amp; Fabric</button>
      </div>

      {refusal && (
        <div
          data-testid="chip-refusal-banner"
          style={{
            background: 'var(--ep-err-soft)',
            border: '1px solid var(--ep-err-border)',
            borderRadius: 6,
            padding: '7px 9px',
            color: 'var(--ep-err)',
            fontSize: 11,
            fontFamily: 'var(--ep-font-mono)',
            fontVariantNumeric: 'tabular-nums',
            marginBottom: 8,
          }}
        >
          Refused: {refusal}
        </div>
      )}

      {tab === 'cpu' && (
        <div data-testid="chip-cpu-section">
          <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap', marginBottom: 6 }}>
            <select
              data-testid="chip-cpu-program"
              value={cpuProg}
              onChange={(e) => setCpuProg(e.target.value as 'asm' | 'cbinary')}
              style={{ ...inputStyle, width: 130 }}
            >
              <option value="asm">RV32IM Sum 1..10</option>
              <option value="cbinary">C-Binary MUL Loop</option>
            </select>
            <label style={{ color: '#b7c7d9', fontSize: 11 }}>
              Max cycles{' '}
              <input
                data-testid="chip-cpu-max-cycles"
                type="number"
                value={cpuMaxCycles}
                onChange={(e) => setCpuMaxCycles(e.target.value)}
                style={inputStyle}
              />
            </label>
            <button data-testid="chip-cpu-run-btn" style={primaryCtaBtn} onClick={() => void runCpuKernel()}>
              Run in ep-chip
            </button>
          </div>
          {cpuRun && (
            <div data-testid="chip-cpu-readout" className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 11, lineHeight: 1.65 }}>
              <div>run #{cpuRun.runId} · prog={cpuRun.program} · steps={cpuRun.stepsExecuted} · PC={cpuRun.pc} · cycles={cpuRun.cycles}</div>
              <div>
                x5={cpuRun.regs[5] ?? 0} · x6={cpuRun.regs[6] ?? 0} · x7={cpuRun.regs[7] ?? 0} · x0={cpuRun.regs[0] ?? 0}
              </div>
              <div style={{ color: '#9ab1c8', fontSize: 10 }}>
                regs[0..7]: [{cpuRun.regs.slice(0, 8).join(', ')}]
              </div>
            </div>
          )}
        </div>
      )}

      {tab === 'gpu' && (
        <div data-testid="chip-gpu-section">
          <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap', marginBottom: 6 }}>
            <label style={{ color: '#b7c7d9', fontSize: 11 }}>
              Lanes{' '}
              <input data-testid="chip-gpu-lanes" type="number" value={gpuLanes} onChange={(e) => setGpuLanes(e.target.value)} style={inputStyle} />
            </label>
            <label style={{ color: '#b7c7d9', fontSize: 11 }}>
              Warp{' '}
              <select data-testid="chip-gpu-warp-width" value={gpuWarpWidth} onChange={(e) => setGpuWarpWidth(e.target.value)} style={inputStyle}>
                <option value="16">16</option>
                <option value="32">32</option>
                <option value="64">64</option>
              </select>
            </label>
            <label style={{ color: '#b7c7d9', fontSize: 11 }}>
              Seed{' '}
              <input data-testid="chip-gpu-seed" type="number" value={gpuSeed} onChange={(e) => setGpuSeed(e.target.value)} style={inputStyle} />
            </label>
            <label style={{ color: '#b7c7d9', fontSize: 11 }}>
              DivMod{' '}
              <select data-testid="chip-gpu-div-mod" value={gpuDivMod} onChange={(e) => setGpuDivMod(e.target.value)} style={{ ...inputStyle, width: 108 }}>
                <option value="0">0 (Uniform)</option>
                <option value="2">2 (50% Div)</option>
                <option value="4">4 (25% Div)</option>
              </select>
            </label>
            <button data-testid="chip-gpu-run-btn" style={primaryCtaBtn} onClick={() => void runGpuKernel()}>
              Launch Warps
            </button>
          </div>
          {gpuRun && (
            <div data-testid="chip-gpu-readout" className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 11, lineHeight: 1.65 }}>
              <div>run #{gpuRun.runId} · lanes={gpuRun.lanes} · warp={gpuRun.warpWidth} · seed={gpuRun.seed}</div>
              <div>cycles={gpuRun.cycles} · divergenceEvents={gpuRun.divergenceEvents} · occupancy={gpuRun.occupancy.toFixed(3)}</div>
              <div>switchingEvents={gpuRun.switchingEvents} · P_dyn={gpuRun.dynamicPowerW.toFixed(4)} W</div>
              <div style={{ color: '#7d93ab', fontSize: 9 }}>Thermal solver fed unscaled P_dyn; 3D bus activity overlay is illustrative.</div>
              <div style={{ color: '#9ab1c8', fontSize: 10 }}>out[0..7]: [{gpuRun.sampleValues.join(', ')}]</div>
            </div>
          )}
        </div>
      )}

      {tab === 'tpu' && (
        <div data-testid="chip-tpu-section">
          <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap', marginBottom: 6 }}>
            <select data-testid="chip-tpu-mode" value={tpuMode} onChange={(e) => setTpuMode(e.target.value as 'int8' | 'q4')} style={{ ...inputStyle, width: 112 }}>
              <option value="int8">INT8 / QDQ</option>
              <option value="q4">Q4 Multi-Radix</option>
            </select>
            <label style={{ color: '#b7c7d9', fontSize: 11 }}>
              M <input data-testid="chip-tpu-m" type="number" value={tpuM} onChange={(e) => setTpuM(e.target.value)} style={{ ...inputStyle, width: 48 }} />
            </label>
            <label style={{ color: '#b7c7d9', fontSize: 11 }}>
              N <input data-testid="chip-tpu-n" type="number" value={tpuN} onChange={(e) => setTpuN(e.target.value)} style={{ ...inputStyle, width: 48 }} />
            </label>
            <label style={{ color: '#b7c7d9', fontSize: 11 }}>
              K <input data-testid="chip-tpu-k" type="number" value={tpuK} onChange={(e) => setTpuK(e.target.value)} style={{ ...inputStyle, width: 48 }} />
            </label>
            <select data-testid="chip-tpu-grid" value={tpuGridP} onChange={(e) => setTpuGridP(e.target.value)} style={{ ...inputStyle, width: 64 }}>
              <option value="4">P=4</option>
              <option value="8">P=8</option>
            </select>
            <button data-testid="chip-tpu-run-btn" style={primaryCtaBtn} onClick={() => void runTpuKernel()}>
              Run Systolic GEMM
            </button>
          </div>
          {tpuRun && (
            <div data-testid="chip-tpu-readout" className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 11, lineHeight: 1.65 }}>
              <div>run #{tpuRun.runId} · mode={tpuRun.mode.toUpperCase()} · {tpuRun.m}×{tpuRun.n}×{tpuRun.k}</div>
              <div>
                cycles={tpuRun.cycles}
                {tpuRun.mode === 'q4' ? ` (compute ${tpuRun.computeCycles} + dequant ${tpuRun.dequantCycles})` : ''} · util={tpuRun.utilization.toFixed(3)}
              </div>
              <div>macOps={tpuRun.macOps} · checksum={tpuRun.checksum} · P_dyn={tpuRun.dynamicPowerW.toFixed(3)} W</div>
              <div style={{ color: '#7d93ab', fontSize: 9 }}>Thermal solver fed unscaled P_dyn; 3D bus activity overlay is illustrative.</div>
              {tpuRun.mode === 'q4' && tpuRun.sampleDigits && (
                <div style={{ color: '#cbb4ff', fontSize: 10 }}>
                  Q4 digits[0..7]: [{tpuRun.sampleDigits.join(', ')}] · V[0..3]: [{(tpuRun.sampleVoltagesV ?? []).slice(0, 4).map((v) => v.toFixed(2)).join(', ')}] V
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {tab === 'noc' && (
        <div data-testid="chip-noc-section">
          <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap', marginBottom: 6 }}>
            <select data-testid="chip-noc-arch" value={nocArch} onChange={(e) => setNocArch(e.target.value as 'unified' | 'discrete')} style={{ ...inputStyle, width: 124 }}>
              <option value="unified">Unified Memory</option>
              <option value="discrete">Discrete PCIe</option>
            </select>
            <label style={{ color: '#b7c7d9', fontSize: 11 }}>
              Dim{' '}
              <input data-testid="chip-noc-dim" type="number" value={nocDim} onChange={(e) => setNocDim(e.target.value)} style={{ ...inputStyle, width: 54 }} />
            </label>
            <label style={{ color: '#b7c7d9', fontSize: 11 }}>
              T_j (°C){' '}
              <input data-testid="chip-dvfs-temp" type="number" value={dvfsTempC} onChange={(e) => setDvfsTempC(e.target.value)} style={{ ...inputStyle, width: 58 }} />
            </label>
            <button data-testid="chip-noc-run-btn" style={primaryCtaBtn} onClick={() => void runNocDvfs()}>
              Evaluate NoC + DVFS
            </button>
          </div>
          {nocRun && (
            <div data-testid="chip-noc-readout" className="ep-mono-num" style={{ color: 'var(--ep-text-primary)', fontSize: 11, lineHeight: 1.65 }}>
              <div>run #{nocRun.runId} · arch={nocRun.arch} · unified={nocRun.unifiedInt8Cycles} cyc vs discrete={nocRun.discreteInt8Cycles} cyc</div>
              <div>
                delta: -{nocRun.cycleReductionPct.toFixed(1)}% cycles · -{nocRun.energyReductionPct.toFixed(1)}% energy · BW={nocRun.arch === 'unified' ? nocRun.unifiedBandwidthGBps.toFixed(1) : nocRun.discreteBandwidthGBps.toFixed(1)} GB/s
              </div>
              <div style={{ color: nocRun.dvfsAction === 'Hold' ? '#8ef0b2' : '#ff9d7a' }}>
                DVFS: {nocRun.dvfsAction} · {nocRun.freqBeforeMhz.toFixed(0)} → {nocRun.freqAfterMhz.toFixed(0)} MHz @ T_j={nocRun.tJunctionC.toFixed(1)} °C
              </div>
            </div>
          )}
        </div>
      )}
      {tab === 'tapeout' && <SiliconTapeoutPanel />}
      {(tab === 'custom_isa' || tab === 'freeform_layout') && <CustomArchAndLayoutPanel mode={tab} />}
      {tab === 'v3_engines' && <V3SocEnginesPanel />}
    </div>
  );
});
