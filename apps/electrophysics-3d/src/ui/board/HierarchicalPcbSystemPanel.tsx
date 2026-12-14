import React, { useMemo, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { LiveResponse } from '../../desktop/contracts.js';
import {
  HIERARCHICAL_PCB_PRESETS,
  validateHierarchicalPcbDraft,
  type HierarchicalPcbSystemDraft,
} from '../../bays/board/hierarchicalPcbSystemModel.mjs';

interface HierPcbReportData {
  flattenedComponents: Array<{
    fullRefdes: string;
    sheetPath: string;
    symbolId: string;
    footprintId: string | null;
    value: string;
    pinNets: Record<string, string>;
  }>;
  flattenedNets: string[];
  ercIssues: string[];
  footprintKicadMods: Record<string, string>;
  footprintIssues: string[];
  boardAreaMm2: number;
  boardOutlineValid: boolean;
  copperLayerCount: number;
  totalStackupThicknessMm: number;
  diffPairResults: Array<{
    id: string;
    netP: string;
    netN: string;
    layerName: string;
    routedLengthPMm: number;
    routedLengthNMm: number;
    skewMm: number;
    skewPs: number;
    meanderBumps: number;
    z0SingleOhm: number;
    zDiffOhm: number;
    delayPs: number;
    lengthMatched: boolean;
    polyPMm: Array<[number, number]>;
    polyNMm: Array<[number, number]>;
  }>;
  systemAssembly: {
    boardCount: number;
    totalPowerW: number;
    maxHarnessDropV: number;
    totalHarnessLossW: number;
    clean: boolean;
    violations: string[];
  } | null;
  signoffPassed: boolean;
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

const runBtnStyle: React.CSSProperties = {
  background: '#1b4965',
  color: '#e2f1ff',
  border: '1px solid #62b6cb',
  borderRadius: 4,
  padding: '4px 9px',
  fontSize: 11,
  fontWeight: 600,
  cursor: 'pointer',
};

function cloneObj<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T;
}

export function HierarchicalPcbSystemPanel(): React.ReactElement {
  const [presetId, setPresetId] = useState<string>('usb_6layer_l_board');
  const [draft, setDraft] = useState<HierarchicalPcbSystemDraft>(() =>
    cloneObj(HIERARCHICAL_PCB_PRESETS.usb_6layer_l_board.request),
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [resp, setResp] = useState<LiveResponse | null>(null);

  const report = useMemo<HierPcbReportData | null>(() => {
    if (!resp?.admitted || !resp.data) return null;
    return resp.data as unknown as HierPcbReportData;
  }, [resp]);

  const selectPreset = (id: string) => {
    const p = HIERARCHICAL_PCB_PRESETS[id];
    if (!p) return;
    setPresetId(id);
    setDraft(cloneObj(p.request));
    setError(null);
  };

  const runSystem = async () => {
    setError(null);
    const check = validateHierarchicalPcbDraft(draft);
    if (!check.valid) {
      setError(`Fail-closed validation: ${check.errors.join(' | ')}`);
      return;
    }
    setBusy(true);
    try {
      const r = await kernelClient.dispatch('board', {
        kind: 'hierarchicalPcbSystemSim',
        ...draft,
      });
      setResp(r);
      if (!r.admitted) setError(r.reason ?? 'Hierarchical PCB system refused fail-closed');
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const xs = draft.outline.verticesMm.map((v) => v[0]);
  const ys = draft.outline.verticesMm.map((v) => v[1]);
  const maxX = Math.max(10, ...xs);
  const maxY = Math.max(10, ...ys);
  const polyPoints = draft.outline.verticesMm.map((v) => `${v[0]},${maxY - v[1]}`).join(' ');
  const firstPair = draft.diffPairRoutes[0];

  return (
    <div data-testid="wave8-hierarchical-pcb-panel" style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
      <div style={{ fontSize: 11, fontWeight: 700, color: '#7dd3fc' }}>
        WAVE 8 HIERARCHICAL MULTI-SHEET PCB, N-LAYER STACKUP &amp; SYSTEM ASSEMBLY
      </div>

      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
        <select
          data-testid="wave8-pcb-preset"
          value={presetId}
          onChange={(e) => selectPreset(e.target.value)}
          style={{ ...inputStyle, flex: 1, minWidth: 180 }}
        >
          {Object.values(HIERARCHICAL_PCB_PRESETS).map((p) => (
            <option key={p.id} value={p.id}>
              {p.title}
            </option>
          ))}
        </select>
        <button
          data-testid="wave8-run-hierarchical-pcb"
          disabled={busy}
          onClick={runSystem}
          style={runBtnStyle}
        >
          {busy ? 'Compiling...' : 'Compile & Sign Off'}
        </button>
      </div>

      {firstPair && (
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, fontSize: 11, alignItems: 'center' }}>
          <label>
            Pair Target (mm):{' '}
            <input
              type="number"
              step="1"
              value={firstPair.targetLengthMm}
              onChange={(e) => {
                const next = draft.diffPairRoutes.map((dp, idx) =>
                  idx === 0 ? { ...dp, targetLengthMm: Number(e.target.value) } : dp,
                );
                setDraft({ ...draft, diffPairRoutes: next });
              }}
              style={{ ...inputStyle, width: 58 }}
            />
          </label>
          <label>
            W (mm):{' '}
            <input
              type="number"
              step="0.02"
              value={firstPair.traceWidthMm}
              onChange={(e) => {
                const next = draft.diffPairRoutes.map((dp, idx) =>
                  idx === 0 ? { ...dp, traceWidthMm: Number(e.target.value) } : dp,
                );
                setDraft({ ...draft, diffPairRoutes: next });
              }}
              style={{ ...inputStyle, width: 54 }}
            />
          </label>
          <label>
            Gap (mm):{' '}
            <input
              type="number"
              step="0.02"
              value={firstPair.gapMm}
              onChange={(e) => {
                const next = draft.diffPairRoutes.map((dp, idx) =>
                  idx === 0 ? { ...dp, gapMm: Number(e.target.value) } : dp,
                );
                setDraft({ ...draft, diffPairRoutes: next });
              }}
              style={{ ...inputStyle, width: 54 }}
            />
          </label>
        </div>
      )}

      <svg
        viewBox={`-4 -4 ${maxX + 8} ${maxY + 8}`}
        style={{ width: '100%', height: 155, background: '#070b10', border: '1px solid #2b384a', borderRadius: 4 }}
      >
        <polygon points={polyPoints} fill="rgba(22, 101, 52, 0.45)" stroke="#4ade80" strokeWidth={0.6} />
        {draft.outline.cutoutCircles.map((c, idx) => (
          <circle
            key={idx}
            cx={c[0]}
            cy={maxY - c[1]}
            r={c[2]}
            fill="#070b10"
            stroke="#fbbf24"
            strokeWidth={0.4}
          />
        ))}
        {report?.diffPairResults.map((dp) => (
          <g key={dp.id}>
            <polyline
              points={dp.polyPMm.map((p) => `${p[0]},${maxY - p[1]}`).join(' ')}
              fill="none"
              stroke="#38bdf8"
              strokeWidth={0.45}
            />
            <polyline
              points={dp.polyNMm.map((p) => `${p[0]},${maxY - p[1]}`).join(' ')}
              fill="none"
              stroke="#f472b6"
              strokeWidth={0.45}
            />
          </g>
        ))}
      </svg>

      {error && (
        <div style={{ padding: 6, borderRadius: 4, background: '#3a161a', border: '1px solid #f85149', color: '#ffd8d5', fontSize: 11 }}>
          {error}
        </div>
      )}

      {report && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6, fontSize: 10.5, fontFamily: 'monospace' }}>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
            <span style={{ color: report.signoffPassed ? '#7ee787' : '#ff7b72', fontWeight: 700 }}>
              SIGNOFF: {report.signoffPassed ? 'PASS' : 'FAIL'}
            </span>
            <span style={{ color: '#a5d6ff' }}>
              {report.copperLayerCount}L ({report.totalStackupThicknessMm.toFixed(2)} mm)
            </span>
            <span style={{ color: '#a5d6ff' }}>Area: {report.boardAreaMm2.toFixed(1)} mm²</span>
            <span style={{ color: '#a5d6ff' }}>
              Parts: {report.flattenedComponents.length} · Nets: {report.flattenedNets.length}
            </span>
          </div>

          {report.diffPairResults.map((dp) => (
            <div key={dp.id} style={{ background: '#0c1118', border: '1px solid #243040', borderRadius: 4, padding: 5 }}>
              <strong>{dp.id}</strong> ({dp.netP}/{dp.netN} on {dp.layerName}): L={dp.routedLengthPMm.toFixed(2)} mm ·
              Z_diff={dp.zDiffOhm.toFixed(1)} Ω · Delay={dp.delayPs.toFixed(1)} ps · Meanders={dp.meanderBumps} ·{' '}
              <span style={{ color: dp.lengthMatched ? '#7ee787' : '#ff7b72' }}>
                {dp.lengthMatched ? 'MATCHED' : 'SKEW'}
              </span>
            </div>
          ))}

          {report.systemAssembly && (
            <div style={{ background: '#0c1118', border: '1px solid #243040', borderRadius: 4, padding: 5 }}>
              System Enclosure: {report.systemAssembly.boardCount} boards · P_tot={report.systemAssembly.totalPowerW.toFixed(1)} W ·
              Max Harness Drop={(report.systemAssembly.maxHarnessDropV * 1e3).toFixed(1)} mV ·{' '}
              <span style={{ color: report.systemAssembly.clean ? '#7ee787' : '#ff7b72' }}>
                {report.systemAssembly.clean ? 'CLEARANCE OK' : report.systemAssembly.violations.join('; ')}
              </span>
            </div>
          )}

          <div style={{ maxHeight: 110, overflowY: 'auto', border: '1px solid #243040', borderRadius: 4, padding: 5 }}>
            <div style={{ color: '#8fa6bf', marginBottom: 3 }}>FLATTENED HIERARCHICAL BOM:</div>
            {report.flattenedComponents.map((c) => (
              <div key={c.fullRefdes}>
                {c.fullRefdes} [{c.value}] ({c.sheetPath})
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}