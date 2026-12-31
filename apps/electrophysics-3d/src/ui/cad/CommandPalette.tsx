import React, { useEffect, useMemo, useRef, useState } from 'react';
import { store } from '../../state/store.js';

interface CommandItem {
  id: string;
  label: string;
  category: string;
  hint?: string;
  run: () => void;
}

export function CommandPalette(): React.ReactElement | null {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [selectedIdx, setSelectedIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);

  const commands = useMemo<CommandItem[]>(
    () => [
      {
        id: 'ws-quantum',
        label: 'Switch to Quantum Lab',
        category: 'Workspace',
        hint: 'QASM / QEC / Cryo',
        run: () => store.set({ workspace: 'quantum', inspectorOpen: true }),
      },
      {
        id: 'ws-silicon',
        label: 'Switch to Silicon CAD',
        category: 'Workspace',
        hint: 'SKY130A / Corners',
        run: () => store.set({ workspace: 'silicon', inspectorOpen: true }),
      },
      {
        id: 'ws-logic',
        label: 'Switch to Logic & Custom ICs',
        category: 'Workspace',
        hint: 'Radix / Verilog / STA',
        run: () => store.set({ workspace: 'logic', inspectorOpen: false }),
      },
      {
        id: 'ws-soc',
        label: 'Switch to SoC Architect',
        category: 'Workspace',
        hint: 'RV32IM / GPU / TPU',
        run: () => store.set({ workspace: 'soc', inspectorOpen: true }),
      },
      {
        id: 'ws-board',
        label: 'Switch to Embedded & Board Lab',
        category: 'Workspace',
        hint: 'Breadboard / Schematic / PCB',
        run: () => store.set({ workspace: 'board', inspectorOpen: false }),
      },
      {
        id: 'ws-multiphysics',
        label: 'Switch to Multiphysics Studio',
        category: 'Workspace',
        hint: 'Acausal DAE / FMI 3.0',
        run: () => store.set({ workspace: 'multiphysics', inspectorOpen: true }),
      },
      {
        id: 'ws-library',
        label: 'Open Engineering Reference Library',
        category: 'Workspace',
        hint: 'SHA-256 Sealed Specs',
        run: () => store.set({ workspace: 'library', inspectorOpen: false }),
      },
      {
        id: 'toggle-inspector',
        label: 'Toggle Properties Inspector',
        category: 'View',
        hint: 'Right Panel',
        run: () => store.set({ inspectorOpen: !store.get().inspectorOpen }),
      },
      {
        id: 'toggle-dock',
        label: 'Toggle Bottom Instrument Dock',
        category: 'Instruments',
        hint: 'Scope / Logic / Confidence',
        run: () => store.set({ dockOpen: !store.get().dockOpen }),
      },
      {
        id: 'open-scope',
        label: 'Open Virtual Oscilloscope',
        category: 'Instruments',
        hint: 'Live Waveform',
        run: () => {
          store.set({ dockOpen: true });
          window.dispatchEvent(new CustomEvent('ep:open-oscilloscope'));
        },
      },
    ],
    []
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return commands;
    return commands.filter(
      (c) =>
        c.label.toLowerCase().includes(q) ||
        c.category.toLowerCase().includes(q) ||
        (c.hint ?? '').toLowerCase().includes(q)
    );
  }, [commands, query]);

  useEffect(() => {
    setSelectedIdx(0);
  }, [query, open]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setOpen((prev) => !prev);
      } else if (e.key === 'Escape') {
        setOpen(false);
      }
    };
    const onToggle = () => setOpen((prev) => !prev);
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('ep:toggle-command-palette', onToggle);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('ep:toggle-command-palette', onToggle);
    };
  }, []);

  useEffect(() => {
    if (open) {
      setQuery('');
      requestAnimationFrame(() => inputRef.current?.focus());
    }
  }, [open]);

  if (!open) return null;

  const execute = (item: CommandItem | undefined) => {
    if (!item) return;
    setOpen(false);
    item.run();
  };

  return (
    <div
      data-testid="command-palette-backdrop"
      onClick={() => setOpen(false)}
      style={{
        position: 'fixed',
        inset: 0,
        background: 'rgba(6, 9, 15, 0.62)',
        backdropFilter: 'blur(3px)',
        zIndex: 400,
        display: 'flex',
        justifyContent: 'center',
        alignItems: 'flex-start',
        paddingTop: 84,
      }}
    >
      <div
        data-testid="command-palette"
        onClick={(e) => e.stopPropagation()}
        style={{
          width: 480,
          maxWidth: 'calc(100vw - 32px)',
          background: 'var(--ep-bg-panel)',
          border: '1px solid var(--ep-border-strong)',
          borderRadius: 8,
          boxShadow: '0 18px 48px rgba(0, 0, 0, 0.65)',
          overflow: 'hidden',
        }}
      >
        <div style={{ padding: '10px 12px', borderBottom: '1px solid var(--ep-border-hairline)' }}>
          <input
            ref={inputRef}
            data-testid="command-palette-input"
            type="text"
            placeholder="Type a workspace or command..."
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'ArrowDown') {
                e.preventDefault();
                setSelectedIdx((i) => Math.min(filtered.length - 1, i + 1));
              } else if (e.key === 'ArrowUp') {
                e.preventDefault();
                setSelectedIdx((i) => Math.max(0, i - 1));
              } else if (e.key === 'Enter') {
                e.preventDefault();
                execute(filtered[selectedIdx]);
              }
            }}
            style={{
              width: '100%',
              background: 'var(--ep-bg-input)',
              color: 'var(--ep-text-primary)',
              border: '1px solid var(--ep-border-strong)',
              borderRadius: 5,
              padding: '7px 10px',
              fontSize: 12.5,
              outline: 'none',
            }}
          />
        </div>
        <div className="ep-scroll" style={{ maxHeight: 310, overflowY: 'auto', padding: 6 }}>
          {filtered.length === 0 ? (
            <div style={{ padding: '14px 10px', textAlign: 'center', color: 'var(--ep-text-muted)', fontSize: 12 }}>
              No matching commands
            </div>
          ) : (
            filtered.map((item, idx) => {
              const active = idx === selectedIdx;
              return (
                <button
                  key={item.id}
                  onMouseEnter={() => setSelectedIdx(idx)}
                  onClick={() => execute(item)}
                  style={{
                    width: '100%',
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    padding: '7px 10px',
                    borderRadius: 5,
                    border: active ? '1px solid var(--ep-accent-border)' : '1px solid transparent',
                    background: active ? 'var(--ep-accent-soft)' : 'transparent',
                    color: active ? 'var(--ep-text-primary)' : 'var(--ep-text-secondary)',
                    fontSize: 12,
                    cursor: 'pointer',
                    textAlign: 'left',
                    marginBottom: 2,
                    boxShadow: 'none',
                  }}
                >
                  <span>
                    <span style={{ color: 'var(--ep-text-muted)', fontSize: 10.5, marginRight: 8, textTransform: 'uppercase' }}>
                      {item.category}
                    </span>
                    {item.label}
                  </span>
                  {item.hint && (
                    <span style={{ color: 'var(--ep-text-secondary)', fontSize: 10.5, fontFamily: 'var(--ep-font-mono)' }}>{item.hint}</span>
                  )}
                </button>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}