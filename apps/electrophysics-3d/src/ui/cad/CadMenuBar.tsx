import React, { useEffect, useRef, useState } from 'react';
import type { QualityLevel } from '../../engine/renderer.js';

export interface WorkspaceTabItem {
  id: string;
  name: string;
}

interface Props {
  workspaces: readonly WorkspaceTabItem[];
  activeWorkspace: string;
  onSelectWorkspace: (id: string) => void;
  playing: boolean;
  onTogglePlay: () => void;
  onStep: () => void;
  onReset: () => void;
  onSave: () => void;
  onOpen: () => void;
  peelMode: string;
  onTogglePeel: () => void;
  thermalView: boolean;
  onToggleThermal: () => void;
  ortho: boolean;
  onToggleOrtho: () => void;
  inspectorOpen: boolean;
  onToggleInspector: () => void;
  dockOpen: boolean;
  onOpenDockTab: (tab: 'oscilloscope' | 'logic' | 'confidence' | 'v6studio') => void;
  graphicsPreset: QualityLevel;
  onChangePreset: (level: QualityLevel) => void;
  fps: number;
  kernelLabel: string;
  kernelTone: 'ok' | 'warn' | 'err' | 'muted';
  kernelTitle: string;
  integrityText: string;
  integrityOk: boolean;
  bannerText: string | null;
  recorderSlot: React.ReactNode;
  academySlot: React.ReactNode;
}

const SHORT_TAB_NAMES: Record<string, string> = {
  quantum: 'Quantum',
  silicon: 'Silicon CAD',
  logic: 'Logic & ICs',
  soc: 'SoC',
  board: 'Board Lab',
  library: 'Library',
};

const menuBtnStyle: React.CSSProperties = {
  background: 'transparent',
  color: '#cbd5e1',
  border: '1px solid transparent',
  borderRadius: 4,
  padding: '2px 7px',
  fontSize: 11.5,
  cursor: 'pointer',
  height: 24,
};

const dropdownStyle: React.CSSProperties = {
  position: 'absolute',
  top: 28,
  left: 0,
  minWidth: 210,
  background: '#141922',
  border: '1px solid #334155',
  borderRadius: 6,
  padding: 4,
  boxShadow: '0 10px 28px rgba(0,0,0,0.55)',
  zIndex: 300,
  display: 'flex',
  flexDirection: 'column',
  gap: 2,
};

const menuItemStyle: React.CSSProperties = {
  display: 'flex',
  justifyContent: 'space-between',
  alignItems: 'center',
  width: '100%',
  background: 'transparent',
  color: '#e2e8f0',
  border: 'none',
  borderRadius: 4,
  padding: '5px 8px',
  fontSize: 11.5,
  textAlign: 'left',
  cursor: 'pointer',
};

const transportBtn: React.CSSProperties = {
  background: '#1a222e',
  color: '#e2e8f0',
  border: '1px solid #334155',
  borderRadius: 5,
  padding: '2px 8px',
  fontSize: 11.5,
  height: 24,
  cursor: 'pointer',
  display: 'inline-flex',
  alignItems: 'center',
  gap: 4,
  flexShrink: 0,
};

