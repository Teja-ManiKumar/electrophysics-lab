import React, { useMemo, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { LiveResponse } from '../../desktop/contracts.js';
import {
  CUSTOM_ARCH_PRESETS,
  FREEFORM_LAYOUT_PRESETS,
  validateCustomArchDraft,
  validateFreeformLayoutDraft,
  type CustomArchDraft,
  type FreeformDeviceDraft,
  type FreeformLayoutDraft,
} from '../../bays/chip/customArchAndLayoutModel.mjs';

interface CustomArchReportData {
  isaName: string;
  wordBits: number;
  halted: boolean;
  haltReason: string;
  instructionsRetired: number;
  totalCycles: number;
  stallCycles: number;
  flushCycles: number;
  cpi: number;
  dynamicPowerMw: number;
  finalPc: number;
  registers: number[];
  nonZeroRam: Record<string, number>;
  assembled: Array<{ pc: number; wordHex: string; mnemonic: string; disasm: string }>;
  debugTrace: Array<{
    step: number;
    cycle: number;
    pc: number;
    disasm: string;
    stallCycles: number;
    flushCycles: number;
    writtenReg: number | null;
    writtenVal: number | null;
    breakpointHit: boolean;
  }>;
  floorplan: {
    dieAreaMm2: number;
    usedAreaMm2: number;
    utilizationPct: number;
    totalPowerMw: number;
    powerDensityMwPerMm2: number;
    clean: boolean;
    violations: string[];
  } | null;
}

interface FreeformLayoutReportData {
  cellName: string;
  deviceCount: number;
  rectCount: number;
  cellWidthNm: number;
  cellHeightNm: number;
  signoffPassed: boolean;
  drc: {
    clean: boolean;
    rectsChecked: number;
    violations: Array<{ rule: string; layer: string; detail: string }>;
  };
  lvs: {
    clean: boolean;
    schematicDevices: number;
    layoutDevices: number;
    matchedDevices: number;
  };
  rcx: {
    totalCapacitanceFf?: number;
    nets?: Array<{ net: string; cTotalFf: number; rSeriesOhm: number }>;
  };
  gdsByteLen: number;
  gdsSha256: string;
  extractedSpice: string;
  rects: Array<{ layer: string; rect: { x0: number; y0: number; x1: number; y1: number } }>;
  labels: Array<{ layer: string; x_nm?: number; y_nm?: number; xNm?: number; yNm?: number; text: string }>;
}

const inputStyle: React.CSSProperties = {
  background: '#0c1118',
  color: '#dce8f5',
  border: '1px solid #2b3a4d',
  borderRadius: 4,
  padding: '3px 6px',
  fontSize: 11,
  fontFamily: 'monospace',
};

const btnStyle: React.CSSProperties = {
  background: '#172334',
  color: '#dce8f5',
  border: '1px solid #355070',
  borderRadius: 4,
  padding: '4px 8px',
  fontSize: 11,
  cursor: 'pointer',
};

const runBtnStyle: React.CSSProperties = {
  ...btnStyle,
  background: '#1b4965',
  borderColor: '#62b6cb',
  fontWeight: 600,
};

const LAYER_COLORS: Record<string, string> = {
  NWELL: 'rgba(56, 189, 248, 0.16)',
  DIFF: 'rgba(74, 222, 128, 0.55)',
  NSDM: 'rgba(134, 239, 172, 0.14)',
  PSDM: 'rgba(251, 146, 60, 0.14)',
  POLY: 'rgba(248, 113, 113, 0.78)',
  LICON: '#f8fafc',
  LI1: 'rgba(192, 132, 252, 0.60)',
  MCON: '#fde047',
  MET1: 'rgba(96, 165, 250, 0.65)',
  VIA1: '#facc15',
  MET2: 'rgba(244, 114, 182, 0.68)',
};

function cloneObj<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T;
}

