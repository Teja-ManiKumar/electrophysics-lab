import React, { useEffect, useMemo, useRef, useState } from 'react';
import { kernelClient } from '../../desktop/kernelClient.js';
import { flashToast, store } from '../../state/store.js';
import {
  SCHEMATIC_GRID,
  buildSchematicErcPayload,
  computeSchematicNetWires,
  defaultSchematicPosition,
  snapSchematic,
  type SchematicNetComp,
  type SchematicPoint,
} from '../../bays/board/schematicCaptureModel.mjs';

interface ErcIssue {
  code: string;
  severity: 'error' | 'warning';
  componentId?: string | null;
  net?: string | null;
  message: string;
}

interface ErcReport {
  clean: boolean;
  errorCount: number;
  warningCount: number;
  netCount: number;
  componentCount: number;
  issues: ErcIssue[];
}

interface Props {
  supplyV: number;
  components: SchematicNetComp[];
  branches: Record<string, { currentMa?: number; lit?: boolean }>;
  selectedCompId: string | null;
  onSelectComponent: (nextId: string | null, comp: SchematicNetComp) => void;
  onAddPart: (kind: 'resistor' | 'led' | 'capacitor') => void;
  onWireHoles: (fromHole: string, toHole: string) => void;
}

export function SchematicCapturePanel({
  supplyV,
  components,
  branches,
  selectedCompId,
  onSelectComponent,
  onAddPart,
  onWireHoles,
}: Props): React.ReactElement {
  const svgRef = useRef<SVGSVGElement | null>(null);
  const [tool, setTool] = useState<'select' | 'wire'>('select');
  const [positions, setPositionsState] = useState<Record<string, SchematicPoint>>(
    () => ({ ...(store.get().board.schematicPositions ?? {}) })
  );
  const lastOpenedSeqRef = useRef<number>(store.get().projectStatus?.seq ?? 0);
  const setPositions: React.Dispatch<React.SetStateAction<Record<string, SchematicPoint>>> = (nextOrUpdater) => {
    setPositionsState((prev) => {
      const next = typeof nextOrUpdater === 'function' ? nextOrUpdater(prev) : nextOrUpdater;
      const curBoard = store.get().board;
      store.set({ board: { ...curBoard, schematicPositions: next } });
      return next;
    });
  };
  useEffect(() => store.subscribe(() => {
    const st = store.get();
    if (st.projectStatus?.kind === 'opened' && st.projectStatus.seq !== lastOpenedSeqRef.current) {
      lastOpenedSeqRef.current = st.projectStatus.seq;
      setPositionsState({ ...(st.board.schematicPositions ?? {}) });
    }
  }), []);
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const [wireStart, setWireStart] = useState<{ hole: string; label: string } | null>(null);
  const [erc, setErc] = useState<ErcReport | null>(null);
  const [ercError, setErcError] = useState<string | null>(null);
  const [ercBusy, setErcBusy] = useState<boolean>(false);
  const ercSeqRef = useRef<number>(0);

  const resolvedPositions = useMemo(() => {
    const map: Record<string, SchematicPoint> = {};
    components.forEach((c, idx) => {
      map[c.id] = positions[c.id] ?? defaultSchematicPosition(idx);
    });
    return map;
  }, [components, positions]);

  const wires = useMemo(
    () => computeSchematicNetWires(components, resolvedPositions),
    [components, resolvedPositions]
  );

  const runErc = async (notify = false) => {
    const seq = ++ercSeqRef.current;
    // Fail-closed: invalidate any prior ERC verdict immediately so a refused or
    // in-flight check can never display a stale "ERC CLEAN" badge.
    setErc(null);
    setErcError(null);
    setErcBusy(true);
    try {
      await kernelClient.init();
      const resp = await kernelClient.dispatch('board', buildSchematicErcPayload(components, supplyV));
      if (seq !== ercSeqRef.current) return;
      if (resp.admitted && resp.data && (resp.data as Record<string, unknown>).erc) {
        const rep = (resp.data as { erc: ErcReport }).erc;
        setErc(rep);
        setErcError(null);
        if (notify) {
          flashToast(rep.clean ? `ERC clean (${rep.netCount} nets)` : `ERC flagged ${rep.errorCount} error(s)`);
        }
      } else {
        const reason = resp.reason ?? 'ERC request refused by kernel';
        setErc(null);
        setErcError(reason);
        if (notify) flashToast(`ERC refused: ${reason}`);
      }
    } catch (err) {
      if (seq !== ercSeqRef.current) return;
      const reason = err instanceof Error ? err.message : String(err);
      setErc(null);
      setErcError(reason);
      if (notify) flashToast(`ERC error: ${reason}`);
    } finally {
      if (seq === ercSeqRef.current) {
        setErcBusy(false);
      }
    }
  };

  const ercInputKey = useMemo(
    () => JSON.stringify({ supplyV, components }),
    [supplyV, components],
  );

  useEffect(() => {
    void runErc(false);
    return () => {
      ercSeqRef.current += 1;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ercInputKey]);

  const toSvgCoords = (ev: React.MouseEvent<SVGSVGElement>): SchematicPoint => {
    const svg = svgRef.current;
    if (!svg) return { x: 180, y: 92 };
    let x: number;
    let y: number;
    const ctm = typeof svg.getScreenCTM === 'function' ? svg.getScreenCTM() : null;
    if (ctm) {
      const inv = ctm.inverse();
      if (typeof DOMPoint === 'function') {
        const pt = new DOMPoint(ev.clientX, ev.clientY).matrixTransform(inv);
        x = pt.x;
        y = pt.y;
      } else {
        const sp = svg.createSVGPoint();
        sp.x = ev.clientX;
        sp.y = ev.clientY;
        const pt = sp.matrixTransform(inv);
        x = pt.x;
        y = pt.y;
      }
    } else {
      const rect = svg.getBoundingClientRect();
      x = ((ev.clientX - rect.left) / Math.max(1, rect.width)) * 360;
      y = ((ev.clientY - rect.top) / Math.max(1, rect.height)) * 184;
    }
    return {
      x: Math.max(36, Math.min(324, snapSchematic(x, SCHEMATIC_GRID))),
      y: Math.max(48, Math.min(136, snapSchematic(y, SCHEMATIC_GRID))),
    };
  };

  const handlePinClick = (ev: React.MouseEvent, hole: string, label: string) => {
    if (tool !== 'wire') return;
    ev.stopPropagation();
    if (!wireStart) {
      setWireStart({ hole, label });
      flashToast(`Wire start: ${label} — click target pin or rail`);
      return;
    }
    if (wireStart.hole !== hole) {
      onWireHoles(wireStart.hole, hole);
      flashToast(`Wired ${wireStart.label} -> ${label}`);
    }
    setWireStart(null);
  };

  return (
    <div data-testid="v10-schematic-capture" style={{ display: 'flex', flexDirection: 'column', gap: 5, marginBottom: 8 }}>
      {/* Interactive 2D Schematic Capture Toolbar */}
      <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap', alignItems: 'center' }}>
        <button
          data-testid="schematic-tool-select"
          onClick={() => {
            setTool('select');
            setWireStart(null);
          }}
          style={{
            background: tool === 'select' ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-elevated)',
            border: tool === 'select' ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
            color: tool === 'select' ? '#e0f2fe' : 'var(--ep-text-secondary)',
            borderRadius: 4,
            fontSize: 10,
            padding: '2px 6px',
            cursor: 'pointer',
          }}
        >
          Drag Symbol
        </button>
        <button
          data-testid="schematic-tool-wire"
          onClick={() => {
            setTool('wire');
            setWireStart(null);
          }}
          style={{
            background: tool === 'wire' ? 'rgba(56, 189, 248, 0.14)' : 'var(--ep-bg-elevated)',
            border: tool === 'wire' ? '1px solid rgba(56, 189, 248, 0.55)' : '1px solid var(--ep-border-hairline)',
            color: tool === 'wire' ? '#e0f2fe' : 'var(--ep-text-secondary)',
            borderRadius: 4,
            fontSize: 10,
            padding: '2px 6px',
            cursor: 'pointer',
          }}
        >
          Wire Pins
        </button>
        <button
          data-testid="schematic-add-resistor"
          onClick={() => onAddPart('resistor')}
          style={{ background: '#141a24', border: '1px solid #334155', color: '#cbd5e1', borderRadius: 4, fontSize: 10, padding: '2px 5px', cursor: 'pointer' }}
        >
          + R
        </button>
        <button
          data-testid="schematic-add-led"
          onClick={() => onAddPart('led')}
          style={{ background: '#141a24', border: '1px solid #334155', color: '#86efac', borderRadius: 4, fontSize: 10, padding: '2px 5px', cursor: 'pointer' }}
        >
          + LED
        </button>
        <button
          data-testid="schematic-add-cap"
          onClick={() => onAddPart('capacitor')}
          style={{ background: '#141a24', border: '1px solid #334155', color: '#fcd34d', borderRadius: 4, fontSize: 10, padding: '2px 5px', cursor: 'pointer' }}
        >
          + Cap
        </button>
        <button
          data-testid="schematic-erc-run-btn"
          disabled={ercBusy}
          onClick={() => void runErc(true)}
          style={{ marginLeft: 'auto', background: 'var(--ep-accent)', border: '1px solid var(--ep-accent)', color: '#081018', borderRadius: 4, fontSize: 10, fontWeight: 700, padding: '2px 6px', cursor: 'pointer' }}
        >
          {ercBusy ? 'ERC...' : 'Run ERC'}
        </button>
      </div>

      {/* Freeform 2D Schematic SVG Canvas */}
      <svg
        ref={svgRef}
        data-testid="wp101-schematic-svg"
        viewBox="0 0 360 184"
        onMouseMove={(ev) => {
          if (!draggingId || tool !== 'select') return;
          const pt = toSvgCoords(ev);
          setPositions((prev) => ({ ...prev, [draggingId]: pt }));
        }}
        onMouseUp={() => setDraggingId(null)}
        onMouseLeave={() => setDraggingId(null)}
        style={{
          width: '100%',
          height: 184,
          background: '#0a111d',
          borderRadius: 6,
          border: '1px solid #263448',
          userSelect: 'none',
        }}
      >
        <defs>
          <pattern id="ep-sch-grid" width="12" height="12" patternUnits="userSpaceOnUse">
            <circle cx="1" cy="1" r="0.6" fill="#1e293b" />
          </pattern>
        </defs>
        <rect x={0} y={0} width={360} height={184} fill="url(#ep-sch-grid)" />

        {/* VDD & GND Rails (clickable targets in Wire mode) */}
        <line
          x1={16}
          y1={20}
          x2={344}
          y2={20}
          stroke="#ef4444"
          strokeWidth={2.4}
          style={{ cursor: tool === 'wire' ? 'crosshair' : 'default' }}
          onClick={(ev) => handlePinClick(ev, 'top+', 'VDD')}
        />
        <text x={18} y={13} fill="#fca5a5" fontSize={9} fontFamily="monospace">
          VDD ({supplyV.toFixed(1)} V)
        </text>
        <line
          x1={16}
          y1={164}
          x2={344}
          y2={164}
          stroke="#64748b"
          strokeWidth={2.4}
          style={{ cursor: tool === 'wire' ? 'crosshair' : 'default' }}
          onClick={(ev) => handlePinClick(ev, 'top-', 'GND')}
        />
        <text x={18} y={177} fill="#94a3b8" fontSize={9} fontFamily="monospace">
          GND (0.0 V)
        </text>

        {/* Orthogonal Manhattan Net Wires */}
        {wires.map((w) => (
          <path key={w.id} d={w.path} fill="none" stroke={w.color} strokeWidth={1.35} opacity={0.85} />
        ))}

        {/* Draggable Schematic Symbols */}
        {components.map((c) => {
          const pos = resolvedPositions[c.id];
          const br = branches[c.id];
          const isSel = selectedCompId === c.id;
          const col = isSel ? '#facc15' : c.kind === 'led' ? (br?.lit ? '#22c55e' : '#64748b') : '#38bdf8';
          const holeA = c.pinA ?? c.netA;
          const holeB = c.pinB ?? c.netB;
          return (
            <g
              key={c.id}
              data-testid={`schematic-comp-${c.id}`}
              style={{ cursor: tool === 'select' ? 'grab' : 'pointer' }}
              onMouseDown={(ev) => {
                if (tool === 'select') {
                  ev.stopPropagation();
                  setDraggingId(c.id);
                }
              }}
              onClick={() => {
                const nextId = isSel ? null : c.id;
                onSelectComponent(nextId, c);
              }}
            >
              <rect
                x={pos.x - 24}
                y={pos.y - 18}
                width={48}
                height={36}
                rx={4}
                fill={isSel ? '#262417' : '#131d2f'}
                stroke={col}
                strokeWidth={isSel ? 2.1 : 1.4}
              />
              {/* Symbol glyph */}
              {c.kind === 'led' ? (
                <polygon points={`${pos.x - 6},${pos.y - 11} ${pos.x + 6},${pos.y - 11} ${pos.x},${pos.y - 3}`} fill={br?.lit ? '#22c55e' : 'none'} stroke={col} strokeWidth={1.1} />
              ) : c.kind === 'capacitor' ? (
                <g stroke={col} strokeWidth={1.2}>
                  <line x1={pos.x - 7} y1={pos.y - 9} x2={pos.x + 7} y2={pos.y - 9} />
                  <line x1={pos.x - 7} y1={pos.y - 5} x2={pos.x + 7} y2={pos.y - 5} />
                </g>
              ) : (
                <polyline
                  points={`${pos.x - 10},${pos.y - 8} ${pos.x - 6},${pos.y - 12} ${pos.x - 2},${pos.y - 4} ${pos.x + 2},${pos.y - 12} ${pos.x + 6},${pos.y - 4} ${pos.x + 10},${pos.y - 8}`}
                  fill="none"
                  stroke={col}
                  strokeWidth={1.1}
                />
              )}
              <text x={pos.x} y={pos.y + 5} textAnchor="middle" fill="#f8fafc" fontSize={8.5} fontFamily="monospace">
                {c.label}
              </text>
              <text x={pos.x} y={pos.y + 14} textAnchor="middle" fill="#93c5fd" fontSize={7.5} fontFamily="monospace">
                {(br?.currentMa ?? 0).toFixed(2)}mA
              </text>

              {/* Pin A & Pin B Terminals */}
              <circle
                cx={pos.x}
                cy={pos.y - 24}
                r={3.2}
                fill={wireStart?.hole === holeA ? '#facc15' : '#0f172a'}
                stroke="#38bdf8"
                strokeWidth={1.2}
                style={{ cursor: tool === 'wire' ? 'crosshair' : 'pointer' }}
                onClick={(ev) => handlePinClick(ev, holeA, `${c.label}.A`)}
              />
              <circle
                cx={pos.x}
                cy={pos.y + 24}
                r={3.2}
                fill={wireStart?.hole === holeB ? '#facc15' : '#0f172a'}
                stroke="#38bdf8"
                strokeWidth={1.2}
                style={{ cursor: tool === 'wire' ? 'crosshair' : 'pointer' }}
                onClick={(ev) => handlePinClick(ev, holeB, `${c.label}.B`)}
              />
            </g>
          );
        })}
      </svg>

      {/* Live Pure-Rust WASM Schematic ERC Signoff Strip */}
      {ercError && (
        <div
          data-testid="schematic-erc-badge"
          style={{
            background: '#1a0f14',
            border: '1px solid #ef4444',
            borderRadius: 5,
            padding: '4px 7px',
            fontFamily: 'monospace',
            fontSize: 10,
            color: '#fca5a5',
          }}
        >
          <div style={{ fontWeight: 700 }}>ERC REFUSED (FAIL-CLOSED)</div>
          <div style={{ color: '#fecaca', marginTop: 2 }}>{ercError}</div>
        </div>
      )}
      {!erc && !ercError && ercBusy && (
        <div
          data-testid="schematic-erc-badge"
          style={{
            background: '#0d1420',
            border: '1px solid #475569',
            borderRadius: 5,
            padding: '4px 7px',
            fontFamily: 'monospace',
            fontSize: 10,
            color: '#cbd5e1',
          }}
        >
          ERC CHECKING (WASM ep-pcb)...
        </div>
      )}
      {erc && (
        <div
          data-testid="schematic-erc-badge"
          style={{
            background: '#0d1420',
            border: erc.clean ? '1px solid #22c55e' : '1px solid #ef4444',
            borderRadius: 5,
            padding: '4px 7px',
            fontFamily: 'monospace',
            fontSize: 10,
            color: erc.clean ? '#86efac' : '#fca5a5',
          }}
        >
          <div style={{ display: 'flex', justifyContent: 'space-between', fontWeight: 700 }}>
            <span>{erc.clean ? 'ERC CLEAN (WASM ep-pcb)' : `ERC: ${erc.errorCount} ERR / ${erc.warningCount} WARN`}</span>
            <span style={{ color: '#94a3b8' }}>
              {erc.componentCount} parts · {erc.netCount} nets
            </span>
          </div>
          {erc.issues.length > 0 && (
            <div style={{ color: '#cbd5e1', marginTop: 2 }}>
              {erc.issues.slice(0, 2).map((iss, i) => (
                <div key={i}>[{iss.code}] {iss.message}</div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}