import React, { useEffect, useState } from 'react';

export interface LiveTelemetrySnapshot {
  source: string;
  vddV: number;
  iRailMa: number;
  tempC: number;
  fault: boolean;
  probeNet?: string;
  probeV?: number;
  updatedAt: number;
}

type Listener = (snap: LiveTelemetrySnapshot | null) => void;

let currentSnapshot: LiveTelemetrySnapshot | null = null;
const listeners = new Set<Listener>();

export function publishLiveTelemetry(snap: Omit<LiveTelemetrySnapshot, 'updatedAt'>): void {
  currentSnapshot = { ...snap, updatedAt: Date.now() };
  for (const fn of listeners) fn(currentSnapshot);
}

export function getLiveTelemetrySnapshot(): LiveTelemetrySnapshot | null {
  return currentSnapshot;
}

export function clearLiveTelemetry(): void {
  currentSnapshot = null;
  for (const fn of listeners) fn(null);
}

export function useLiveTelemetry(): LiveTelemetrySnapshot | null {
  const [snap, setSnap] = useState<LiveTelemetrySnapshot | null>(currentSnapshot);
  useEffect(() => {
    listeners.add(setSnap);
    return () => {
      listeners.delete(setSnap);
    };
  }, []);
  return snap;
}

interface LegacyFallback {
  vdd: number;
  iRail: number;
  traceC: number;
  shorted?: boolean;
  melted?: boolean;
}

export function LiveStatusTelemetry({
  fallback,
}: {
  fallback: LegacyFallback | null | undefined;
}): React.ReactElement | null {
  const live = useLiveTelemetry();
  if (!live && !fallback) return null;

  const vdd = live ? live.vddV : fallback!.vdd;
  const iMa = live ? live.iRailMa : Math.abs(fallback!.iRail * 1000);
  const tempC = live ? live.tempC : fallback!.traceC;
  const fault = live ? live.fault : Boolean(fallback?.shorted || fallback?.melted);

  const sep = <span style={{ color: 'var(--ep-border-strong)', userSelect: 'none' }}>|</span>;

  return (
    <span
      className="ep-mono-num"
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 10,
        whiteSpace: 'nowrap',
      }}
    >
      {live && (
        <span style={{ color: 'var(--ep-accent)', fontWeight: 600 }}>[{live.source}]</span>
      )}
      <span>
        <span style={{ color: 'var(--ep-text-muted)' }}>VDD </span>
        <span style={{ color: 'var(--ep-text-primary)' }}>{vdd.toFixed(2)} V</span>
      </span>
      {sep}
      <span>
        <span style={{ color: 'var(--ep-text-muted)' }}>I_rail </span>
        <span style={{ color: 'var(--ep-text-primary)' }}>{iMa.toFixed(1)} mA</span>
      </span>
      {sep}
      <span style={{ color: tempC > 105 ? 'var(--ep-err)' : 'var(--ep-text-secondary)' }}>
        <span style={{ color: tempC > 105 ? 'var(--ep-err)' : 'var(--ep-text-muted)' }}>T_trace </span>
        <span>{tempC.toFixed(1)} °C</span>
      </span>
      {fault && (
        <>
          {sep}
          <span style={{ color: 'var(--ep-err)', fontWeight: 700 }}>FAULT</span>
        </>
      )}
    </span>
  );
}
