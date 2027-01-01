import React, { useEffect, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';

type DeviceId = 'sky130_nfet' | 'sky130_pfet' | 'ihp_nfet' | 'ihp_pmos';

interface SplitMetric {
  split: string;
  pointCount: number;
  peakIdA: number;
  preRmseA: number;
  preNrmsePct: number;
  postRmseA: number;
  postNrmsePct: number;
  postMaxAbsErrA: number;
  postHighFieldRmseA: number | null;
}

interface OverlayPt {
  vgV: number;
  vdV: number;
  measIdUa: number;
  preIdUa: number;
  postIdUa: number;
  split: string;
}

interface DeviceScorecard {
  deviceId: string;
  foundry: string;
  modelName: string;
  license: string;
  envelope: string;
  overfitRatio: number;
  validationTier: string;
  caveat: string;
  splits: SplitMetric[];
  overlayPoints: OverlayPt[];
}

const DEVICES: Array<{ id: DeviceId; label: string }> = [
  { id: 'sky130_nfet', label: 'SKY130 NMOS' },
  { id: 'sky130_pfet', label: 'SKY130 PMOS' },
  { id: 'ihp_nfet', label: 'IHP NMOS' },
  { id: 'ihp_pmos', label: 'IHP PMOS' },
];

export function WaferCalibrationOverlay(): React.ReactElement {
  const [deviceId, setDeviceId] = useState<DeviceId>('sky130_nfet');
  const [card, setCard] = useState<DeviceScorecard | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setBusy(true);
    setError(null);
    void kernelClient
      .init()
      .then(() => kernelClient.dispatch('silicon', { kind: 'siliconWaferCalibration', deviceId }))
      .then((resp) => {
        if (cancelled) return;
        if (resp.admitted && resp.data) {
          const devices = (resp.data as { devices?: DeviceScorecard[] }).devices ?? [];
          setCard(devices[0] ?? null);
        } else {
          setCard(null);
          setError(resp.reason ?? 'wafer calibration refused');
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setCard(null);
          setError(err instanceof Error ? err.message : String(err));
        }
      })
      .finally(() => {
        if (!cancelled) setBusy(false);
      });
    return () => {
      cancelled = true;
    };
  }, [deviceId]);

  const holdout = card?.splits.find((s) => s.split.startsWith('holdout_')) ?? null;
  const pts = card?.overlayPoints ?? [];

  // Build normalized SVG polyline coordinates across real measured-vs-simulated holdout points
  const W = 280;
  const H = 104;
  const PAD = 14;
  const maxAbsY = Math.max(
    1,
    ...pts.map((p) => Math.max(Math.abs(p.measIdUa), Math.abs(p.preIdUa), Math.abs(p.postIdUa))),
  );
  const xOf = (i: number) =>
    pts.length > 1 ? PAD + (i / (pts.length - 1)) * (W - PAD * 2) : W * 0.5;
  const yOf = (val: number) => H - PAD - (Math.abs(val) / maxAbsY) * (H - PAD * 2);

  const preLine = pts.map((p, i) => `${xOf(i).toFixed(1)},${yOf(p.preIdUa).toFixed(1)}`).join(' ');
  const postLine = pts.map((p, i) => `${xOf(i).toFixed(1)},${yOf(p.postIdUa).toFixed(1)}`).join(' ');

  return (
    <div
      data-testid="wafer-calibration-overlay"
      style={{
        marginTop: 8,
        padding: 8,
        borderRadius: 6,
        background: 'var(--ep-bg-elevated)',
        border: '1px solid var(--ep-border-hairline)',
        fontSize: 10.5,
        color: 'var(--ep-text-primary)',
      }}
    >
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 6 }}>
        <span style={{ fontWeight: 700, fontSize: 10, letterSpacing: '0.04em', color: 'var(--ep-text-secondary)' }}>
          WAFER MEASURED VS. SIMULATED (REAL .MDM)
        </span>
        {card && (
          <span
            style={{
              fontSize: 9,
              fontFamily: 'var(--ep-font-mono)',
              padding: '1px 5px',
              borderRadius: 4,
              background:
                card.validationTier === 'HARDWARE_CALIBRATED'
                  ? 'rgba(52, 211, 153, 0.14)'
                  : 'rgba(245, 158, 11, 0.14)',
              border:
                card.validationTier === 'HARDWARE_CALIBRATED'
                  ? '1px solid rgba(52, 211, 153, 0.4)'
                  : '1px solid rgba(245, 158, 11, 0.4)',
              color: card.validationTier === 'HARDWARE_CALIBRATED' ? '#6ee7b7' : '#fcd34d',
            }}
          >
            {card.validationTier === 'HARDWARE_CALIBRATED' ? 'HW_CALIBRATED' : 'MODEL_PREDICTED'}
          </span>
        )}
      </div>

      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(4, 1fr)', gap: 3, marginBottom: 6 }}>
        {DEVICES.map((d) => {
          const active = d.id === deviceId;
          return (
            <button
              key={d.id}
              data-testid={`wafer-profile-${d.id}`}
              onClick={() => setDeviceId(d.id)}
              style={{
                padding: '3px 4px',
                fontSize: 9.2,
                fontWeight: active ? 700 : 500,
                borderRadius: 4,
                cursor: 'pointer',
                background: active ? 'rgba(56, 189, 248, 0.16)' : '#0f1319',
                border: active ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
                color: active ? '#e0f2fe' : 'var(--ep-text-secondary)',
              }}
            >
              {d.label}
            </button>
          );
        })}
      </div>

      {busy && <div style={{ color: 'var(--ep-text-muted)', fontSize: 10 }}>Evaluating wafer holdout…</div>}
      {error && <div style={{ color: '#fca5a5', fontSize: 10 }}>{error}</div>}

      {card && holdout && (
        <>
          <svg
            viewBox={`0 0 ${W} ${H}`}
            style={{
              width: '100%',
              height: 104,
              background: '#0b0d11',
              borderRadius: 4,
              border: '1px solid rgba(255,255,255,0.07)',
              display: 'block',
            }}
          >
            <line x1={PAD} y1={H - PAD} x2={W - PAD} y2={H - PAD} stroke="rgba(255,255,255,0.12)" strokeWidth="1" />
            <line x1={PAD} y1={PAD} x2={PAD} y2={H - PAD} stroke="rgba(255,255,255,0.12)" strokeWidth="1" />
            <polyline fill="none" stroke="#f59e0b" strokeDasharray="3,2" strokeWidth="1.2" points={preLine} opacity="0.8" />
            <polyline fill="none" stroke="#38bdf8" strokeWidth="1.6" points={postLine} />
            {pts.map((p, i) => (
              <circle key={i} cx={xOf(i)} cy={yOf(p.measIdUa)} r="1.8" fill="#eceff4" opacity="0.9" />
            ))}
            <text x={PAD + 4} y={11} fontSize="7.5" fill="#94a3b8" fontFamily="monospace">
              |Id| max {maxAbsY.toFixed(0)} µA · • meas  -- pre  — cal
            </text>
          </svg>

          <div
            style={{
              display: 'grid',
              gridTemplateColumns: 'repeat(3, 1fr)',
              gap: 4,
              marginTop: 6,
              fontFamily: 'var(--ep-font-mono)',
              fontSize: 9.5,
              fontVariantNumeric: 'tabular-nums',
            }}
          >
            <div style={{ background: '#0b0d11', padding: '4px 5px', borderRadius: 4, border: '1px solid var(--ep-border-hairline)' }}>
              <div style={{ color: 'var(--ep-text-muted)', fontSize: 8.5 }}>HOLDOUT NRMSE</div>
              <div style={{ color: '#38bdf8', fontWeight: 700 }}>
                {holdout.preNrmsePct.toFixed(1)}% → {holdout.postNrmsePct.toFixed(2)}%
              </div>
            </div>
            <div style={{ background: '#0b0d11', padding: '4px 5px', borderRadius: 4, border: '1px solid var(--ep-border-hairline)' }}>
              <div style={{ color: 'var(--ep-text-muted)', fontSize: 8.5 }}>RMSE (n={holdout.pointCount})</div>
              <div style={{ color: '#eceff4', fontWeight: 700 }}>{(holdout.postRmseA * 1e6).toFixed(2)} µA</div>
            </div>
            <div style={{ background: '#0b0d11', padding: '4px 5px', borderRadius: 4, border: '1px solid var(--ep-border-hairline)' }}>
              <div style={{ color: 'var(--ep-text-muted)', fontSize: 8.5 }}>OVERFIT</div>
              <div style={{ color: card.overfitRatio <= 2.5 ? '#34d399' : '#fbbf24', fontWeight: 700 }}>
                {card.overfitRatio.toFixed(2)}×
              </div>
            </div>
          </div>

          <div style={{ marginTop: 5, fontSize: 9.2, color: 'var(--ep-text-muted)', lineHeight: 1.35 }}>
            <div>{card.envelope} · {card.license}</div>
            <div style={{ color: '#cbd5e1', marginTop: 2 }}>{card.caveat}</div>
          </div>
        </>
      )}
    </div>
  );
}
