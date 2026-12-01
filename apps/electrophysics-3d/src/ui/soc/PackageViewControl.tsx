import React, { useEffect, useState } from 'react';
import type { Bay3Soc, PackageViewMode, PackageViewState } from '../../bays/bay3Soc.js';

interface PackageViewControlProps {
  getBay3: () => Bay3Soc | undefined;
  btnStyle: (active: boolean, accent?: string) => React.CSSProperties;
}

const MODES: Array<{ id: PackageViewMode; label: string }> = [
  { id: 'closed', label: 'Closed' },
  { id: 'cutaway', label: 'Cutaway' },
  { id: 'exploded', label: 'Exploded' },
];

export function PackageViewControl({ getBay3, btnStyle }: PackageViewControlProps): React.ReactElement {
  const [view, setView] = useState<PackageViewState>(() => {
    const bay = getBay3();
    return bay
      ? bay.getPackageViewState()
      : {
          mode: 'cutaway',
          lidY: 2.35,
          targetLidY: 2.35,
          explodeFactor: 0,
          transitionComplete: true,
          dieVisible: true,
          tolerance: 0.005,
        };
  });

  useEffect(() => {
    const bay = getBay3();
    if (!bay) return;
    setView(bay.getPackageViewState());
    return bay.onPackageViewChange((next) => setView(next));
  }, [getBay3]);

  const selectMode = (mode: PackageViewMode) => {
    const bay = getBay3();
    if (!bay) return;
    setView(bay.setPackageViewMode(mode));
  };

  return (
    <div data-testid="soc-package-view-control" style={{ marginBottom: 10 }}>
      <div style={{ color: '#aeb9c8', fontSize: 11, marginBottom: 6 }}>
        Brushed-aluminum IHS view
      </div>
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
        {MODES.map((m) => (
          <button
            key={m.id}
            data-testid={`soc-view-${m.id}`}
            aria-pressed={view.mode === m.id}
            style={btnStyle(view.mode === m.id, '#62d0ff')}
            onClick={() => selectMode(m.id)}
          >
            {m.label}
          </button>
        ))}
      </div>
      <div
        data-testid="soc-package-view-status"
        style={{ color: '#8fa0b4', fontSize: 10.5, fontFamily: 'monospace', marginTop: 6 }}
      >
        mode: {view.mode} · lid y={view.lidY.toFixed(2)} mm · {view.dieVisible ? 'die visible' : 'die covered'} ·{' '}
        {view.transitionComplete ? 'settled' : 'moving'}
      </div>
    </div>
  );
}
