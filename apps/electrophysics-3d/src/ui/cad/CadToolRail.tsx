import React from 'react';

interface Props {
  activeTool: 'select' | 'place' | 'wire' | 'probe';
  onSelectTool: (tool: 'select' | 'place' | 'wire' | 'probe') => void;
  peelActive: boolean;
  onTogglePeel: () => void;
  thermalActive: boolean;
  onToggleThermal: () => void;
  orthoActive: boolean;
  onToggleOrtho: () => void;
  inspectorOpen: boolean;
  onToggleInspector: () => void;
  dockOpen: boolean;
  onToggleInstruments: () => void;
}

function RailButton({
  active,
  title,
  shortcut,
  testId,
  onClick,
  children,
}: {
  active?: boolean;
  title: string;
  shortcut?: string;
  testId?: string;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      data-testid={testId}
      onClick={onClick}
      title={title}
      style={{
        position: 'relative',
        width: 34,
        height: 34,
        borderRadius: 'var(--ep-radius-md)',
        border: active ? '1px solid var(--ep-accent-border)' : '1px solid transparent',
        background: active ? 'var(--ep-accent-soft)' : 'transparent',
        color: active ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        cursor: 'pointer',
        padding: 0,
      }}
    >
      {children}
      {shortcut && (
        <span
          className="ep-mono-num"
          style={{
            position: 'absolute',
            right: 2,
            bottom: 1,
            fontSize: 8.5,
            color: active ? 'var(--ep-accent)' : 'var(--ep-text-muted)',
            lineHeight: 1,
          }}
        >
          {shortcut}
        </span>
      )}
    </button>
  );
}

export function CadToolRail(props: Props): React.ReactElement {
  return (
    <aside
      data-testid="cad-tool-rail"
      style={{
        width: 46,
        flexShrink: 0,
        background: 'var(--ep-bg-panel)',
        borderRight: '1px solid var(--ep-border-hairline)',
        display: 'flex',
        flexDirection: 'column',
        alignItems: 'center',
        padding: '8px 0',
        gap: 4,
        zIndex: 145,
        userSelect: 'none',
      }}
    >
      <RailButton
        active={props.activeTool === 'select'}
        title="Select / Orbit [V]"
        shortcut="V"
        testId="rail-tool-select"
        onClick={() => props.onSelectTool('select')}
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <path d="M5 3l14 9-7 1.5L9.5 21 5 3z" />
        </svg>
      </RailButton>

      <RailButton
        active={props.activeTool === 'place'}
        title="Place Component [C]"
        shortcut="C"
        testId="rail-tool-place"
        onClick={() => props.onSelectTool('place')}
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <rect x="6" y="6" width="12" height="12" rx="2" />
          <path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4" />
        </svg>
      </RailButton>

      <RailButton
        active={props.activeTool === 'wire'}
        title="Route Wire / Trace [W]"
        shortcut="W"
        testId="rail-tool-wire"
        onClick={() => props.onSelectTool('wire')}
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <circle cx="5" cy="19" r="2.5" />
          <circle cx="19" cy="5" r="2.5" />
          <path d="M7.5 19H12V5h4.5" />
        </svg>
      </RailButton>

      <RailButton
        active={props.activeTool === 'probe'}
        title="Live Voltage / Net Probe [P]"
        shortcut="P"
        testId="rail-tool-probe"
        onClick={() => props.onSelectTool('probe')}
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <path d="M14 4l6 6-10 10H4v-6L14 4z" />
          <path d="M12 6l6 6" />
        </svg>
      </RailButton>

      <div style={{ width: 24, height: 1, background: 'var(--ep-border-hairline)', margin: '4px 0' }} />

      <RailButton
        active={props.peelActive}
        title="Layer Peel / Exploded View [L]"
        shortcut="L"
        onClick={props.onTogglePeel}
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <polygon points="12 2 2 7 12 12 22 7 12 2" />
          <polyline points="2 12 12 17 22 12" />
          <polyline points="2 17 12 22 22 17" />
        </svg>
      </RailButton>

      <RailButton
        active={props.thermalActive}
        title="Thermal Camera Overlay [T]"
        shortcut="T"
        onClick={props.onToggleThermal}
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <path d="M14 14.76V3.5a2.5 2.5 0 0 0-5 0v11.26a4.5 4.5 0 1 0 5 0z" />
        </svg>
      </RailButton>

      <RailButton
        active={props.orthoActive}
        title={props.orthoActive ? 'Orthographic View [O]' : 'Perspective View [O]'}
        shortcut="O"
        onClick={props.onToggleOrtho}
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <path d="M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z" />
        </svg>
      </RailButton>

      <div style={{ width: 24, height: 1, background: 'var(--ep-border-hairline)', margin: '4px 0' }} />

      <RailButton
        active={props.dockOpen}
        title="Instruments & Multi-Physics Studio Dock"
        testId="toggle-instruments-dock"
        onClick={props.onToggleInstruments}
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <rect x="2" y="4" width="20" height="16" rx="2" />
          <polyline points="5 13 8 13 10 8 13 16 15 12 19 12" />
        </svg>
      </RailButton>

      <RailButton
        active={props.inspectorOpen}
        title="Properties & Workspace Inspector"
        testId="toggle-properties-inspector"
        onClick={props.onToggleInspector}
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <rect x="3" y="3" width="18" height="18" rx="2" />
          <line x1="15" y1="3" x2="15" y2="21" />
        </svg>
      </RailButton>
    </aside>
  );
}
