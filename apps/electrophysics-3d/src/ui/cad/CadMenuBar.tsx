import React, { useEffect, useRef, useState } from 'react';
import type { QualityLevel } from '../../engine/renderer.js';
import epLogo from '../../assets/ep-logo.png';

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
  activeProjectName?: string | null;
  activeProjectSha?: string | null;
  recorderSlot: React.ReactNode;
  academySlot: React.ReactNode;
}

interface TauriCurrentWindow {
  minimize: () => Promise<void>;
  toggleMaximize: () => Promise<void>;
  close: () => Promise<void>;
}

function getTauriWindow(): TauriCurrentWindow | null {
  if (typeof window === 'undefined') return null;
  const g = window as unknown as {
    __TAURI__?: { window?: { getCurrentWindow?: () => TauriCurrentWindow } };
  };
  return g.__TAURI__?.window?.getCurrentWindow?.() ?? null;
}

const SHORT_TAB_NAMES: Record<string, string> = {
  quantum: 'Quantum',
  silicon: 'Silicon CAD',
  logic: 'Logic & ICs',
  soc: 'SoC',
  board: 'Board Lab',
  multiphysics: 'Multiphysics',
  library: 'Library',
};

const menuBtnStyle: React.CSSProperties = {
  background: 'transparent',
  color: 'var(--ep-text-secondary)',
  border: 'none',
  borderRadius: 'var(--ep-radius-sm)',
  padding: '0 7px',
  fontSize: 11.5,
  fontFamily: 'var(--ep-font-sans)',
  cursor: 'pointer',
  height: 24,
  display: 'inline-flex',
  alignItems: 'center',
};

const dropdownStyle: React.CSSProperties = {
  position: 'absolute',
  top: 28,
  left: 0,
  minWidth: 224,
  background: 'var(--ep-bg-elevated)',
  border: '1px solid var(--ep-border-strong)',
  borderRadius: 'var(--ep-radius-md)',
  padding: 4,
  boxShadow: '0 14px 34px rgba(0,0,0,0.62)',
  zIndex: 350,
  display: 'flex',
  flexDirection: 'column',
  gap: 1,
};

const menuItemStyle: React.CSSProperties = {
  display: 'flex',
  justifyContent: 'space-between',
  alignItems: 'center',
  width: '100%',
  background: 'transparent',
  color: 'var(--ep-text-primary)',
  border: 'none',
  borderRadius: 'var(--ep-radius-sm)',
  padding: '5px 8px',
  fontSize: 11.5,
  fontFamily: 'var(--ep-font-sans)',
  textAlign: 'left',
  cursor: 'pointer',
};

const ribbonBtnStyle = (active = false): React.CSSProperties => ({
  background: active ? 'var(--ep-accent-soft)' : 'transparent',
  color: active ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
  border: active ? '1px solid var(--ep-accent-border)' : '1px solid transparent',
  borderRadius: 'var(--ep-radius-sm)',
  padding: '0 8px',
  fontSize: 11.5,
  fontFamily: 'var(--ep-font-sans)',
  fontWeight: active ? 600 : 500,
  height: 24,
  cursor: 'pointer',
  display: 'inline-flex',
  alignItems: 'center',
  gap: 5,
  flexShrink: 0,
  whiteSpace: 'nowrap',
});

const sepStyle: React.CSSProperties = {
  width: 1,
  height: 16,
  background: 'var(--ep-border-hairline)',
  flexShrink: 0,
  margin: '0 2px',
};

