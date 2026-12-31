import React, { useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { YieldReportData } from '../../desktop/contracts.js';

type PresetKey = 'nominal_q4' | 'overvoltage_thermal_fault' | 'uncalibrated_part';

interface Props {
  btnStyle: (active: boolean, accent?: string) => React.CSSProperties;
}

export function YieldBreakdownPanel({ btnStyle }: Props) {
  const [preset, setPreset] = useState<PresetKey>('overvoltage_thermal_fault');
  const [running, setRunning] = useState<boolean>(false);
  const [report, setReport] = useState<YieldReportData | null>(null);
  const [error, setError] = useState<string | null>(null);

  const runReport = async (nextPreset: PresetKey = preset) => {
    setRunning(true);
    setError(null);
    try {
      await kernelClient.init();
      const base = {
        kind: 'yieldReport' as const,
        deviceFamily: 'sky130a' as const,
        trials: 500,
        seed: 2026,
        cornerMode: 'ALL' as const,
        nominalTempC: 30,
        tempSigmaC: 15,
        radix: 4,
      };
      const payload =
        nextPreset === 'nominal_q4'
          ? { ...base, nominalVddV: 1.8, supplyRipple: 'pct_5' as const, minNoiseMarginV: 0.18, maxDelayPs: 120 }
          : nextPreset === 'overvoltage_thermal_fault'
            ? {
                ...base,
                nominalVddV: 1.85,
                supplyRipple: 'pct_10' as const,
                minNoiseMarginV: 0.28,
                maxDelayPs: 80,
                traceTempC: 1100,
                pcbTempC: 270,
                junctionTempC: 210,
                cryoLoadW: 0.015,
              }
            : {
                ...base,
                nominalVddV: 1.8,
                supplyRipple: 'pct_5' as const,
                uncalibratedComponents: ['CUSTOM_UNSEALED_FET_1'],
              };

      const resp = await kernelClient.dispatch('silicon', payload);
      if (!resp.admitted || !resp.data) {
        setReport(null);
        setError(resp.reason ?? 'Yield report refused');
        return;
      }
      setReport(resp.data as unknown as YieldReportData);
    } catch (e) {
      setReport(null);
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setRunning(false);
    }
  };

  const sim = report?.conditionalSimulatedYield;
  const hw = report?.physicalHardwareQualification;

  return (
    <div data-testid="wp93-yield-breakdown">
      <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap', marginBottom: 6 }}>
        {([
          ['nominal_q4', 'Nominal Q4'],
          ['overvoltage_thermal_fault', 'Stress Fault'],
          ['uncalibrated_part', 'Uncalibrated'],
        ] as const).map(([key, label]) => (
          <button
            key={key}
            data-testid={`wp93-preset-${key}`}
            style={btnStyle(preset === key, '#a78bfa')}
            onClick={() => setPreset(key)}
          >
            {label}
          </button>
        ))}
      </div>

      <button
        data-testid="wp93-run-btn"
        disabled={running}
        style={{ ...btnStyle(!running, '#a78bfa'), width: '100%', marginBottom: 8 }}
        onClick={() => void runReport(preset)}
      >
        {running ? 'Aggregating Yield…' : 'Compute Wilson 95% Yield Report'}
      </button>

      {error && (
        <div data-testid="wp93-error" style={{ color: '#fca5a5', fontSize: 11, fontFamily: 'monospace' }}>
          {error}
        </div>
      )}

      {report && sim && hw && (
        <div
          data-testid="wp93-report-card"
          style={{
            background: 'rgba(15,23,36,0.75)',
            border: '1px solid #2a3750',
            borderRadius: 5,
            padding: '7px 8px',
            color: '#eceff4',
            fontSize: 11,
            fontFamily: 'monospace',
            lineHeight: 1.55,
          }}
        >
          <div data-testid="build-success-epistemic-bundle">
            <div data-testid="wp93-yield-status">
              Simulated Build Success:{' '}
              {sim.status === 'CALIBRATED' && sim.buildSuccessPct !== null ? (
                <b>{sim.buildSuccessPct.toFixed(1)}%</b>
              ) : (
                <b style={{ color: '#fbbf24' }}>UNKNOWN</b>
              )}{' '}
              (n={sim.totalTrials})
            </div>
            {sim.status === 'CALIBRATED' &&
              sim.wilson95LowerPct !== null &&
              sim.wilson95UpperPct !== null && (
                <div data-testid="wp93-wilson-ci" style={{ color: '#93c5fd' }}>
                  Wilson 95% CI: [{sim.wilson95LowerPct.toFixed(1)}%, {sim.wilson95UpperPct.toFixed(1)}%] ({sim.passedTrials}/{sim.totalTrials})
                </div>
              )}
            <div style={{ color: '#fcd34d', fontSize: 10 }}>
              Tier: <b>{report.physicsBuildSuccess?.validationTier ?? 'MODEL_PREDICTED_PRE_HARDWARE'}</b> ·{' '}
              {(report.physicsBuildSuccess?.unmodeledRiskDisclosures?.length ?? 2)} unmodeled risk(s)
            </div>
          </div>
          {sim.unknownReason && (
            <div data-testid="wp93-unknown-reason" style={{ color: '#fcd34d', fontSize: 10.5 }}>
              {sim.unknownReason}
            </div>
          )}
          <div
            data-testid="wp93-hw-qual"
            style={{
              marginTop: 4,
              padding: '2px 5px',
              borderRadius: 4,
              background: 'rgba(239,68,68,0.14)',
              border: '1px solid rgba(239,68,68,0.4)',
              color: '#fca5a5',
              fontSize: 10,
            }}
          >
            Hardware Qualification: <b>{hw.status}</b>
          </div>

          {report.rankedFailures.length > 0 && (
            <div data-testid="wp93-ranked-failures" style={{ marginTop: 6 }}>
              <div style={{ color: '#94a3b8', fontSize: 10, marginBottom: 3 }}>RANKED ROOT CAUSES</div>
              {report.rankedFailures.map((f) => (
                <div
                  key={`${f.domain}-${f.componentId}-${f.nodeId}`}
                  data-testid={`wp93-failure-${f.domain}`}
                  style={{
                    borderTop: '1px solid #1e293b',
                    padding: '3px 0',
                    fontSize: 10.5,
                  }}
                >
                  #{f.rank} <b>{f.componentId}</b> ({f.nodeId}) · {f.failingTrials} fails · {f.worstCorner} ·
                  +{f.maxMarginShortfall.toFixed(2)} {f.unit}
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
