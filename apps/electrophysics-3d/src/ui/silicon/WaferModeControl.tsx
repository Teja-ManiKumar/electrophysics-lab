import React, { useEffect, useState } from 'react';
import type { Bay2Foundry, SiliconViewMode, SiliconViewState } from '../../bays/bay2Foundry.js';

interface WaferModeControlProps {
  getBay2: () => Bay2Foundry | undefined;
  btnStyle: (active: boolean, accent?: string) => React.CSSProperties;
}

const MODES: Array<{ id: SiliconViewMode; label: string }> = [
  { id: 'wafer', label: 'Wafer Bench' },
  { id: 'q4-stack', label: 'Q4 Cell Stack' },
];

export function WaferModeControl({ getBay2, btnStyle }: WaferModeControlProps): React.ReactElement {
  const [view, setView] = useState<SiliconViewState>(() => {
    const bay = getBay2();
    return bay
      ? bay.getViewState()
      : {
          mode: 'wafer',
          q4Mounted: false,
          scaleTransform: {
            units: 'um',
            sceneUnitsPerUm: 1,
            origin: [0, 0, 0],
            verticalExaggeration: 3,
            substrateClipUm: 2.72,
            substrateTrueThicknessUm: 525,
            source: 'data/cad-specs/01_sky130_primitives_geometry.json',
          },
          probeContactCount: 3,
          savedCameraPose: false,
        };
  });

  useEffect(() => {
    const bay = getBay2();
    if (!bay) return;
    setView(bay.getViewState());
    return bay.onViewModeChange((next) => setView(next));
  }, [getBay2]);

  const selectMode = (mode: SiliconViewMode) => {
    const bay = getBay2();
    if (!bay) return;
    setView(bay.setViewMode(mode));
  };

  return (
    <div data-testid="silicon-view-mode-control" role="group" aria-label="Silicon CAD view mode">
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
        {MODES.map((m) => (
          <button
            key={m.id}
            type="button"
            data-testid={`silicon-mode-${m.id}`}
            aria-pressed={view.mode === m.id}
            style={btnStyle(view.mode === m.id, '#ffc107')}
            onClick={() => selectMode(m.id)}
          >
            {m.label}
          </button>
        ))}
      </div>
      <div
        data-testid="silicon-mode-status"
        style={{ color: '#8fa0b4', fontSize: 10.5, fontFamily: 'monospace', marginTop: 6 }}
      >
        {view.mode === 'wafer'
          ? `Wafer Bench · cm/mm fixture scale · ${view.probeContactCount} probes seated`
          : `Q4 Cell Stack · 1 unit = 1 µm · ×${view.scaleTransform.verticalExaggeration} films · 12 SKY130A layers`}
      </div>
    </div>
  );
}