export function CadMenuBar(props: Props): React.ReactElement {
  const [openMenu, setOpenMenu] = useState<'file' | 'view' | 'sim' | null>(null);
  const barRef = useRef<HTMLDivElement>(null);
  const isTauriDesktop = Boolean(getTauriWindow());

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
      ? 'var(--ep-err)'
      : props.kernelTone === 'warn'
        ? 'var(--ep-warn)'
        : props.kernelTone === 'ok'
          ? 'var(--ep-ok)'
          : 'var(--ep-text-secondary)';

  return (
    <header
      ref={barRef}
      data-testid="cad-menu-bar"
      style={{
        flexShrink: 0,
        display: 'flex',
        flexDirection: 'column',
        background: 'var(--ep-bg-void)',
        borderBottom: '1px solid var(--ep-border-hairline)',
        zIndex: 160,
        userSelect: 'none',
        fontFamily: 'var(--ep-font-sans)',
      }}
    >
      {/* TIER 1: 34px Frameless Caption Bar (Brand + Menus + Workspace Tabs + Window Controls) */}
      <div
        style={{
          height: 34,
          display: 'flex',
          alignItems: 'center',
          paddingLeft: 9,
          paddingRight: isTauriDesktop ? 0 : 9,
          background: 'var(--ep-bg-void)',
          borderBottom: '1px solid var(--ep-border-hairline)',
          gap: 4,
        }}
      >
        {/* App Brand Identity */}
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: 7,
            paddingRight: 8,
            flexShrink: 0,
          }}
          title="Electrophysics Lab — CAD Workbench"
        >
          <img
            src={epLogo}
            alt="Electrophysics Lab"
            width={22}
            height={22}
            draggable={false}
            style={{
              width: 22,
              height: 22,
              borderRadius: 5,
              display: 'block',
              flexShrink: 0,
            }}
          />
          <span
            style={{
              fontSize: 12,
              fontWeight: 600,
              letterSpacing: '-0.01em',
              color: 'var(--ep-text-primary)',
              whiteSpace: 'nowrap',
            }}
          >
            Electrophysics Lab
          </span>
        </div>

        <span style={sepStyle} />

        {/* Native-Style Application Menus */}
        <div style={{ display: 'flex', alignItems: 'center', gap: 1, position: 'relative', flexShrink: 0 }}>
          <div style={{ position: 'relative' }}>
            <button
              className="cad-flat-btn"
              style={{
                ...menuBtnStyle,
                color: openMenu === 'file' ? 'var(--ep-text-primary)' : 'var(--ep-text-secondary)',
                background: openMenu === 'file' ? 'var(--ep-bg-elevated)' : 'transparent',
              }}
              onClick={() => setOpenMenu(openMenu === 'file' ? null : 'file')}
            >
              File
            </button>
            {openMenu === 'file' && (
              <div style={dropdownStyle}>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(props.onSave)}>
                  <span>Save Project (.eplab)</span>
                  <span className="ep-mono-num" style={{ color: 'var(--ep-text-muted)', fontSize: 10 }}>SHA-256</span>
                </button>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(props.onOpen)}>
                  <span>Open Project (.eplab)</span>
                  <span style={{ color: 'var(--ep-text-muted)', fontSize: 10 }}>Verify</span>
                </button>
                <div style={{ height: 1, background: 'var(--ep-border-hairline)', margin: '3px 0' }} />
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(props.onReset)}>
                  <span>Reset Simulation State</span>
                </button>
              </div>
            )}
          </div>

          <div style={{ position: 'relative' }}>
            <button
              className="cad-flat-btn"
              style={{
                ...menuBtnStyle,
                color: openMenu === 'view' ? 'var(--ep-text-primary)' : 'var(--ep-text-secondary)',
                background: openMenu === 'view' ? 'var(--ep-bg-elevated)' : 'transparent',
              }}
              onClick={() => setOpenMenu(openMenu === 'view' ? null : 'view')}
            >
              View
            </button>
            {openMenu === 'view' && (
              <div style={dropdownStyle}>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(props.onToggleInspector)}>
                  <span>Properties Inspector</span>
                  <span className="ep-mono-num" style={{ color: 'var(--ep-accent)', fontSize: 10 }}>{props.inspectorOpen ? 'ON' : 'OFF'}</span>
                </button>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(props.onToggleThermal)}>
                  <span>Thermal Overlay</span>
                  <span className="ep-mono-num" style={{ color: 'var(--ep-text-muted)', fontSize: 10 }}>{props.thermalView ? 'ON · T' : 'T'}</span>
                </button>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(props.onTogglePeel)}>
                  <span>Layer Peel</span>
                  <span className="ep-mono-num" style={{ color: 'var(--ep-text-muted)', fontSize: 10 }}>{props.peelMode === 'exploded' ? 'ON · L' : 'L'}</span>
                </button>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(props.onToggleOrtho)}>
                  <span>Projection: {props.ortho ? 'Ortho' : 'Persp'}</span>
                  <span className="ep-mono-num" style={{ color: 'var(--ep-text-muted)', fontSize: 10 }}>O</span>
                </button>
                <div style={{ height: 1, background: 'var(--ep-border-hairline)', margin: '3px 0' }} />
                <div style={{ padding: '4px 8px', display: 'flex', justifyContent: 'space-between', alignItems: 'center', fontSize: 11, color: 'var(--ep-text-secondary)' }}>
                  <span>Quality</span>
                  <div style={{ display: 'flex', gap: 3 }}>
                    {(['ultra', 'high', 'medium', 'low'] as const).map((q) => (
                      <button
                        key={q}
                        onClick={() => runAndClose(() => props.onChangePreset(q))}
                        style={{
                          background: props.graphicsPreset === q ? 'var(--ep-accent-soft)' : 'var(--ep-bg-panel)',
                          color: props.graphicsPreset === q ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
                          border: props.graphicsPreset === q ? '1px solid var(--ep-accent-border)' : '1px solid var(--ep-border-hairline)',
                          borderRadius: 3,
                          padding: '2px 5px',
                          fontSize: 10,
                          textTransform: 'capitalize',
                          cursor: 'pointer',
                        }}
                      >
                        {q}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
            )}
          </div>

          <div style={{ position: 'relative' }}>
            <button
              className="cad-flat-btn"
              style={{
                ...menuBtnStyle,
                color: openMenu === 'sim' ? 'var(--ep-text-primary)' : 'var(--ep-text-secondary)',
                background: openMenu === 'sim' ? 'var(--ep-bg-elevated)' : 'transparent',
              }}
              onClick={() => setOpenMenu(openMenu === 'sim' ? null : 'sim')}
            >
              Simulate
            </button>
            {openMenu === 'sim' && (
              <div style={dropdownStyle}>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(props.onTogglePlay)}>
                  <span>{props.playing ? 'Pause Physics' : 'Resume Physics'}</span>
                  <span className="ep-mono-num" style={{ color: 'var(--ep-text-muted)', fontSize: 10 }}>Space</span>
                </button>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(props.onStep)}>
                  <span>Single Step</span>
                  <span className="ep-mono-num" style={{ color: 'var(--ep-text-muted)', fontSize: 10 }}>.</span>
                </button>
                <div style={{ height: 1, background: 'var(--ep-border-hairline)', margin: '3px 0' }} />
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(() => props.onOpenDockTab('v6studio'))}>
                  <span>Multiphysics Studio</span>
                </button>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(() => props.onOpenDockTab('oscilloscope'))}>
                  <span>Oscilloscope</span>
                </button>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(() => props.onOpenDockTab('logic'))}>
                  <span>Logic Analyzer</span>
                </button>
                <button className="cad-flat-btn" style={menuItemStyle} onClick={() => runAndClose(() => props.onOpenDockTab('confidence'))}>
                  <span>Build Confidence %</span>
                </button>
              </div>
            )}
          </div>
        </div>

        <span style={sepStyle} />

        {/* Clean Document-Style Workspace Tabs (6 Studios + Library) */}
        <nav
          aria-label="Workspaces"
          style={{ display: 'flex', alignItems: 'center', gap: 2, height: '100%', flexShrink: 0 }}
        >
          {props.workspaces.map((w) => {
            const active = props.activeWorkspace === w.id;
            return (
              <button
                key={w.id}
                data-testid={`workspace-tab-${w.id}`}
                onClick={() => props.onSelectWorkspace(w.id)}
                className={active ? undefined : 'cad-flat-btn'}
                style={{
                  height: '100%',
                  background: active ? 'var(--ep-bg-panel)' : 'transparent',
                  color: active ? 'var(--ep-text-primary)' : 'var(--ep-text-secondary)',
                  border: 'none',
                  borderBottom: active ? '2px solid var(--ep-accent)' : '2px solid transparent',
                  borderRadius: 0,
                  padding: '0 10px',
                  cursor: 'pointer',
                  fontSize: 11.5,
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

        {/* Native Window Drag Region */}
        <div
          data-tauri-drag-region
          style={{
            flex: 1,
            height: '100%',
            minWidth: 16,
          }}
        />

        {/* Command Palette Quick Trigger */}
        <button
          data-testid="command-palette-trigger"
          onClick={() => window.dispatchEvent(new CustomEvent('ep:toggle-command-palette'))}
          style={{
            background: 'var(--ep-bg-panel)',
            border: '1px solid var(--ep-border-hairline)',
            borderRadius: 'var(--ep-radius-sm)',
            color: 'var(--ep-text-secondary)',
            height: 22,
            padding: '0 8px',
            fontSize: 11,
            display: 'inline-flex',
            alignItems: 'center',
            gap: 6,
            cursor: 'pointer',
            marginRight: isTauriDesktop ? 6 : 0,
            flexShrink: 0,
          }}
          title="Command Palette [Ctrl+K]"
        >
          <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2">
            <circle cx="11" cy="11" r="7" />
            <path d="M20 20l-3.5-3.5" />
          </svg>
          <span>Commands</span>
          <kbd
            className="ep-mono-num"
            style={{
              fontSize: 9.5,
              color: 'var(--ep-text-primary)',
              background: 'var(--ep-bg-elevated)',
              border: '1px solid var(--ep-border-hairline)',
              borderRadius: 3,
              padding: '0 4px',
            }}
          >
            Ctrl+K
          </kbd>
        </button>

        {/* Native Desktop Window Controls (Rendered in Tauri Desktop Only) */}
        {isTauriDesktop && (
          <div style={{ display: 'flex', alignItems: 'center', height: '100%', flexShrink: 0 }}>
            <button
              className="cad-win-btn"
              title="Minimize"
              onClick={() => { void getTauriWindow()?.minimize(); }}
            >
              <svg width="10" height="10" viewBox="0 0 10 10" stroke="currentColor" strokeWidth="1.2">
                <line x1="1" y1="5" x2="9" y2="5" />
              </svg>
            </button>
            <button
              className="cad-win-btn"
              title="Maximize / Restore"
              onClick={() => { void getTauriWindow()?.toggleMaximize(); }}
            >
              <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.1">
                <rect x="1.5" y="1.5" width="7" height="7" />
              </svg>
            </button>
            <button
              className="cad-win-btn cad-win-btn-close"
              title="Close"
              onClick={() => { void getTauriWindow()?.close(); }}
            >
              <svg width="10" height="10" viewBox="0 0 10 10" stroke="currentColor" strokeWidth="1.2">
                <line x1="1.5" y1="1.5" x2="8.5" y2="8.5" />
                <line x1="8.5" y1="1.5" x2="1.5" y2="8.5" />
              </svg>
            </button>
          </div>
        )}
      </div>

      {/* TIER 2: 34px Contextual Engineering Action Ribbon */}
      <div
        style={{
          height: 34,
          display: 'flex',
          alignItems: 'center',
          gap: 4,
          padding: '0 10px',
          background: 'var(--ep-bg-panel)',
        }}
      >
        {/* Simulation Transport Group */}
        <button
          className="cad-flat-btn"
          style={{
            ...ribbonBtnStyle(false),
            background: props.playing ? 'var(--ep-ok-soft)' : 'var(--ep-accent-soft)',
            border: props.playing ? '1px solid var(--ep-ok-border)' : '1px solid var(--ep-accent-border)',
            color: props.playing ? 'var(--ep-ok)' : 'var(--ep-accent-text)',
            fontWeight: 600,
          }}
          onClick={props.onTogglePlay}
          title="Run / Pause Simulation [Space]"
        >
          {props.playing ? (
            <svg width="11" height="11" viewBox="0 0 16 16" fill="currentColor">
              <rect x="3" y="2.5" width="3.5" height="11" rx="0.8" />
              <rect x="9.5" y="2.5" width="3.5" height="11" rx="0.8" />
            </svg>
          ) : (
            <svg width="11" height="11" viewBox="0 0 16 16" fill="currentColor">
              <path d="M4 2.5l9.5 5.5L4 13.5V2.5z" />
            </svg>
          )}
          <span>{props.playing ? 'Pause' : 'Run'}</span>
        </button>

        <button className="cad-flat-btn" style={ribbonBtnStyle()} onClick={props.onStep} title="Step One Tick [.]">
          <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor">
            <path d="M3 3l6.5 5L3 13V3z" />
            <rect x="11" y="3" width="2" height="10" rx="0.5" />
          </svg>
          <span>Step</span>
        </button>

        <button className="cad-flat-btn" style={ribbonBtnStyle()} onClick={props.onReset} title="Reset Simulation">
          <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1">
            <path d="M3 12a9 9 0 1 0 3-6.7L3 8" />
            <path d="M3 3v5h5" />
          </svg>
        </button>

        <span style={sepStyle} />

        {/* Project File Group */}
        <button className="cad-flat-btn" style={ribbonBtnStyle()} onClick={props.onSave} title="Save .eplab (SHA-256 sealed)">
          <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
            <path d="M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2z" />
            <polyline points="17 21 17 13 7 13 7 21" />
            <polyline points="7 3 7 8 15 8" />
          </svg>
          <span>Save</span>
        </button>

        <button className="cad-flat-btn" style={ribbonBtnStyle()} onClick={props.onOpen} title="Open .eplab (fail-closed)">
          <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
            <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
          </svg>
          <span>Open</span>
        </button>

        <span style={sepStyle} />

        {/* Viewport Display & Instrument Shortcuts */}
        <button className="cad-flat-btn" style={ribbonBtnStyle(props.peelMode === 'exploded')} onClick={props.onTogglePeel} title="Layer Peel / Exploded View [L]">
          <span>Explode</span>
        </button>
        <button className="cad-flat-btn" style={ribbonBtnStyle(props.thermalView)} onClick={props.onToggleThermal} title="Thermal Overlay [T]">
          <span>Thermal</span>
        </button>
        <button className="cad-flat-btn" style={ribbonBtnStyle(props.ortho)} onClick={props.onToggleOrtho} title="Toggle Orthographic / Perspective [O]">
          <span>{props.ortho ? 'Ortho' : 'Persp'}</span>
        </button>
        <button className="cad-flat-btn" style={ribbonBtnStyle(props.dockOpen)} onClick={() => props.onOpenDockTab('oscilloscope')} title="Open Virtual Oscilloscope">
          <span>Scope</span>
        </button>
        <button className="cad-flat-btn" style={ribbonBtnStyle(props.inspectorOpen)} onClick={props.onToggleInspector} title="Toggle Properties Inspector">
          <span>Inspector</span>
        </button>

        <span style={sepStyle} />

        {/* Recorder & Academy Slots */}
        <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
          {props.recorderSlot}
          {props.academySlot}
        </div>

        {/* Active Project Indicator Pill */}
        {props.activeProjectName && (
          <span
            data-testid="active-project-badge"
            className="ep-mono-num"
            title={`Active project: ${props.activeProjectName}${props.activeProjectSha ? ` (SHA-256 ${props.activeProjectSha}…)` : ''}`}
            style={{
              display: 'inline-flex',
              alignItems: 'center',
              gap: 5,
              marginLeft: 6,
              padding: '2px 8px',
              borderRadius: 'var(--ep-radius-sm)',
              background: 'var(--ep-bg-elevated)',
              border: '1px solid var(--ep-border-strong)',
              color: 'var(--ep-text-primary)',
              fontSize: 10,
              maxWidth: 200,
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
              flexShrink: 0,
            }}
          >
            <span style={{ width: 6, height: 6, borderRadius: '50%', background: 'var(--ep-ok)', flexShrink: 0 }} />
            <span style={{ overflow: 'hidden', textOverflow: 'ellipsis' }}>{props.activeProjectName}</span>
            {props.activeProjectSha && <span style={{ color: 'var(--ep-text-muted)' }}>#{props.activeProjectSha}</span>}
          </span>
        )}

        {/* Toast Notification */}
        {props.bannerText && (
          <span
            data-testid="project-toast"
            className="ep-mono-num"
            style={{
              marginLeft: 8,
              maxWidth: 420,
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
              padding: '2px 8px',
              borderRadius: 'var(--ep-radius-sm)',
              background: /refused|failed|mismatch/i.test(props.bannerText) ? 'rgba(248,113,113,0.12)' : 'rgba(52,211,153,0.12)',
              border: /refused|failed|mismatch/i.test(props.bannerText) ? '1px solid rgba(248,113,113,0.35)' : '1px solid rgba(52,211,153,0.35)',
              color: /refused|failed|mismatch/i.test(props.bannerText) ? 'var(--ep-err)' : 'var(--ep-ok)',
              fontSize: 10.5,
            }}
            title={props.bannerText}
          >
            {props.bannerText}
          </span>
        )}

        <div style={{ flex: 1, minWidth: 8 }} />

        {/* Clean Right-Aligned Telemetry Strip */}
        <div className="ep-mono-num" style={{ display: 'flex', alignItems: 'center', gap: 8, flexShrink: 0, fontSize: 10.5 }}>
          <span
            style={{
              color: props.fps >= 55 ? 'var(--ep-ok)' : props.fps >= 38 ? 'var(--ep-warn)' : 'var(--ep-err)',
              fontWeight: 600,
            }}
            title="Viewport Frame Rate"
          >
            {props.fps} FPS
          </span>
          <span style={sepStyle} />
          <span
            data-testid="kernel-status-badge"
            title={props.kernelTitle}
            style={{
              color: kernelColor,
              fontWeight: 600,
              padding: '2px 7px',
              borderRadius: 'var(--ep-radius-sm)',
              background: 'var(--ep-bg-elevated)',
              border: '1px solid var(--ep-border-hairline)',
            }}
          >
            {props.kernelLabel}
          </span>
          <span
            style={{
              color: props.integrityOk ? 'var(--ep-ok)' : 'var(--ep-text-secondary)',
              fontSize: 10,
              whiteSpace: 'nowrap',
            }}
            title="Reference Vault SHA-256 Verification"
          >
            {props.integrityText}
          </span>
        </div>
      </div>
    </header>
  );
}