export function CadMenuBar(props: Props): React.ReactElement {
  const [openMenu, setOpenMenu] = useState<'file' | 'view' | 'sim' | null>(null);
  const barRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onDocClick = (e: MouseEvent) => {
      if (barRef.current && !barRef.current.contains(e.target as Node)) {
        setOpenMenu(null);
      }
    };
    window.addEventListener('mousedown', onDocClick);
    return () => window.removeEventListener('mousedown', onDocClick);
  }, []);

  const runAndClose = (fn: () => void) => {
    setOpenMenu(null);
    fn();
  };

  const kernelColor =
    props.kernelTone === 'err'
      ? '#f07a4f'
      : props.kernelTone === 'warn'
        ? '#f0c94f'
        : props.kernelTone === 'ok'
          ? '#8ef0b2'
          : '#8fa0b4';

  return (
    <header
      ref={barRef}
      data-testid="cad-menu-bar"
      style={{
        height: 36,
        flexShrink: 0,
        background: '#11161e',
        borderBottom: '1px solid #263040',
        display: 'flex',
        alignItems: 'center',
        gap: 6,
        padding: '0 8px',
        zIndex: 160,
        userSelect: 'none',
      }}
    >
      {/* Brand mark */}
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 5,
          paddingRight: 6,
          borderRight: '1px solid #263040',
          flexShrink: 0,
        }}
        title="Electrophysics Lab CAD Workbench v11.0"
      >
        <span
          style={{
            display: 'inline-flex',
            alignItems: 'center',
            justifyContent: 'center',
            width: 20,
            height: 20,
            borderRadius: 4,
            background: 'linear-gradient(135deg, #3b82f6, #1d4ed8)',
            color: '#f8fafc',
            fontWeight: 700,
            fontSize: 10,
            fontFamily: 'monospace',
          }}
        >
          EP
        </span>
      </div>

      {/* Native-style Menus */}
      <div style={{ display: 'flex', alignItems: 'center', gap: 1, position: 'relative', flexShrink: 0 }}>
        <div style={{ position: 'relative' }}>
          <button
            style={{ ...menuBtnStyle, background: openMenu === 'file' ? '#1e293b' : 'transparent' }}
            onClick={() => setOpenMenu(openMenu === 'file' ? null : 'file')}
          >
            File
          </button>
          {openMenu === 'file' && (
            <div style={dropdownStyle}>
              <button style={menuItemStyle} onClick={() => runAndClose(props.onSave)}>
                <span>Save Project (.eplab)</span>
                <span style={{ color: '#64748b', fontSize: 10 }}>SHA-256</span>
              </button>
              <button style={menuItemStyle} onClick={() => runAndClose(props.onOpen)}>
                <span>Open Project (.eplab)</span>
                <span style={{ color: '#64748b', fontSize: 10 }}>Verify</span>
              </button>
              <div style={{ height: 1, background: '#263040', margin: '2px 0' }} />
              <button style={menuItemStyle} onClick={() => runAndClose(props.onReset)}>
                <span>Reset Simulation State</span>
              </button>
            </div>
          )}
        </div>

        <div style={{ position: 'relative' }}>
          <button
            style={{ ...menuBtnStyle, background: openMenu === 'view' ? '#1e293b' : 'transparent' }}
            onClick={() => setOpenMenu(openMenu === 'view' ? null : 'view')}
          >
            View
          </button>
          {openMenu === 'view' && (
            <div style={dropdownStyle}>
              <button style={menuItemStyle} onClick={() => runAndClose(props.onToggleInspector)}>
                <span>Properties Inspector</span>
                <span style={{ color: '#7dd3fc', fontSize: 10 }}>{props.inspectorOpen ? 'ON' : 'OFF'}</span>
              </button>
              <button style={menuItemStyle} onClick={() => runAndClose(props.onToggleThermal)}>
                <span>Thermal Overlay</span>
                <span style={{ color: '#64748b', fontSize: 10 }}>{props.thermalView ? 'ON · T' : 'T'}</span>
              </button>
              <button style={menuItemStyle} onClick={() => runAndClose(props.onTogglePeel)}>
                <span>Layer Peel</span>
                <span style={{ color: '#64748b', fontSize: 10 }}>{props.peelMode === 'exploded' ? 'ON · L' : 'L'}</span>
              </button>
              <button style={menuItemStyle} onClick={() => runAndClose(props.onToggleOrtho)}>
                <span>Projection: {props.ortho ? 'Ortho' : 'Persp'}</span>
                <span style={{ color: '#64748b', fontSize: 10 }}>O</span>
              </button>
              <div style={{ height: 1, background: '#263040', margin: '2px 0' }} />
              <div style={{ padding: '4px 8px', display: 'flex', justifyContent: 'space-between', alignItems: 'center', fontSize: 11, color: '#94a3b8' }}>
                <span>Graphics</span>
                <div style={{ display: 'flex', gap: 3 }}>
                  {(['ultra', 'high', 'medium', 'low'] as const).map((q) => (
                    <button
                      key={q}
                      onClick={() => runAndClose(() => props.onChangePreset(q))}
                      style={{
                        background: props.graphicsPreset === q ? '#2e6ea6' : '#1e293b',
                        color: '#e2e8f0',
                        border: 'none',
                        borderRadius: 3,
                        padding: '1px 5px',
                        fontSize: 10,
                        cursor: 'pointer',
                        textTransform: 'uppercase',
                      }}
                    >
                      {q[0]}
                    </button>
                  ))}
                </div>
              </div>
            </div>
          )}
        </div>

        <div style={{ position: 'relative' }}>
          <button
            style={{ ...menuBtnStyle, background: openMenu === 'sim' ? '#1e293b' : 'transparent' }}
            onClick={() => setOpenMenu(openMenu === 'sim' ? null : 'sim')}
          >
            Simulate
          </button>
          {openMenu === 'sim' && (
            <div style={dropdownStyle}>
              <button style={menuItemStyle} onClick={() => runAndClose(props.onTogglePlay)}>
                <span>{props.playing ? 'Pause Kernel' : 'Run Kernel'}</span>
                <span style={{ color: '#64748b', fontSize: 10 }}>Space</span>
              </button>
              <button style={menuItemStyle} onClick={() => runAndClose(props.onStep)}>
                <span>Single Step</span>
                <span style={{ color: '#64748b', fontSize: 10 }}>.</span>
              </button>
              <div style={{ height: 1, background: '#263040', margin: '2px 0' }} />
              <button style={menuItemStyle} onClick={() => runAndClose(() => props.onOpenDockTab('v6studio'))}>
                <span>Multi-Physics Studio</span>
                <span style={{ color: '#7dd3fc', fontSize: 10 }}>v6/v7</span>
              </button>
              <button style={menuItemStyle} onClick={() => runAndClose(() => props.onOpenDockTab('oscilloscope'))}>
                <span>Oscilloscope</span>
              </button>
              <button style={menuItemStyle} onClick={() => runAndClose(() => props.onOpenDockTab('logic'))}>
                <span>Logic Analyzer</span>
              </button>
              <button style={menuItemStyle} onClick={() => runAndClose(() => props.onOpenDockTab('confidence'))}>
                <span>Build Confidence %</span>
              </button>
            </div>
          )}
        </div>
      </div>

      <span style={{ width: 1, height: 18, background: '#263040', flexShrink: 0 }} />

      {/* Clean Tab-Style Workspace Switcher */}
      <nav style={{ display: 'flex', alignItems: 'center', gap: 2, height: '100%', flexShrink: 0 }}>
        {props.workspaces.map((w) => {
          const active = props.activeWorkspace === w.id;
          return (
            <button
              key={w.id}
              data-testid={`workspace-tab-${w.id}`}
              onClick={() => props.onSelectWorkspace(w.id)}
              style={{
                height: '100%',
                background: active ? 'rgba(59,130,246,0.13)' : 'transparent',
                color: active ? '#f8fafc' : '#94a3b8',
                border: 'none',
                borderBottom: active ? '2px solid #3b82f6' : '2px solid transparent',
                borderRadius: 0,
                boxShadow: 'none',
                padding: '0 11px',
                cursor: 'pointer',
                fontSize: 12,
                fontWeight: active ? 600 : 500,
                whiteSpace: 'nowrap',
              }}
              title={`Workspace: ${w.name}`}
            >
              {SHORT_TAB_NAMES[w.id] ?? w.name}
            </button>
          );
        })}
      </nav>

      {/* Toast Banner */}
      {props.bannerText && (
        <span
          data-testid="project-toast"
          style={{
            marginLeft: 6,
            maxWidth: 260,
            overflow: 'hidden',
            textOverflow: 'ellipsis',
            whiteSpace: 'nowrap',
            color: /refused|failed|mismatch/i.test(props.bannerText) ? '#f07a4f' : '#8ef0b2',
            fontSize: 11,
            fontFamily: 'monospace',
          }}
          title={props.bannerText}
        >
          {props.bannerText}
        </span>
      )}

      <div style={{ flex: 1, minWidth: 8 }} />

      {/* Right-aligned Simulation Transport & Live Badges */}
      <div style={{ display: 'flex', alignItems: 'center', gap: 5, flexShrink: 0 }}>
        <button
          data-testid="command-palette-trigger"
          onClick={() => window.dispatchEvent(new CustomEvent('ep:toggle-command-palette'))}
          style={{
            ...transportBtn,
            background: '#0c1017',
            borderColor: 'rgba(148,163,184,0.22)',
            color: '#94a3b8',
            display: 'inline-flex',
            alignItems: 'center',
            gap: 5,
            padding: '2px 7px',
          }}
          title="Open Command Palette [Ctrl+K]"
        >
          <span>Search</span>
          <kbd style={{ fontSize: 9.5, fontFamily: 'monospace', color: '#cbd5e1', background: '#1b2230', border: '1px solid rgba(148,163,184,0.22)', borderRadius: 3, padding: '0 4px' }}>Ctrl+K</kbd>
        </button>
        <button
          style={{
            ...transportBtn,
            background: props.playing ? 'rgba(34,197,94,0.16)' : '#1a222e',
            borderColor: props.playing ? 'rgba(34,197,94,0.45)' : '#334155',
            color: props.playing ? '#86efac' : '#e2e8f0',
          }}
          onClick={props.onTogglePlay}
          title="Run / Pause Simulation [Space]"
        >
          {props.playing ? '⏸ Pause' : '▶ Run'}
        </button>
        <button style={transportBtn} onClick={props.onStep} title="Step One Tick [.]">
          ⏭
        </button>
        <button style={transportBtn} onClick={props.onReset} title="Reset Simulation">
          ↺
        </button>

        <span style={{ width: 1, height: 18, background: '#263040' }} />

        <button style={transportBtn} onClick={props.onSave} title="Save .eplab (SHA-256 sealed)">
          Save
        </button>
        <button style={transportBtn} onClick={props.onOpen} title="Open .eplab (fail-closed)">
          Open
        </button>

        {props.recorderSlot}
        {props.academySlot}

        <span style={{ width: 1, height: 18, background: '#263040' }} />

        <span
          style={{
            color: props.fps >= 55 ? '#8ef0b2' : props.fps >= 38 ? '#f0c94f' : '#f07a4f',
            fontWeight: 700,
            fontSize: 11,
            fontFamily: 'monospace',
            fontVariantNumeric: 'tabular-nums',
            whiteSpace: 'nowrap',
          }}
          title="Viewport Frame Rate"
        >
          {props.fps} FPS
        </span>
        <span
          data-testid="kernel-status-badge"
          title={props.kernelTitle}
          style={{
            color: kernelColor,
            fontSize: 10.5,
            fontFamily: 'monospace',
            fontWeight: 700,
            padding: '2px 6px',
            borderRadius: 4,
            border: '1px solid #2b3544',
            background: '#161c26',
            whiteSpace: 'nowrap',
          }}
        >
          {props.kernelLabel}
        </span>
        <span
          data-testid="vault-integrity-pill"
          style={{
            color: props.integrityOk ? '#8ef0b2' : '#f07a4f',
            fontSize: 10.5,
            fontFamily: 'monospace',
            whiteSpace: 'nowrap',
          }}
          title="Reference Vault SHA-256 Integrity"
        >
          {props.integrityText}
        </span>
      </div>
    </header>
  );
}