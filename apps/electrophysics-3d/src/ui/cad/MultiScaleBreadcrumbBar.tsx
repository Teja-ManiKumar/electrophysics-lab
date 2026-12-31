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
  activeWorkspace: string;
  drilldown: MultiScaleDrilldownState;
  leftOffsetCss?: string;
  rightOffsetPx?: number;
  compact?: boolean;
  onNavigateLevel: (level: ScaleLevel, opts?: { branch?: ScaleBranch; deviceTrack?: DeviceTrack }) => void;
  onStepUp: () => void;
  onStepDown: () => void;
}

const WORKSPACE_DOMAIN_BADGES: Record<string, { path: string; scale: string; solver: string }> = {
  quantum: { path: 'Cryo / Transmon', scale: '2 mm · 15 mK', solver: 'lindblad-cryo' },
  silicon: { path: 'Wafer / SKY130A Die / MOSFET Stack', scale: '500 µm · 150 nm', solver: 'sky130-thermal' },
  logic: { path: 'Carrier / HDL / Gate Cell', scale: '1.5 µm', solver: 'multi-radix-sta' },
  soc: { path: 'Package / Interposer / RV32+TPU', scale: '5 mm', solver: 'nldm-ibis-soc' },
  board: { path: 'PCB / Power Stage / MCU', scale: '10 mm', solver: 'ipc2221-sipi' },
  multiphysics: { path: 'Coupled DAE / FMI Domain', scale: '7-Domain SI', solver: 'radau-iia5' },
};

