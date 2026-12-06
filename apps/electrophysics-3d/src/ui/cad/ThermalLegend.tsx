import React from 'react';
import { thermalColorHex } from '../../bays/board/physicsOverlay.mjs';
import { useLiveTelemetry } from '../../engine/liveTelemetry.js';

function hexCss(n: number): string {
  return '#' + (n & 0xffffff).toString(16).padStart(6, '0');
}

const STOPS = [150, 125, 100, 75, 50, 25];
const GRADIENT_CSS = `linear-gradient(to bottom, ${STOPS.map((t) => hexCss(thermalColorHex(t))).join(', ')})`;

/**
 * v7.0 Milestone 3 — Calibrated Ironbow Thermal Colorbar Legend (25°C – 150°C).
 * Mounted in the viewport whenever Thermal Camera (T) is active.
 */
export function ThermalLegend({
  fallbackTempC,
  dockOpen,
}: {
  fallbackTempC?: number;
  dockOpen: boolean;
}): React.ReactElement {
  const live = useLiveTelemetry();
  const tempC = live?.tempC ?? fallbackTempC ?? 25;
  const clamped = Math.max(25, Math.min(150, tempC));
  const topPct = ((150 - clamped) / 125) * 100;
  const hot = tempC >= 105;

  return (
    <div
      data-testid="thermal-colorbar-legend"
      style={{
        position: 'absolute',
        right: 14,
        bottom: dockOpen ? 260 : 18,
        zIndex: 82,
        background: 'rgba(13,18,26,0.9)',
        border: hot ? '1px solid #ef4444' : '1px solid #334155',
        borderRadius: 7,
        padding: '8px 10px',
        color: '#e2e8f0',
        fontFamily: 'monospace',
        fontSize: 10,
        boxShadow: '0 6px 20px rgba(0,0,0,0.4)',
        pointerEvents: 'none',
        userSelect: 'none',
      }}
    >
      <div style={{ fontWeight: 700, color: hot ? '#fca5a5' : '#93c5fd', marginBottom: 6, textAlign: 'center' }}>
        THERMAL °C
      </div>
      <div style={{ display: 'flex', alignItems: 'stretch', gap: 7, height: 130 }}>
        <div
          style={{
            position: 'relative',
            width: 14,
            borderRadius: 3,
            background: GRADIENT_CSS,
            border: '1px solid rgba(255,255,255,0.2)',
          }}
        >
          {/* Live peak temperature marker needle */}
          <div
            style={{
              position: 'absolute',
              left: -3,
              right: -3,
              top: `${topPct}%`,
              height: 2,
              background: '#ffffff',
              boxShadow: '0 0 4px #000',
            }}
          />
        </div>
        <div
          style={{
            display: 'flex',
            flexDirection: 'column',
            justifyContent: 'space-between',
            color: '#94a3b8',
            fontSize: 9.5,
          }}
        >
          <span>150°C</span>
          <span>119°C</span>
          <span>88°C</span>
          <span>56°C</span>
          <span>25°C</span>
        </div>
      </div>
      <div
        style={{
          marginTop: 6,
          paddingTop: 4,
          borderTop: '1px solid #243040',
          textAlign: 'center',
          color: hot ? '#fca5a5' : '#86efac',
          fontWeight: 700,
        }}
      >
        {tempC.toFixed(1)} °C{hot ? ' ⚠' : ''}
      </div>
    </div>
  );
}