export function CustomArchAndLayoutPanel({
  mode,
}: {
  mode: 'custom_isa' | 'freeform_layout';
}): React.ReactElement {
  // --- Custom ISA / Datapath / Blank Chip state ---
  const [archPresetId, setArchPresetId] = useState<string>('ep_risc16_sum');
  const [archDraft, setArchDraft] = useState<CustomArchDraft>(() =>
    cloneObj(CUSTOM_ARCH_PRESETS.ep_risc16_sum.request),
  );
  const [bpText, setBpText] = useState<string>('');
  const [archBusy, setArchBusy] = useState(false);
  const [archErr, setArchErr] = useState<string | null>(null);
  const [archResp, setArchResp] = useState<LiveResponse | null>(null);

  // --- Freeform Transistor-to-Layout SKY130A state ---
  const [layoutPresetId, setLayoutPresetId] = useState<string>('cmos_nand2_freeform');
  const [layoutDraft, setLayoutDraft] = useState<FreeformLayoutDraft>(() =>
    cloneObj(FREEFORM_LAYOUT_PRESETS.cmos_nand2_freeform.request),
  );
  const [injectDefect, setInjectDefect] = useState<boolean>(false);
  const [draggingBlockId, setDraggingBlockId] = useState<string | null>(null);
  const [selectedRectIdx, setSelectedRectIdx] = useState<number | null>(null);
  const [layoutBusy, setLayoutBusy] = useState(false);
  const [layoutErr, setLayoutErr] = useState<string | null>(null);
  const [layoutResp, setLayoutResp] = useState<LiveResponse | null>(null);

  const archReport = useMemo<CustomArchReportData | null>(() => {
    if (!archResp?.admitted || !archResp.data) return null;
    return archResp.data as unknown as CustomArchReportData;
  }, [archResp]);

  const layoutReport = useMemo<FreeformLayoutReportData | null>(() => {
    if (!layoutResp?.admitted || !layoutResp.data) return null;
    return layoutResp.data as unknown as FreeformLayoutReportData;
  }, [layoutResp]);

  const selectArchPreset = (id: string) => {
    const p = CUSTOM_ARCH_PRESETS[id];
    if (!p) return;
    setArchPresetId(id);
    setArchDraft(cloneObj(p.request));
    setBpText('');
    setArchErr(null);
  };

  const runCustomArch = async () => {
    setArchErr(null);
    const bps = bpText
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean)
      .map((s) => Number(s))
      .filter((n) => Number.isInteger(n) && n >= 0);
    const draftToRun: CustomArchDraft = { ...archDraft, breakpoints: bps };
    const check = validateCustomArchDraft(draftToRun);
    if (!check.valid) {
      setArchErr(`Fail-closed validation: ${check.errors.join(' | ')}`);
      return;
    }
    setArchBusy(true);
    try {
      const resp = await kernelClient.dispatch('soc', {
        kind: 'customArchSim',
        ...draftToRun,
      });
      setArchResp(resp);
      if (!resp.admitted) setArchErr(resp.reason ?? 'Custom ISA simulation refused fail-closed');
    } catch (e) {
      setArchErr(e instanceof Error ? e.message : String(e));
    } finally {
      setArchBusy(false);
    }
  };

  const selectLayoutPreset = (id: string) => {
    const p = FREEFORM_LAYOUT_PRESETS[id];
    if (!p) return;
    setLayoutPresetId(id);
    setLayoutDraft(cloneObj(p.request));
    setInjectDefect(false);
    setLayoutErr(null);
  };

  const runFreeformLayout = async () => {
    setLayoutErr(null);
    const check = validateFreeformLayoutDraft(layoutDraft);
    if (!check.valid) {
      setLayoutErr(`Fail-closed validation: ${check.errors.join(' | ')}`);
      return;
    }
    const extraRects = injectDefect
      ? [...layoutDraft.extraRects, { layer: 'MET1', rect: { x0: 0, y0: 0, x1: 80, y1: 80 } }]
      : layoutDraft.extraRects;
    setLayoutBusy(true);
    try {
      const resp = await kernelClient.dispatch('soc', {
        kind: 'freeformLayoutSim',
        ...layoutDraft,
        extraRects,
      });
      setLayoutResp(resp);
      if (!resp.admitted) setLayoutErr(resp.reason ?? 'Freeform layout compilation refused fail-closed');
    } catch (e) {
      setLayoutErr(e instanceof Error ? e.message : String(e));
    } finally {
      setLayoutBusy(false);
    }
  };

  if (mode === 'custom_isa') {
    const fp = archDraft.floorplan;
    return (
      <div data-testid="wave8-custom-isa-panel" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
          <select
            data-testid="wave8-arch-preset"
            value={archPresetId}
            onChange={(e) => selectArchPreset(e.target.value)}
            style={inputStyle}
          >
            {Object.values(CUSTOM_ARCH_PRESETS).map((p) => (
              <option key={p.id} value={p.id}>
                {p.title}
              </option>
            ))}
          </select>
          <label style={{ fontSize: 11 }}>
            Bits:{' '}
            <select
              value={archDraft.isa.wordBits}
              onChange={(e) =>
                setArchDraft({ ...archDraft, isa: { ...archDraft.isa, wordBits: Number(e.target.value) } })
              }
              style={inputStyle}
            >
              <option value={8}>8</option>
              <option value={16}>16</option>
              <option value={32}>32</option>
            </select>
          </label>
          <label style={{ fontSize: 11 }}>
            Stages:{' '}
            <input
              type="number"
              min={1}
              max={8}
              value={archDraft.isa.pipelineStages}
              onChange={(e) =>
                setArchDraft({
                  ...archDraft,
                  isa: { ...archDraft.isa, pipelineStages: Number(e.target.value) },
                })
              }
              style={{ ...inputStyle, width: 42 }}
            />
          </label>
          <label style={{ fontSize: 11 }}>
            <input
              type="checkbox"
              checked={archDraft.isa.forwarding}
              onChange={(e) =>
                setArchDraft({ ...archDraft, isa: { ...archDraft.isa, forwarding: e.target.checked } })
              }
            />{' '}
            Forwarding
          </label>
          <label style={{ fontSize: 11 }}>
            BP PCs:{' '}
            <input
              value={bpText}
              placeholder="e.g. 2,5"
              onChange={(e) => setBpText(e.target.value)}
              style={{ ...inputStyle, width: 62 }}
            />
          </label>
          <button
            data-testid="wave8-run-custom-arch"
            disabled={archBusy}
            onClick={runCustomArch}
            style={runBtnStyle}
          >
            {archBusy ? 'Executing...' : 'Assemble & Run ISA'}
          </button>
        </div>

        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(220px, 1fr))', gap: 8 }}>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <div style={{ fontSize: 10.5, fontWeight: 700, color: '#7dd3fc' }}>
              CUSTOM ISA ASSEMBLY ({archDraft.isa.name})
            </div>
            <textarea
              data-testid="wave8-arch-asm"
              rows={9}
              value={archDraft.assembly}
              onChange={(e) => setArchDraft({ ...archDraft, assembly: e.target.value })}
              style={{ ...inputStyle, width: '100%', resize: 'vertical', lineHeight: 1.35 }}
            />
          </div>

          {fp && (
            <div style={{ background: '#0a0f16', border: '1px solid #243040', borderRadius: 6, padding: 6 }}>
              <div style={{ fontSize: 10.5, fontWeight: 700, color: '#7dd3fc', marginBottom: 4 }}>
                BLANK-CHIP DIE FLOORPLAN ({fp.dieWMm}×{fp.dieHMm} mm)
              </div>
              <svg
                data-testid="wave10f-floorplan-svg"
                viewBox={`0 0 ${fp.dieWMm * 40} ${fp.dieHMm * 40}`}
                onMouseMove={(ev) => {
                  if (!draggingBlockId || !fp) return;
                  const rect = ev.currentTarget.getBoundingClientRect();
                  const xMm = Math.round((((ev.clientX - rect.left) / Math.max(1, rect.width)) * fp.dieWMm) * 4) / 4;
                  const yMm = Math.round((((ev.clientY - rect.top) / Math.max(1, rect.height)) * fp.dieHMm) * 4) / 4;
                  setArchDraft({
                    ...archDraft,
                    floorplan: {
                      ...fp,
                      blocks: fp.blocks.map((blk) =>
                        blk.id === draggingBlockId
                          ? {
                              ...blk,
                              xMm: Math.max(0, Math.min(fp.dieWMm - blk.wMm, xMm - blk.wMm / 2)),
                              yMm: Math.max(0, Math.min(fp.dieHMm - blk.hMm, yMm - blk.hMm / 2)),
                            }
                          : blk,
                      ),
                    },
                  });
                }}
                onMouseUp={() => setDraggingBlockId(null)}
                onMouseLeave={() => setDraggingBlockId(null)}
                style={{ width: '100%', maxHeight: 150, background: '#070b10', border: '1px solid #334155', userSelect: 'none' }}
              >
                {fp.blocks.map((b) => (
                  <g
                    key={b.id}
                    data-testid={`wave10f-floorplan-block-${b.id}`}
                    onMouseDown={(ev) => {
                      ev.stopPropagation();
                      setDraggingBlockId(b.id);
                    }}
                    style={{ cursor: 'grab' }}
                  >
                    <rect
                      x={b.xMm * 40}
                      y={b.yMm * 40}
                      width={b.wMm * 40}
                      height={b.hMm * 40}
                      fill={b.kind === 'core' ? 'rgba(56,189,248,0.28)' : b.kind === 'sram' ? 'rgba(74,222,128,0.24)' : 'rgba(192,132,252,0.24)'}
                      stroke={draggingBlockId === b.id ? '#facc15' : '#60a5fa'}
                      strokeWidth={draggingBlockId === b.id ? 2 : 1.2}
                    />
                    <text
                      x={(b.xMm + b.wMm / 2) * 40}
                      y={(b.yMm + b.hMm / 2) * 40 + 3}
                      textAnchor="middle"
                      fontSize="9"
                      fill="#e2e8f0"
                      fontFamily="monospace"
                    >
                      {b.id} ({b.powerMw}mW)
                    </text>
                  </g>
                ))}
              </svg>
            </div>
          )}
        </div>

        {archErr && (
          <div style={{ padding: 6, borderRadius: 4, background: '#3a161a', border: '1px solid #f85149', color: '#ffd8d5', fontSize: 11 }}>
            {archErr}
          </div>
        )}

        {archReport && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10, fontSize: 11, fontFamily: 'monospace', color: '#a5d6ff' }}>
              <span>Status: {archReport.haltReason}</span>
              <span>Retired: {archReport.instructionsRetired}</span>
              <span>Cycles: {archReport.totalCycles} (CPI {archReport.cpi.toFixed(2)})</span>
              <span>Stalls: {archReport.stallCycles}</span>
              <span>Flushes: {archReport.flushCycles}</span>
              <span>P_dyn: {archReport.dynamicPowerMw.toFixed(2)} mW</span>
              {archReport.floorplan && (
                <span style={{ color: archReport.floorplan.clean ? '#7ee787' : '#ff7b72' }}>
                  Die: {archReport.floorplan.utilizationPct.toFixed(1)}% ({archReport.floorplan.clean ? 'CLEAN' : 'VIOLATION'})
                </span>
              )}
            </div>

            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, fontSize: 10.5, fontFamily: 'monospace' }}>
              {archReport.registers.map((val, i) => (
                <span
                  key={i}
                  style={{
                    padding: '2px 5px',
                    borderRadius: 3,
                    background: val !== 0 ? '#12263a' : '#0c1118',
                    border: '1px solid #263547',
                    color: val !== 0 ? '#7ee787' : '#8da2ba',
                  }}
                >
                  r{i}={val}
                </span>
              ))}
            </div>

            <div style={{ maxHeight: 130, overflowY: 'auto', border: '1px solid #243040', borderRadius: 4 }}>
              <table style={{ width: '100%', borderCollapse: 'collapse', fontSize: 10.5, fontFamily: 'monospace' }}>
                <thead>
                  <tr style={{ textAlign: 'left', background: '#111824', color: '#8fa6bf' }}>
                    <th style={{ padding: '3px 5px' }}>Step</th>
                    <th style={{ padding: '3px 5px' }}>Cyc</th>
                    <th style={{ padding: '3px 5px' }}>PC</th>
                    <th style={{ padding: '3px 5px' }}>Instruction</th>
                    <th style={{ padding: '3px 5px' }}>Writeback</th>
                  </tr>
                </thead>
                <tbody>
                  {archReport.debugTrace.slice(0, 32).map((t) => (
                    <tr key={t.step} style={{ borderTop: '1px solid #18212e' }}>
                      <td style={{ padding: '2px 5px' }}>{t.step}</td>
                      <td style={{ padding: '2px 5px' }}>{t.cycle}</td>
                      <td style={{ padding: '2px 5px' }}>{t.pc}</td>
                      <td style={{ padding: '2px 5px' }}>{t.disasm}</td>
                      <td style={{ padding: '2px 5px', color: t.breakpointHit ? '#facc15' : '#93c5fd' }}>
                        {t.writtenReg !== null ? `r${t.writtenReg}←${t.writtenVal}` : '—'}
                        {t.stallCycles > 0 ? ` [+${t.stallCycles} stall]` : ''}
                        {t.breakpointHit ? ' [BP]' : ''}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </div>
    );
  }

  // --- Mode: Freeform Transistor-to-Layout SKY130A Compiler ---
  let minX = 0;
  let minY = 0;
  let maxX = 2000;
  let maxY = 2000;
  if (layoutReport && layoutReport.rects.length > 0) {
    minX = Infinity;
    minY = Infinity;
    maxX = -Infinity;
    maxY = -Infinity;
    for (const r of layoutReport.rects) {
      minX = Math.min(minX, r.rect.x0);
      minY = Math.min(minY, r.rect.y0);
      maxX = Math.max(maxX, r.rect.x1);
      maxY = Math.max(maxY, r.rect.y1);
    }
  }
  const spanX = Math.max(100, maxX - minX);
  const spanY = Math.max(100, maxY - minY);

  return (
    <div data-testid="wave8-freeform-layout-panel" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
        <select
          data-testid="wave8-layout-preset"
          value={layoutPresetId}
          onChange={(e) => selectLayoutPreset(e.target.value)}
          style={inputStyle}
        >
          {Object.values(FREEFORM_LAYOUT_PRESETS).map((p) => (
            <option key={p.id} value={p.id}>
              {p.title}
            </option>
          ))}
        </select>
        <label style={{ fontSize: 11 }}>
          <input
            type="checkbox"
            checked={injectDefect}
            onChange={(e) => setInjectDefect(e.target.checked)}
          />{' '}
          Inject Met1 DRC Defect
        </label>
        <button
          data-testid="wave8-run-freeform-layout"
          disabled={layoutBusy}
          onClick={runFreeformLayout}
          style={runBtnStyle}
        >
          {layoutBusy ? 'Compiling SKY130A...' : 'Compile Layout + DRC/LVS/RCX'}
        </button>
      </div>

      <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <span style={{ fontSize: 10.5, fontWeight: 700, color: '#7dd3fc' }}>
            TRANSISTOR SCHEMATIC NETLIST ({layoutDraft.cellName})
          </span>
          <button
            onClick={() => {
              const nextIdx = layoutDraft.devices.length + 1;
              const added: FreeformDeviceDraft = {
                name: `M${nextIdx}`,
                channel: 'NMOS',
                gate: 'A',
                src: 'VSS',
                drn: 'Y',
                wNm: 420,
                lNm: 150,
              };
              setLayoutDraft({ ...layoutDraft, devices: [...layoutDraft.devices, added] });
            }}
            style={btnStyle}
          >
            + Add FET
          </button>
        </div>

        <table style={{ width: '100%', borderCollapse: 'collapse', fontSize: 10.5, fontFamily: 'monospace' }}>
          <thead>
            <tr style={{ textAlign: 'left', color: '#8fa6bf', borderBottom: '1px solid #2b384a' }}>
              <th style={{ padding: '2px 4px' }}>Name</th>
              <th style={{ padding: '2px 4px' }}>Type</th>
              <th style={{ padding: '2px 4px' }}>Gate</th>
              <th style={{ padding: '2px 4px' }}>Src</th>
              <th style={{ padding: '2px 4px' }}>Drn</th>
              <th style={{ padding: '2px 4px' }}>W(nm)</th>
              <th style={{ padding: '2px 4px' }}>L(nm)</th>
            </tr>
          </thead>
          <tbody>
            {layoutDraft.devices.map((d: FreeformDeviceDraft, idx: number) => (
              <tr key={`${d.name}-${idx}`} style={{ borderBottom: '1px solid #18212e' }}>
                <td style={{ padding: '2px 3px' }}>
                  <input
                    value={d.name}
                    onChange={(e) => {
                      const devices = layoutDraft.devices.map((it, i) => (i === idx ? { ...it, name: e.target.value } : it));
                      setLayoutDraft({ ...layoutDraft, devices });
                    }}
                    style={{ ...inputStyle, width: 56 }}
                  />
                </td>
                <td style={{ padding: '2px 3px' }}>
                  <select
                    value={d.channel}
                    onChange={(e) => {
                      const devices = layoutDraft.devices.map((it, i) =>
                        i === idx ? { ...it, channel: e.target.value as 'NMOS' | 'PMOS' } : it,
                      );
                      setLayoutDraft({ ...layoutDraft, devices });
                    }}
                    style={{ ...inputStyle, width: 64 }}
                  >
                    <option value="NMOS">NMOS</option>
                    <option value="PMOS">PMOS</option>
                  </select>
                </td>
                <td style={{ padding: '2px 3px' }}>
                  <input
                    value={d.gate}
                    onChange={(e) => {
                      const devices = layoutDraft.devices.map((it, i) => (i === idx ? { ...it, gate: e.target.value } : it));
                      setLayoutDraft({ ...layoutDraft, devices });
                    }}
                    style={{ ...inputStyle, width: 46 }}
                  />
                </td>
                <td style={{ padding: '2px 3px' }}>
                  <input
                    value={d.src}
                    onChange={(e) => {
                      const devices = layoutDraft.devices.map((it, i) => (i === idx ? { ...it, src: e.target.value } : it));
                      setLayoutDraft({ ...layoutDraft, devices });
                    }}
                    style={{ ...inputStyle, width: 50 }}
                  />
                </td>
                <td style={{ padding: '2px 3px' }}>
                  <input
                    value={d.drn}
                    onChange={(e) => {
                      const devices = layoutDraft.devices.map((it, i) => (i === idx ? { ...it, drn: e.target.value } : it));
                      setLayoutDraft({ ...layoutDraft, devices });
                    }}
                    style={{ ...inputStyle, width: 50 }}
                  />
                </td>
                <td style={{ padding: '2px 3px' }}>
                  <input
                    type="number"
                    value={d.wNm}
                    onChange={(e) => {
                      const devices = layoutDraft.devices.map((it, i) => (i === idx ? { ...it, wNm: Number(e.target.value) } : it));
                      setLayoutDraft({ ...layoutDraft, devices });
                    }}
                    style={{ ...inputStyle, width: 52 }}
                  />
                </td>
                <td style={{ padding: '2px 3px' }}>
                  <input
                    type="number"
                    value={d.lNm}
                    onChange={(e) => {
                      const devices = layoutDraft.devices.map((it, i) => (i === idx ? { ...it, lNm: Number(e.target.value) } : it));
                      setLayoutDraft({ ...layoutDraft, devices });
                    }}
                    style={{ ...inputStyle, width: 48 }}
                  />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      {layoutErr && (
        <div style={{ padding: 6, borderRadius: 4, background: '#3a161a', border: '1px solid #f85149', color: '#ffd8d5', fontSize: 11 }}>
          {layoutErr}
        </div>
      )}

      {layoutReport && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10, fontSize: 11, fontFamily: 'monospace' }}>
            <span style={{ color: layoutReport.signoffPassed ? '#7ee787' : '#ff7b72', fontWeight: 700 }}>
              SIGNOFF: {layoutReport.signoffPassed ? 'PASS' : 'FAIL'}
            </span>
            <span style={{ color: layoutReport.drc.clean ? '#7ee787' : '#ff7b72' }}>
              DRC: {layoutReport.drc.clean ? 'CLEAN' : `${layoutReport.drc.violations.length} err`}
            </span>
            <span style={{ color: layoutReport.lvs.clean ? '#7ee787' : '#ff7b72' }}>
              LVS: {layoutReport.lvs.clean ? `MATCH (${layoutReport.lvs.matchedDevices}/${layoutReport.lvs.schematicDevices})` : 'MISMATCH'}
            </span>
            <span style={{ color: '#a5d6ff' }}>
              GDSII: {layoutReport.gdsByteLen} B ({layoutReport.gdsSha256.slice(0, 12)}…)
            </span>
          </div>

          <svg
            data-testid="wave10f-layout-svg"
            viewBox={`${minX - 150} ${minY - 150} ${spanX + 300} ${spanY + 300}`}
            style={{ width: '100%', height: 170, background: '#070b10', border: '1px solid #2b384a', borderRadius: 4 }}
          >
            {layoutReport.rects.map((lr, i) => (
              <rect
                key={i}
                onClick={() => setSelectedRectIdx(i)}
                x={lr.rect.x0}
                y={maxY - (lr.rect.y1 - minY)}
                width={Math.max(1, lr.rect.x1 - lr.rect.x0)}
                height={Math.max(1, lr.rect.y1 - lr.rect.y0)}
                fill={LAYER_COLORS[lr.layer] ?? 'rgba(148,163,184,0.4)'}
                stroke={selectedRectIdx === i ? '#facc15' : 'rgba(255,255,255,0.18)'}
                strokeWidth={selectedRectIdx === i ? 18 : 8}
                style={{ cursor: 'pointer' }}
              />
            ))}
            {layoutReport.labels.map((lb, i) => {
              const lx = Number.isFinite(lb.x_nm) ? (lb.x_nm as number) : Number.isFinite(lb.xNm) ? (lb.xNm as number) : minX;
              const ly = Number.isFinite(lb.y_nm) ? (lb.y_nm as number) : Number.isFinite(lb.yNm) ? (lb.yNm as number) : minY;
              return (
                <text
                  key={i}
                  x={lx}
                  y={maxY - (ly - minY)}
                  fontSize={Math.max(120, spanX / 45)}
                  fill="#ffffff"
                  fontFamily="monospace"
                  textAnchor="middle"
                >
                  {lb.text}
                </text>
              );
            })}
          </svg>

          {selectedRectIdx !== null && layoutReport.rects[selectedRectIdx] && (
            <div
              data-testid="wave10f-layout-selected-rect"
              style={{ fontSize: 10.5, fontFamily: 'monospace', color: '#fde047', padding: '2px 6px', background: '#111827', border: '1px solid #334155', borderRadius: 4 }}
            >
              Selected Mask: {layoutReport.rects[selectedRectIdx].layer} [{layoutReport.rects[selectedRectIdx].rect.x0}, {layoutReport.rects[selectedRectIdx].rect.y0}] → [{layoutReport.rects[selectedRectIdx].rect.x1}, {layoutReport.rects[selectedRectIdx].rect.y1}] nm ({layoutReport.rects[selectedRectIdx].rect.x1 - layoutReport.rects[selectedRectIdx].rect.x0}×{layoutReport.rects[selectedRectIdx].rect.y1 - layoutReport.rects[selectedRectIdx].rect.y0} nm)
            </div>
          )}

          <pre
            style={{
              margin: 0,
              padding: 6,
              maxHeight: 110,
              overflow: 'auto',
              background: '#080d14',
              border: '1px solid #243040',
              borderRadius: 4,
              fontSize: 10,
              color: '#93c5fd',
            }}
          >
            {layoutReport.extractedSpice}
          </pre>
        </div>
      )}
    </div>
  );
}