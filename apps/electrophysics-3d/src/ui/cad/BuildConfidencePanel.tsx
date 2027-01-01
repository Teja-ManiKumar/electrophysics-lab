import React, { useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { RankedFailureAttribution, YieldReportData } from '../../desktop/contracts.js';
import { extractActiveDesignFromStore, resolveFailureTarget, pinpointFromYieldReport } from '../../bays/cad/stressPinpointModel.mjs';
import { flashToast, store } from '../../state/store.js';
import { worldRef } from '../../worldRef.js';
import {
  buildYieldEvidenceBundle,
  importYieldEvidenceBundle,
  serializeExperimentBundle,
} from '../../state/experimentBundle.js';

const getStore = () => store.get();
const subscribeStore = (fn: () => void) => store.subscribe(fn);

type DeviceFamilyKey = 'sky130a' | 'freepdk45' | 'asap7';
type RippleKey = 'pct_5' | 'pct_10' | 'none';

interface DesignParams {
  deviceFamily: DeviceFamilyKey;
  trials: number;
  seed: number;
  nominalVddV: number;
  supplyRipple: RippleKey;
  radix: number;
  minNoiseMarginV: number;
  maxDelayPs: number;
  uncalibratedPart: string;
}

interface Props {
  onOpenCoInventor: () => void;
}

function downloadJson(filename: string, content: string): void {
  const blob = new Blob([content], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1500);
}

export function BuildConfidencePanel({ onOpenCoInventor }: Props): React.ReactElement {
  const state = useSyncExternalStore(subscribeStore, getStore);
  const fileInputRef = useRef<HTMLInputElement>(null);

  const [params, setParams] = useState<DesignParams>({
    deviceFamily: 'sky130a',
    trials: 400,
    seed: 2026,
    nominalVddV: 1.92,
    supplyRipple: 'pct_10',
    radix: 4,
    minNoiseMarginV: 0.28,
    maxDelayPs: 80,
    uncalibratedPart: '',
  });

  const [running, setRunning] = useState<boolean>(false);
  const [report, setReport] = useState<YieldReportData | null>(null);
  const [sobolDrivers, setSobolDrivers] = useState<Array<{
    name: string;
    totalEffectSt: number;
    firstOrderS: number;
    failureAttributionPct: number;
    rank: number;
  }>>([]);
  const [backend, setBackend] = useState<string>(() => kernelClient.getStatus().backend || 'native-rust');
  const [badge, setBadge] = useState<string>('SIMULATED_PHYSICS_MODEL');
  const [evaluatedSig, setEvaluatedSig] = useState<string | null>(null);
  const [highlighted, setHighlighted] = useState<RankedFailureAttribution | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [bundleStatus, setBundleStatus] = useState<string | null>(null);
  const [lastSealedJson, setLastSealedJson] = useState<string | null>(null);

  // Live design signature: ANY edit to dashboard parameters OR workbench circuit/logic state
  // immediately marks prior yield results STALE until re-run.
  const designSig = useMemo(
    () =>
      JSON.stringify({
        params,
        vddSlider: state.vddSlider,
        drivePowerMW: state.drivePowerMW,
        sandboxCount: state.sandboxComponents.length,
        logicFamily: state.logic.family,
        logicGates: state.logic.gates.length,
        logicWires: state.logic.wires.length,
      }),
    [
      params,
      state.vddSlider,
      state.drivePowerMW,
      state.sandboxComponents.length,
      state.logic.family,
      state.logic.gates.length,
      state.logic.wires.length,
    ],
  );

  const isStale = report !== null && evaluatedSig !== null && evaluatedSig !== designSig;

  const runCampaign = async (override?: Partial<DesignParams>) => {
    const active: DesignParams = override ? { ...params, ...override } : params;
    if (override) setParams(active);
    const sigAtRun = JSON.stringify({
      params: active,
      vddSlider: state.vddSlider,
      drivePowerMW: state.drivePowerMW,
      sandboxCount: state.sandboxComponents.length,
      logicFamily: state.logic.family,
      logicGates: state.logic.gates.length,
      logicWires: state.logic.wires.length,
    });

    setRunning(true);
    setError(null);
    setBundleStatus(null);
    try {
      await kernelClient.init();
      const uncal = active.uncalibratedPart.trim() ? [active.uncalibratedPart.trim()] : [];
      const activeDesign = extractActiveDesignFromStore(state);
      const resp = await kernelClient.dispatch(state.workspace, {
        kind: 'yieldReport',
        deviceFamily: active.deviceFamily,
        trials: Math.max(0, Math.round(active.trials)),
        seed: Math.max(1, Math.round(active.seed)),
        cornerMode: 'ALL',
        nominalTempC: 30,
        tempSigmaC: 15,
        nominalVddV: active.nominalVddV,
        supplyRipple: active.supplyRipple,
        resistorTol: 'pct_5',
        capacitorTol: 'pct_5',
        maxDelayPs: active.maxDelayPs,
        radix: active.radix,
        minNoiseMarginV: active.minNoiseMarginV,
        cryoLoadW: state.drivePowerMW > 12 ? state.drivePowerMW / 1000 : null,
        uncalibratedComponents: uncal,
        activeDesign:
          activeDesign.devices.length > 0 || activeDesign.traces.length > 0
            ? activeDesign
            : undefined,
        labScope:
          state.workspace === 'logic'
            ? 'logic'
            : state.workspace === 'quantum'
              ? 'quantum'
              : state.workspace === 'board'
                ? 'pcb'
                : state.workspace === 'soc'
                  ? 'chips_soc'
                  : 'silicon',
      });
      setBackend(resp.backend);
      setBadge(resp.provenance?.badge ?? 'SIMULATED_PHYSICS_MODEL');
      if (!resp.admitted || !resp.data) {
        setReport(null);
        setEvaluatedSig(null);
        setError(resp.reason ?? 'Yield campaign refused by kernel admission');
        return;
      }
      const nextReport = resp.data as unknown as YieldReportData;
      setReport(nextReport);
      setEvaluatedSig(sigAtRun);
      const uqBenchmark =
        state.workspace === 'quantum'
          ? 'transmon_f01'
          : state.workspace === 'board'
            ? 'pcb_zdiff'
            : 'bandgap_ptat';
      try {
        const uqResp = await kernelClient.dispatch(state.workspace, {
          kind: 'globalUqSobol',
          benchmark: uqBenchmark,
          nBaseSamples: 256,
          seed: Math.max(1, Math.round(active.seed)),
          nBootstrap: 40,
        });
        if (uqResp.admitted && uqResp.data && Array.isArray((uqResp.data as { parameters?: unknown }).parameters)) {
          setSobolDrivers(
            (uqResp.data as { parameters: typeof sobolDrivers }).parameters,
          );
        }
      } catch {
        // Non-blocking enrichment when Sobol dispatch is unavailable
      }
      const pin = pinpointFromYieldReport(nextReport);
      if (pin.primaryFault && Array.isArray(nextReport.rankedFailures) && nextReport.rankedFailures.length > 0) {
        const topItem = [...nextReport.rankedFailures].sort((a, b) => b.failingTrials - a.failingTrials)[0];
        if (topItem && topItem.failingTrials > 0) {
          highlightFailureIn3D(topItem);
        } else {
          setHighlighted(null);
        }
      } else {
        setHighlighted(null);
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setRunning(false);
    }
  };

  useEffect(() => {
    const onAutoStress = () => {
      void runCampaign();
    };
    window.addEventListener('ep:run-stress-test', onAutoStress);
    return () => window.removeEventListener('ep:run-stress-test', onAutoStress);
  });

  const highlightFailureIn3D = (item: RankedFailureAttribution) => {
    setHighlighted(item);
    const targetWorkspace =
      item.domain === 'cryo_quench' || item.domain === 'quantum_qec_logical_threshold'
        ? 'quantum'
        : item.domain === 'pcb_si_pi_drc_violation' || item.domain === 'fr4_delamination'
          ? 'board'
          : item.domain === 'chip_soc_dvfs_thermal_violation'
            ? 'soc'
            : item.domain === 'multi_radix_noise_margin_collapse'
              ? 'logic'
              : 'silicon';
    if (store.get().workspace !== targetWorkspace) {
      store.set({ workspace: targetWorkspace });
    }
    store.set({
      hover: {
        name: `${item.componentId} (${item.nodeId})`,
        meta: `${item.label} · ${item.failingTrials} fails · ${item.worstCorner} (+${item.maxMarginShortfall.toFixed(2)} ${item.unit})`,
        x: 240,
        y: 110,
      },
    });
    try {
      const target = resolveFailureTarget(item);
      const w = worldRef.current as unknown as {
        pinpointFault?: (t: {
          workspace: string;
          componentId: string;
          nodeId?: string;
          value?: number;
          beaconHex?: number;
          fxKind?: 'arc' | 'melt' | 'smoke' | 'quench' | null;
        }) => void;
      } | null;
      w?.pinpointFault?.({
        workspace: target.workspace,
        componentId: target.componentId,
        nodeId: target.nodeId,
        value: target.maxMarginShortfall,
        beaconHex: target.beaconHex,
        fxKind: target.fxKind,
      });
    } catch {
      // 3D highlight FX is best-effort under software WebGL
    }
    if (typeof window !== 'undefined') {
      (window as unknown as Record<string, unknown>).__epHighlightedFailure = item;
      window.dispatchEvent(new CustomEvent('ep:highlight-failure', { detail: item }));
    }
    flashToast(`3D Highlight: ${item.componentId} @ ${item.nodeId} (${item.label})`);
  };

  const handleExportSealedBundle = async () => {
    if (!report || isStale) {
      setBundleStatus('Refused: run a fresh calibrated sweep before exporting.');
      return;
    }
    try {
      const sealed = await buildYieldEvidenceBundle({
        report,
        workspace: state.workspace,
        designParams: { ...params },
        notes: `Exported from Build Confidence Dashboard (${backend})`,
      });
      const serialized = serializeExperimentBundle(sealed);
      const verified = await importYieldEvidenceBundle(serialized);
      setLastSealedJson(serialized);
      downloadJson(`eplab-yield-${params.deviceFamily}-${params.seed}.json`, serialized);
      setBundleStatus(
        `SEALED & VERIFIED · sha256=${verified.sha256.slice(0, 16)}… (${serialized.length} B)`,
      );
      flashToast('Sealed WP-9.4 yield evidence bundle exported');
    } catch (e) {
      setBundleStatus(`Export refused: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const handleImportFile = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      const verified = await importYieldEvidenceBundle(bytes);
      setReport(verified.report as YieldReportData);
      setEvaluatedSig(designSig);
      setBundleStatus(`IMPORTED & VERIFIED · sha256=${verified.sha256.slice(0, 16)}…`);
    } catch (err) {
      setBundleStatus(`Import refused: ${err instanceof Error ? err.message : String(err)}`);
    }
  };

  const sim = report?.conditionalSimulatedYield;
  const pbs = report?.physicsBuildSuccess;
  const hw = report?.physicalHardwareQualification;
  const isCalibrated = sim?.status === 'CALIBRATED' && sim.buildSuccessPct !== null;
  const pct = isCalibrated && !isStale ? sim.buildSuccessPct! : 0;
  const gaugeColor =
    !isCalibrated || isStale ? '#f59e0b' : pct >= 90 ? '#22c55e' : pct >= 60 ? '#f59e0b' : '#ef4444';
  const radius = 34;
  const circumference = 2 * Math.PI * radius;
  const dashOffset = circumference * (1 - Math.max(0, Math.min(100, pct)) / 100);

  return (
    <div
      data-testid="wp94-build-confidence-panel"
      style={{
        marginTop: 8,
        display: 'grid',
        gridTemplateColumns: 'minmax(240px, 295px) minmax(0, 1fr)',
        gap: 12,
        alignItems: 'start',
        maxWidth: '100%',
        overflowX: 'hidden',
        boxSizing: 'border-box',
      }}
    >
      {/* Left column: Gauge + Envelope + Provenance + Export */}
      <div
        style={{
          background: 'rgba(13,19,30,0.85)',
          border: '1px solid #28364a',
          borderRadius: 8,
          padding: '8px 10px',
          boxSizing: 'border-box',
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <svg width={84} height={84} viewBox="0 0 84 84" style={{ flexShrink: 0 }}>
            <circle cx={42} cy={42} r={radius} fill="none" stroke="#1e293b" strokeWidth={7} />
            <circle
              cx={42}
              cy={42}
              r={radius}
              fill="none"
              stroke={gaugeColor}
              strokeWidth={7}
              strokeDasharray={circumference}
              strokeDashoffset={isCalibrated && !isStale ? dashOffset : circumference}
              strokeLinecap="round"
              transform="rotate(-90 42 42)"
            />
            <text
              x={42}
              y={46}
              textAnchor="middle"
              fill={gaugeColor}
              fontSize={isCalibrated && !isStale ? 14 : 11}
              fontWeight={700}
              fontFamily="monospace"
              data-testid="wp94-gauge-value"
            >
              {!report
                ? 'IDLE'
                : isStale
                  ? 'STALE'
                  : isCalibrated
                    ? `${sim.buildSuccessPct!.toFixed(1)}%`
                    : 'UNKNOWN'}
            </text>
          </svg>

          <div style={{ minWidth: 0, fontSize: 11, fontFamily: 'monospace', color: '#e2e8f0', lineHeight: 1.45 }}>
            <div style={{ fontWeight: 700, fontSize: 11.5 }}>Simulated Build Success</div>
            {isCalibrated && !isStale && sim.wilson95LowerPct !== null && sim.wilson95UpperPct !== null ? (
              <div data-testid="wp94-wilson-bounds" style={{ color: '#7dd3fc' }}>
                Wilson 95%: [{sim.wilson95LowerPct.toFixed(1)}%, {sim.wilson95UpperPct.toFixed(1)}%]
              </div>
            ) : (
              <div style={{ color: '#94a3b8' }}>
                {isStale ? 'Design edited — re-test required' : sim?.unknownReason ?? 'Run sweep to evaluate'}
              </div>
            )}
            <div data-testid="wp94-provenance" style={{ color: '#ffd54f', fontSize: 10 }}>
              {badge} · ep-kernel/{backend}
            </div>
            {hw && (
              <div data-testid="wp94-hw-qual" style={{ color: '#fca5a5', fontSize: 10 }}>
                HW: <b>{hw.status}</b>
              </div>
            )}
          </div>
        </div>

        {sim && (
          <div
            data-testid="wp94-envelope"
            style={{ marginTop: 6, fontSize: 10, color: '#94a3b8', fontFamily: 'monospace' }}
          >
            Envelope: {sim.testedEnvelope.pdk} ({sim.testedEnvelope.corners.join('/')}) ·{' '}
            {sim.testedEnvelope.tempMinC.toFixed(0)}..{sim.testedEnvelope.tempMaxC.toFixed(0)} °C ·{' '}
            VDD {sim.testedEnvelope.vddNominalV.toFixed(2)} V ±{sim.testedEnvelope.supplyRipplePct.toFixed(0)}%
          </div>
        )}

        {pbs && !isStale && (
          <div
            data-testid="physics-build-success-summary"
            style={{
              marginTop: 6,
              padding: '5px 7px',
              borderRadius: 5,
              background: 'rgba(14,165,233,0.10)',
              border: '1px solid rgba(56,189,248,0.35)',
              fontSize: 10,
              fontFamily: 'monospace',
              color: '#e0f2fe',
              lineHeight: 1.4,
            }}
          >
            <div data-testid="build-success-epistemic-bundle">
              <div>
                Physics Build Success:{' '}
                <b>
                  {isCalibrated
                    ? `${pbs.predictedBuildSuccessPct.toFixed(1)}% +/- ${pbs.wilson95HalfWidthPct.toFixed(1)}%`
                    : 'UNKNOWN (INSUFFICIENT_MODEL_DATA)'}
                </b>{' '}
                (n={pbs.totalTrials})
              </div>
              <div>
                Wilson 95% CI: [{pbs.wilson95LowerPct.toFixed(1)}%, {pbs.wilson95UpperPct.toFixed(1)}%] ·{' '}
                {pbs.unmodeledRiskDisclosures.length} unmodeled risk(s)
              </div>
              <div data-testid="physics-validation-tier" style={{ color: '#93c5fd' }}>
                Tier: <b>{pbs.validationTier}</b> ({pbs.labScope})
              </div>
            </div>
            {pbs.unmodeledRiskDisclosures.length > 0 && (
              <div data-testid="physics-unmodeled-risks" style={{ color: '#cbd5e1', marginTop: 2 }}>
                Unmodeled: {pbs.unmodeledRiskDisclosures[0]}
              </div>
            )}
          </div>
        )}

        {isStale && (
          <div
            data-testid="wp94-stale-banner"
            style={{
              marginTop: 6,
              padding: '4px 6px',
              borderRadius: 4,
              background: 'rgba(245,158,11,0.18)',
              border: '1px solid rgba(245,158,11,0.55)',
              color: '#fde68a',
              fontSize: 10.5,
              fontFamily: 'monospace',
            }}
          >
            STALE RESULT REFUSED: parameters changed — click Re-Test Yield.
          </div>
        )}

        <div style={{ display: 'flex', gap: 6, marginTop: 8, flexWrap: 'wrap' }}>
          <button
            data-testid="wp94-export-bundle-btn"
            disabled={!isCalibrated || isStale || running}
            onClick={() => void handleExportSealedBundle()}
            style={{
              ...miniBtn,
              opacity: !isCalibrated || isStale || running ? 0.45 : 1,
              borderColor: '#38bdf8',
              color: '#bae6fd',
            }}
          >
            Export Sealed Yield Bundle
          </button>
          <button
            data-testid="wp94-import-bundle-btn"
            onClick={() => fileInputRef.current?.click()}
            style={miniBtn}
          >
            Import Bundle
          </button>
          <input
            ref={fileInputRef}
            type="file"
            accept="application/json,.json"
            style={{ display: 'none' }}
            onChange={(e) => void handleImportFile(e)}
          />
        </div>
        {bundleStatus && (
          <div
            data-testid="wp94-bundle-status"
            data-sealed-bytes={lastSealedJson ? String(lastSealedJson.length) : '0'}
            style={{ marginTop: 5, fontSize: 10, color: '#86efac', fontFamily: 'monospace', wordBreak: 'break-all' }}
          >
            {bundleStatus}
          </div>
        )}
      </div>

      {/* Right column: Stress Controls + Ranked Failure Table + 3D Highlight */}
      <div style={{ minWidth: 0, boxSizing: 'border-box' }}>
        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center', marginBottom: 6 }}>
          <label style={lbl}>
            VDD (V)
            <input
              data-testid="wp94-vdd-input"
              type="number"
              step="0.02"
              value={params.nominalVddV}
              onChange={(e) => {
                const v = Number(e.target.value);
                if (Number.isFinite(v)) setParams((p) => ({ ...p, nominalVddV: v }));
              }}
              style={numInput}
            />
          </label>
          <label style={lbl}>
            Ripple
            <select
              data-testid="wp94-ripple-select"
              value={params.supplyRipple}
              onChange={(e) => setParams((p) => ({ ...p, supplyRipple: e.target.value as RippleKey }))}
              style={selInput}
            >
              <option value="pct_10">±10%</option>
              <option value="pct_5">±5%</option>
              <option value="none">0%</option>
            </select>
          </label>
          <label style={lbl}>
            Min NM (V)
            <input
              data-testid="wp94-nm-input"
              type="number"
              step="0.02"
              value={params.minNoiseMarginV}
              onChange={(e) => {
                const v = Number(e.target.value);
                if (Number.isFinite(v)) setParams((p) => ({ ...p, minNoiseMarginV: v }));
              }}
              style={numInput}
            />
          </label>
          <label style={lbl}>
            Max Delay (ps)
            <input
              data-testid="wp94-delay-input"
              type="number"
              step="5"
              value={params.maxDelayPs}
              onChange={(e) => {
                const v = Number(e.target.value);
                if (Number.isFinite(v)) setParams((p) => ({ ...p, maxDelayPs: v }));
              }}
              style={numInput}
            />
          </label>
          <label style={lbl}>
            Uncalibrated
            <input
              data-testid="wp94-uncal-input"
              type="text"
              placeholder="none"
              value={params.uncalibratedPart}
              onChange={(e) => setParams((p) => ({ ...p, uncalibratedPart: e.target.value }))}
              style={{ ...numInput, width: 92 }}
            />
          </label>
          <button
            data-testid={report ? 'wp94-retest-btn' : 'wp94-run-btn'}
            disabled={running}
            onClick={() => void runCampaign()}
            style={{
              ...miniBtn,
              background: isStale ? '#d97706' : '#0284c7',
              borderColor: isStale ? '#f59e0b' : '#38bdf8',
              color: '#fff',
              fontWeight: 700,
              whiteSpace: 'nowrap',
              flexShrink: 0,
            }}
          >
            {running ? 'Running…' : report ? 'Re-Test Yield' : 'Run Stress Campaign'}
          </button>
        </div>

        {error && (
          <div data-testid="wp94-error" style={{ color: '#fca5a5', fontSize: 11, fontFamily: 'monospace', marginBottom: 6 }}>
            {error}
          </div>
        )}

        {highlighted && (
          <div
            data-testid="wp94-highlight-banner"
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              gap: 8,
              marginBottom: 6,
              padding: '4px 8px',
              borderRadius: 5,
              background: 'rgba(56,189,248,0.14)',
              border: '1px solid rgba(56,189,248,0.45)',
              color: '#e0f2fe',
              fontSize: 11,
              fontFamily: 'monospace',
            }}
          >
            <span>
              3D Focus: <b>{highlighted.componentId}</b> @ <code>{highlighted.nodeId}</code> ·{' '}
              {highlighted.label}
            </span>
            <button data-testid="wp94-open-coinventor-btn" onClick={onOpenCoInventor} style={miniBtn}>
              Optimize in Co-Inventor
            </button>
          </div>
        )}

        <div style={{ maxHeight: 120, overflowY: 'auto', border: '1px solid #243247', borderRadius: 6 }}>
          <table
            data-testid="wp94-failure-table"
            style={{ width: '100%', borderCollapse: 'collapse', fontSize: 11, fontFamily: 'monospace', color: '#e2e8f0' }}
          >
            <thead>
              <tr style={{ background: '#111926', color: '#94a3b8', textAlign: 'left' }}>
                <th style={th}>#</th>
                <th style={th}>Failure Mode</th>
                <th style={th}>Component / Node</th>
                <th style={th}>Fails</th>
                <th style={th}>Corner</th>
                <th style={th}>Shortfall</th>
              </tr>
            </thead>
            <tbody>
              {(!report || report.rankedFailures.length === 0) && (
                <tr>
                  <td colSpan={6} style={{ padding: '6px 8px', color: '#86efac' }}>
                    {!report
                      ? 'Click "Run Stress Campaign" to compute multi-domain failure attribution.'
                      : '0 failure modes tripped across tested operating envelope.'}
                  </td>
                </tr>
              )}
              {report?.rankedFailures.map((f, idx) => (
                <tr
                  key={`${f.domain}-${f.componentId}-${f.nodeId}`}
                  data-testid={`wp94-failure-row-${idx}`}
                  onClick={() => highlightFailureIn3D(f)}
                  title="Click to highlight offending component/node in 3D"
                  style={{
                    cursor: 'pointer',
                    borderTop: '1px solid #1e293b',
                    background:
                      highlighted?.domain === f.domain && highlighted?.componentId === f.componentId
                        ? 'rgba(56,189,248,0.18)'
                        : 'transparent',
                  }}
                >
                  <td style={td}>#{f.rank}</td>
                  <td style={td}>{f.label}</td>
                  <td style={td}>
                    <b>{f.componentId}</b> ({f.nodeId})
                  </td>
                  <td style={td}>{f.failingTrials}</td>
                  <td style={td}>{f.worstCorner}</td>
                  <td style={td}>+{f.maxMarginShortfall.toFixed(2)} {f.unit}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>

        {sobolDrivers.length > 0 && !isStale && (
          <div
            data-testid="wp94-sobol-drivers"
            style={{
              marginTop: 6,
              padding: '6px 8px',
              borderRadius: 6,
              background: 'rgba(13,19,30,0.85)',
              border: '1px solid #28364a',
              fontSize: 10.5,
              fontFamily: 'monospace',
              color: '#e2e8f0',
            }}
          >
            <div style={{ color: '#93c5fd', fontWeight: 700, marginBottom: 4 }}>
              Sobol Variance Drivers (Total Effect S_Ti Attribution)
            </div>
            {sobolDrivers.map((d) => (
              <div
                key={d.name}
                style={{
                  display: 'grid',
                  gridTemplateColumns: '110px 1fr 92px',
                  gap: 6,
                  alignItems: 'center',
                  marginBottom: 3,
                }}
              >
                <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                  #{d.rank} {d.name}
                </span>
                <div style={{ height: 6, borderRadius: 3, background: '#1e293b', overflow: 'hidden' }}>
                  <div
                    style={{
                      width: `${Math.max(0, Math.min(100, d.failureAttributionPct)).toFixed(1)}%`,
                      height: '100%',
                      background: d.rank === 1 ? '#f59e0b' : '#38bdf8',
                    }}
                  />
                </div>
                <span style={{ textAlign: 'right', color: '#cbd5e1' }}>
                  {d.failureAttributionPct.toFixed(1)}% (S_T={d.totalEffectSt.toFixed(2)})
                </span>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

const lbl: React.CSSProperties = {
  display: 'inline-flex',
  alignItems: 'center',
  gap: 4,
  color: '#aeb9c8',
  fontSize: 10.5,
  fontFamily: 'monospace',
};
const numInput: React.CSSProperties = {
  width: 58,
  background: '#111926',
  color: '#eceff4',
  border: '1px solid #2b3a4f',
  borderRadius: 4,
  padding: '2px 4px',
  fontSize: 11,
  fontFamily: 'monospace',
};
const selInput: React.CSSProperties = {
  background: '#111926',
  color: '#eceff4',
  border: '1px solid #2b3a4f',
  borderRadius: 4,
  padding: '2px 4px',
  fontSize: 11,
  fontFamily: 'monospace',
};
const miniBtn: React.CSSProperties = {
  background: '#1c2635',
  color: '#eceff4',
  border: '1px solid #3a4a60',
  borderRadius: 6,
  padding: '3px 8px',
  fontSize: 11,
  cursor: 'pointer',
  whiteSpace: 'nowrap',
};
const th: React.CSSProperties = { padding: '4px 6px', fontWeight: 600 };
const td: React.CSSProperties = { padding: '4px 6px' };
