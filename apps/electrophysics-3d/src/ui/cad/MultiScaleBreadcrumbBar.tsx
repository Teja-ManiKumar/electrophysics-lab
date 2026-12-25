import React, { useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import {
  SCALE_LEVELS,
  getScaleDescriptor,
  scaleLevelIndex,
  type ScaleLevel,
  type ScaleBranch,
  type DeviceTrack,
  type MultiScaleDrilldownState,
} from '../../bays/cad/multiScaleDrilldownModel.mjs';

interface Props {
  drilldown: MultiScaleDrilldownState;
  onNavigateLevel: (level: ScaleLevel, opts?: { branch?: ScaleBranch; deviceTrack?: DeviceTrack }) => void;
  onStepUp: () => void;
  onStepDown: () => void;
}

export function MultiScaleBreadcrumbBar({
  drilldown,
  onNavigateLevel,
  onStepUp,
  onStepDown,
}: Props): React.ReactElement {
  const activeIdx = scaleLevelIndex(drilldown.level);
  const [boundaryStatus, setBoundaryStatus] = useState<'CONVERGED' | 'BOUNDARY_STALE'>('BOUNDARY_STALE');
  const [boundaryTelemetry, setBoundaryTelemetry] = useState<string | null>(null);

  const syncCrossScaleBoundary = async () => {
    const resp = await kernelClient.dispatch('silicon', {
      kind: 'multiScaleHandoff',
      fromLevel: drilldown.level,
      toLevel: drilldown.level === 'device' ? 'pcb' : 'device',
      canonicalNet: drilldown.activeNetId,
      mappedPorts: drilldown.connectedPorts.length > 0 ? drilldown.connectedPorts : ['U1.VDD'],
      vUpperV: drilldown.railVoltageV,
      tUpperC: drilldown.junctionTempC,
      boundaryRevision: drilldown.seq,
      expectedRevision: drilldown.seq,
    });
    if (resp.admitted && resp.data) {
      setBoundaryStatus('CONVERGED');
      const pW = Number(resp.data.pBoardTotalW ?? 0);
      const tC = Number(resp.data.tLowerC ?? drilldown.junctionTempC);
      setBoundaryTelemetry(`${pW.toFixed(3)}W · ${tC.toFixed(1)}°C`);
    } else {
      setBoundaryStatus('BOUNDARY_STALE');
      setBoundaryTelemetry(resp.reason ?? 'BOUNDARY_STALE');
    }
  };

  return (
    <div
      data-testid="multiscale-drilldown-bar"
      style={{
        position: 'absolute',
        top: 10,
        left: '50%',
        transform: 'translateX(-50%)',
        display: 'flex',
        alignItems: 'center',
        gap: 4,
        padding: '4px 8px',
        borderRadius: 8,
        background: 'rgba(15, 19, 26, 0.90)',
        border: '1px solid rgba(148, 163, 184, 0.22)',
        boxShadow: '0 6px 20px rgba(0, 0, 0, 0.4)',
        zIndex: 86,
        userSelect: 'none',
        maxWidth: 'calc(100% - 80px)',
        flexWrap: 'wrap',
      }}
    >
      <button
        data-testid="drilldown-step-up"
        disabled={activeIdx <= 0}
        onClick={onStepUp}
        title="Zoom Out 1 Scale Level ([)"
        style={{
          background: 'rgba(30,41,59,0.85)',
          border: '1px solid #334155',
          color: activeIdx <= 0 ? '#475569' : '#cbd5e1',
          borderRadius: 5,
          padding: '2px 6px',
          fontSize: 10.5,
          cursor: activeIdx <= 0 ? 'default' : 'pointer',
          fontFamily: 'monospace',
        }}
      >
        -
      </button>

      {SCALE_LEVELS.map((lvl, idx) => {
        const desc = getScaleDescriptor(lvl, {
          branch: drilldown.branch,
          deviceTrack: drilldown.deviceTrack,
        });
        const active = lvl === drilldown.level;
        return (
          <React.Fragment key={lvl}>
            {idx > 0 && (
              <span style={{ color: '#475569', fontSize: 10, padding: '0 1px' }}>/</span>
            )}
            <button
              data-testid={`drilldown-level-${lvl}`}
              onClick={() => onNavigateLevel(lvl)}
              title={`${desc.label} (${desc.scaleLabel}) — solver: ${desc.solver}`}
              style={{
                background: active ? 'rgba(56, 189, 248, 0.22)' : 'transparent',
                border: active ? '1px solid rgba(56, 189, 248, 0.65)' : '1px solid transparent',
                color: active ? '#e0f2fe' : '#94a3b8',
                borderRadius: 5,
                padding: '2px 7px',
                fontSize: 11,
                fontWeight: active ? 600 : 400,
                cursor: 'pointer',
                display: 'inline-flex',
                alignItems: 'center',
                gap: 4,
              }}
            >
              <span>{desc.label}</span>
              <span style={{ fontSize: 9.5, fontFamily: 'monospace', color: active ? '#7dd3fc' : '#64748b' }}>
                {desc.scaleLabel}
              </span>
            </button>
          </React.Fragment>
        );
      })}

      <button
        data-testid="drilldown-step-down"
        disabled={activeIdx >= SCALE_LEVELS.length - 1}
        onClick={onStepDown}
        title="Drill Down 1 Scale Level (])"
        style={{
          background: 'rgba(30,41,59,0.85)',
          border: '1px solid #334155',
          color: activeIdx >= SCALE_LEVELS.length - 1 ? '#475569' : '#cbd5e1',
          borderRadius: 5,
          padding: '2px 6px',
          fontSize: 10.5,
          cursor: activeIdx >= SCALE_LEVELS.length - 1 ? 'default' : 'pointer',
          fontFamily: 'monospace',
        }}
      >
        +
      </button>

      <div
        style={{
          display: 'inline-flex',
          alignItems: 'center',
          gap: 4,
          marginLeft: 4,
          paddingLeft: 6,
          borderLeft: '1px solid rgba(148,163,184,0.2)',
        }}
      >
        <button
          data-testid="drilldown-toggle-branch"
          onClick={() =>
            onNavigateLevel(drilldown.level, {
              branch: drilldown.branch === 'silicon' ? 'quantum' : 'silicon',
            })
          }
          title="Switch Die branch between Silicon CMOS Die and Quantum QPU Die"
          style={{
            background: 'rgba(99, 102, 241, 0.16)',
            border: '1px solid rgba(129, 140, 248, 0.45)',
            color: '#c7d2fe',
            borderRadius: 4,
            padding: '2px 6px',
            fontSize: 10,
            fontFamily: 'monospace',
            cursor: 'pointer',
          }}
        >
          {drilldown.branch === 'silicon' ? 'Si Die' : 'QPU'}
        </button>

        <button
          data-testid="drilldown-toggle-device-track"
          onClick={() =>
            onNavigateLevel('device', {
              deviceTrack: drilldown.deviceTrack === 'transistor' ? 'gate' : 'transistor',
            })
          }
          title="Switch Device level between Transistor 3D Stack and Logic Gate"
          style={{
            background: 'rgba(16, 185, 129, 0.15)',
            border: '1px solid rgba(52, 211, 153, 0.4)',
            color: '#a7f3d0',
            borderRadius: 4,
            padding: '2px 6px',
            fontSize: 10,
            fontFamily: 'monospace',
            cursor: 'pointer',
          }}
        >
          {drilldown.deviceTrack === 'transistor' ? 'MOSFET' : 'Gate'}
        </button>

        <button
          data-testid="drilldown-sync-boundary"
          onClick={() => void syncCrossScaleBoundary()}
          title="Run live bidirectional electrical-thermal-timing conservation solve across scales"
          style={{
            background: boundaryStatus === 'CONVERGED' ? 'rgba(16, 185, 129, 0.2)' : 'rgba(245, 158, 11, 0.2)',
            border: `1px solid ${boundaryStatus === 'CONVERGED' ? '#10b981' : '#f59e0b'}`,
            color: boundaryStatus === 'CONVERGED' ? '#86efac' : '#fde68a',
            borderRadius: 4,
            padding: '2px 6px',
            fontSize: 9.5,
            fontFamily: 'monospace',
            cursor: 'pointer',
            whiteSpace: 'nowrap',
          }}
        >
          {boundaryStatus === 'CONVERGED' ? `SYNCED${boundaryTelemetry ? ` (${boundaryTelemetry})` : ''}` : 'BOUNDARY_STALE · Sync'}
        </button>

        <span
          data-testid="drilldown-continuity-badge"
          title={`Preserved net ${drilldown.activeNetId} -> ${drilldown.mappedNet} (${drilldown.connectedPorts.join(', ')}) · seal ${drilldown.continuitySeal}`}
          style={{
            fontSize: 10,
            fontFamily: 'monospace',
            color: '#86efac',
            whiteSpace: 'nowrap',
          }}
        >
          net:{drilldown.mappedNet} · {drilldown.railVoltageV.toFixed(2)}V · {drilldown.activeSolver}
        </span>
      </div>
    </div>
  );
}