export function MultiScaleBreadcrumbBar({
  activeWorkspace,
  drilldown,
  leftOffsetCss = '12px',
  rightOffsetPx = 0,
  compact = false,
  onNavigateLevel,
  onStepUp,
  onStepDown,
}: Props): React.ReactElement {
  const activeIdx = scaleLevelIndex(drilldown.level);
  const [boundaryStatus, setBoundaryStatus] = useState<'CONVERGED' | 'BOUNDARY_STALE'>('BOUNDARY_STALE');
  const [boundaryTelemetry, setBoundaryTelemetry] = useState<string | null>(null);
  const wsContext = WORKSPACE_DOMAIN_BADGES[activeWorkspace] ?? WORKSPACE_DOMAIN_BADGES.quantum;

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
      style={{
        position: 'absolute',
        top: 12,
        left: leftOffsetCss,
        right: Math.max(12, rightOffsetPx + 122),
        display: 'flex',
        justifyContent: compact ? 'flex-start' : 'center',
        pointerEvents: 'none',
        overflow: 'hidden',
        zIndex: 82,
      }}
    >
      <div
        data-testid="multiscale-drilldown-bar"
        className="ep-glass-hud"
        style={{
          pointerEvents: 'auto',
          display: 'flex',
          alignItems: 'center',
          gap: compact ? 3 : 4,
          padding: compact ? '4px 7px' : '4px 9px',
          borderRadius: 8,
          userSelect: 'none',
          maxWidth: '100%',
          overflowX: 'auto',
          overflowY: 'hidden',
          flexWrap: 'nowrap',
          boxSizing: 'border-box',
        }}
      >
        <span
          data-testid="multiscale-workspace-context"
          style={{
            display: 'inline-flex',
            alignItems: 'center',
            gap: 6,
            padding: '2px 8px',
            marginRight: compact ? 2 : 4,
            borderRadius: 5,
            background: 'var(--ep-accent-soft)',
            border: '1px solid var(--ep-accent-border)',
            color: 'var(--ep-accent-text)',
            fontSize: 10.5,
            fontWeight: 600,
            whiteSpace: 'nowrap',
            flexShrink: 0,
          }}
        >
          <span>{compact ? wsContext.path.split(' / ')[0] : wsContext.path}</span>
          {!compact && (
            <span className="ep-mono-num" style={{ color: 'var(--ep-text-secondary)', fontSize: 9.5, fontWeight: 500 }}>
              {wsContext.scale}
            </span>
          )}
        </span>

        <button
          data-testid="drilldown-step-up"
          disabled={activeIdx <= 0}
          onClick={onStepUp}
          title="Zoom Out 1 Scale Level ([)"
          className="ep-mono-num"
          style={{
            background: 'var(--ep-bg-elevated)',
            border: '1px solid var(--ep-border-hairline)',
            color: activeIdx <= 0 ? 'var(--ep-text-muted)' : 'var(--ep-text-primary)',
            borderRadius: 4,
            padding: '2px 6px',
            fontSize: 10.5,
            cursor: activeIdx <= 0 ? 'default' : 'pointer',
            flexShrink: 0,
          }}
        >
          -
        </button>

        {SCALE_LEVELS.map((lvl, idx) => {
          const desc = getScaleDescriptor(lvl, {
            branch: drilldown.branch,
            deviceTrack: drilldown.deviceTrack,
          });
          const active = activeWorkspace !== 'multiphysics' && lvl === drilldown.level;
          return (
            <React.Fragment key={lvl}>
              {idx > 0 && (
                <span style={{ color: 'var(--ep-text-muted)', fontSize: 10, padding: '0 1px', flexShrink: 0 }}>/</span>
              )}
              <button
                data-testid={`drilldown-level-${lvl}`}
                onClick={() => onNavigateLevel(lvl)}
                title={`${desc.label} (${desc.scaleLabel}) — solver: ${desc.solver}`}
                style={{
                  background: active ? 'var(--ep-accent-soft)' : 'transparent',
                  border: active ? '1px solid var(--ep-accent-border)' : '1px solid transparent',
                  color: active ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
                  borderRadius: 4,
                  padding: '2px 6px',
                  fontSize: 10.5,
                  fontWeight: active ? 600 : 500,
                  cursor: 'pointer',
                  display: 'inline-flex',
                  alignItems: 'center',
                  gap: 4,
                  whiteSpace: 'nowrap',
                  flexShrink: 0,
                }}
              >
                <span>{desc.label}</span>
              </button>
            </React.Fragment>
          );
        })}

        <button
          data-testid="drilldown-step-down"
          disabled={activeIdx >= SCALE_LEVELS.length - 1}
          onClick={onStepDown}
          title="Drill Down 1 Scale Level (])"
          className="ep-mono-num"
          style={{
            background: 'var(--ep-bg-elevated)',
            border: '1px solid var(--ep-border-hairline)',
            color: activeIdx >= SCALE_LEVELS.length - 1 ? 'var(--ep-text-muted)' : 'var(--ep-text-primary)',
            borderRadius: 4,
            padding: '2px 6px',
            fontSize: 10.5,
            cursor: activeIdx >= SCALE_LEVELS.length - 1 ? 'default' : 'pointer',
            flexShrink: 0,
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
            borderLeft: '1px solid var(--ep-border-hairline)',
            flexShrink: 0,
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
            className="ep-mono-num"
            style={{
              background: 'var(--ep-bg-elevated)',
              border: '1px solid var(--ep-border-strong)',
              color: 'var(--ep-text-primary)',
              borderRadius: 4,
              padding: '2px 6px',
              fontSize: 9.5,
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
            className="ep-mono-num"
            style={{
              background: 'var(--ep-bg-elevated)',
              border: '1px solid var(--ep-border-strong)',
              color: 'var(--ep-text-primary)',
              borderRadius: 4,
              padding: '2px 6px',
              fontSize: 9.5,
              cursor: 'pointer',
            }}
          >
            {drilldown.deviceTrack === 'transistor' ? 'MOSFET' : 'Gate'}
          </button>

          <button
            data-testid="drilldown-sync-boundary"
            onClick={() => void syncCrossScaleBoundary()}
            title="Run live bidirectional electrical-thermal-timing conservation solve across scales"
            className="ep-mono-num"
            style={{
              background: boundaryStatus === 'CONVERGED' ? 'var(--ep-ok-soft)' : 'var(--ep-warn-soft)',
              border: `1px solid ${boundaryStatus === 'CONVERGED' ? 'var(--ep-ok-border)' : 'var(--ep-warn-border)'}`,
              color: boundaryStatus === 'CONVERGED' ? 'var(--ep-ok)' : 'var(--ep-warn-text)',
              borderRadius: 4,
              padding: '2px 6px',
              fontSize: 9.5,
              cursor: 'pointer',
              whiteSpace: 'nowrap',
            }}
          >
            {boundaryStatus === 'CONVERGED' ? `SYNCED${boundaryTelemetry ? ` (${boundaryTelemetry})` : ''}` : 'Sync Boundary'}
          </button>

          <span
            data-testid="drilldown-continuity-badge"
            className="ep-mono-num"
            title={`Preserved net ${drilldown.activeNetId} -> ${drilldown.mappedNet} (${drilldown.connectedPorts.join(', ')}) · seal ${drilldown.continuitySeal}`}
            style={{
              fontSize: 9.5,
              color: 'var(--ep-ok)',
              whiteSpace: 'nowrap',
            }}
          >
            {drilldown.mappedNet} · {drilldown.railVoltageV.toFixed(2)}V · {wsContext.solver}
          </span>
        </div>
      </div>
    </div>
  );
}
