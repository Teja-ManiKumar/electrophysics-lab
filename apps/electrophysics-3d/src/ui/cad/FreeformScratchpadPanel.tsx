import React, { useMemo, useState } from 'react';
import { store, flashToast, type LabState, type SandboxComponent, type ScratchpadWorkspaceId } from '../../state/store.js';
import {
  getCatalogForWorkspace,
  createScratchpadComponent,
  placeScratchpadComponent,
  updateScratchpadComponent,
  deleteScratchpadComponent,
  connectScratchpadWire,
  connectScratchpadPin,
  disconnectScratchpadWire,
  transformScratchpadComponents,
  compileScratchpadToKernelPayload,
  summarizeScratchpad,
  isScratchpadWorkspace,
  type WorkspaceScratchpadState,
} from '../../bays/cad/freeformScratchpadModel.mjs';
import {
  createSubcircuitMacro,
  registerSubcircuitMacro,
  instantiateSubcircuitMacro,
  flattenScratchpadHierarchy,
  exportSubcircuitToLanguage,
  type MacroLibrary,
  type SubcircuitDefinition,
} from '../../bays/cad/subcircuitMacroModel.mjs';
import { kernelClient, type LivePayload } from '../../desktop/kernelClient.js';
import { physicsClient } from '../../physics/physicsClient.js';

interface Props {
  workspace: LabState['workspace'];
  state: LabState;
  onSaveProject?: () => void;
}

const cardStyle: React.CSSProperties = {
  marginBottom: 12,
  padding: '10px 10px',
  borderRadius: 8,
  background: 'rgba(15, 23, 42, 0.55)',
  border: '1px solid rgba(148, 163, 184, 0.16)',
};

const headingStyle: React.CSSProperties = {
  fontSize: 10.5,
  fontWeight: 700,
  letterSpacing: '0.06em',
  textTransform: 'uppercase',
  color: '#93c5fd',
  marginBottom: 6,
};

const inputStyle: React.CSSProperties = {
  width: '100%',
  boxSizing: 'border-box',
  background: '#0f172a',
  border: '1px solid #334155',
  borderRadius: 5,
  color: '#e2e8f0',
  fontSize: 11.5,
  padding: '4px 6px',
  fontFamily: 'monospace',
};

const pillBtn = (active: boolean, accent = '#38bdf8'): React.CSSProperties => ({
  background: active ? `${accent}28` : 'rgba(30,41,59,0.75)',
  border: `1px solid ${active ? accent : '#334155'}`,
  color: active ? '#f8fafc' : '#cbd5e1',
  borderRadius: 5,
  padding: '4px 7px',
  fontSize: 11,
  cursor: 'pointer',
  marginRight: 4,
  marginBottom: 4,
});

function readWorkspaceScratchpad(state: LabState, ws: ScratchpadWorkspaceId): WorkspaceScratchpadState {
  if (ws === 'silicon') {
    return {
      components: state.sandboxComponents ?? [],
      wires: state.wires ?? [],
    };
  }
  return state.scratchpad?.[ws] ?? { components: [], wires: [] };
}

async function syncSiliconNetlistIfNeeded(ws: ScratchpadWorkspaceId, next: WorkspaceScratchpadState): Promise<void> {
  if (ws !== 'silicon') return;
  if (next.components.length === 0) {
    physicsClient.clearNetlist();
    return;
  }
  try {
    const { compileSandbox } = await import('@physics/index.mjs');
    const spec = { components: next.components, wires: next.wires, rails: { vdd: store.get().vddSlider } };
    compileSandbox(spec);
    physicsClient.setNetlist(spec);
  } catch {
    // User may still be wiring an incomplete custom silicon circuit; keep editable in 3D without throwing.
  }
}

function commitWorkspaceScratchpad(ws: ScratchpadWorkspaceId, next: WorkspaceScratchpadState, selectedId?: string | null): void {
  const cur = store.get();
  const nextMap = { ...cur.scratchpad, [ws]: next };
  if (ws === 'silicon') {
    store.set({
      sandboxComponents: next.components,
      wires: next.wires,
      scratchpad: nextMap,
      ...(selectedId !== undefined ? { selectedScratchpadId: selectedId } : {}),
    });
  } else {
    store.set({
      scratchpad: nextMap,
      ...(selectedId !== undefined ? { selectedScratchpadId: selectedId } : {}),
    });
  }
  void syncSiliconNetlistIfNeeded(ws, next);
}

export function FreeformScratchpadPanel({ workspace, state, onSaveProject }: Props): React.ReactElement | null {
  if (!isScratchpadWorkspace(workspace)) return null;
  const ws = workspace as ScratchpadWorkspaceId;
  const catalog = useMemo(() => getCatalogForWorkspace(ws), [ws]);
  const wsState = readWorkspaceScratchpad(state, ws);
  const summary = useMemo(() => summarizeScratchpad(wsState, ws), [wsState, ws]);

  const [customName, setCustomName] = useState('');
  const [customKind, setCustomKind] = useState('');
  const [customNodes, setCustomNodes] = useState('in0, out0, ctrl');
  const [wireFrom, setWireFrom] = useState('');
  const [wireFromPin, setWireFromPin] = useState('');
  const [wireTo, setWireTo] = useState('');
  const [wireToPin, setWireToPin] = useState('');
  const [wireBusName, setWireBusName] = useState('');
  const [snapToGrid, setSnapToGrid] = useState(true);
  const [liveSimStatus, setLiveSimStatus] = useState<string | null>(null);
  const [macroName, setMacroName] = useState('');
  const [macroLibrary, setMacroLibrary] = useState<MacroLibrary>({});
  const [macroExportPreview, setMacroExportPreview] = useState<string | null>(null);

  const selected = wsState.components.find((c) => c.id === state.selectedScratchpadId) ?? null;

  const handlePlaceKind = (kind: string, labelOverride?: string, nodesOverride?: string[]) => {
    const comp = createScratchpadComponent(ws, kind, {
      label: labelOverride,
      nodes: nodesOverride,
      snap: snapToGrid,
      existingComponents: wsState.components,
    });
    const next = placeScratchpadComponent(wsState, comp);
    commitWorkspaceScratchpad(ws, next, comp.id);
    store.set({ placingKind: kind });
    flashToast(`Placed ${comp.label ?? comp.id} (${comp.id}) in 3D ${ws} bench`);
  };

  const handlePlaceCustom = () => {
    const kind = customKind.trim() || catalog[catalog.length - 1]?.kind || 'custom_part';
    const label = customName.trim() || `Custom ${kind}`;
    const nodes = customNodes
      .split(',')
      .map((s) => s.trim())
      .filter((s) => s.length > 0);
    handlePlaceKind(kind, label, nodes.length > 0 ? nodes : ['in', 'out']);
    setCustomName('');
  };

  const handleConnectWire = () => {
    if (!wireFrom || !wireTo || wireFrom === wireTo) {
      flashToast('Select two distinct components to wire');
      return;
    }
    try {
      const next = wireFromPin.trim() && wireToPin.trim()
        ? connectScratchpadPin(wsState, {
            fromId: wireFrom,
            fromPin: wireFromPin.trim(),
            toId: wireTo,
            toPin: wireToPin.trim(),
            busName: wireBusName.trim() || undefined,
            workspace: ws,
          })
        : connectScratchpadWire(wsState, wireFrom, wireTo);
      commitWorkspaceScratchpad(ws, next);
      flashToast(
        wireFromPin.trim() && wireToPin.trim()
          ? `Wired ${wireFrom}.${wireFromPin.trim()} -> ${wireTo}.${wireToPin.trim()}`
          : `Wired ${wireFrom} -> ${wireTo}`
      );
    } catch (err) {
      flashToast(err instanceof Error ? err.message : String(err));
    }
  };

  const handleSaveAsMacro = () => {
    try {
      const name = macroName.trim() || `${ws}_macro_${Object.keys(macroLibrary).length + 1}`;
      const def = createSubcircuitMacro({
        name,
        workspace: ws,
        components: wsState.components,
        wires: wsState.wires,
      });
      const nextLib = registerSubcircuitMacro(macroLibrary, def);
      setMacroLibrary(nextLib);
      setMacroName('');
      const lang = ws === 'silicon' || ws === 'board' ? 'spice' : ws === 'quantum' ? 'qasm' : 'verilog';
      setMacroExportPreview(exportSubcircuitToLanguage(def, lang));
      flashToast(`Saved reusable macro '${def.name}' (${def.ports.length} ports, seal ${def.contentHash})`);
    } catch (err) {
      flashToast(err instanceof Error ? err.message : String(err));
    }
  };

  const handleInstantiateMacro = (def: SubcircuitDefinition) => {
    try {
      const inst = instantiateSubcircuitMacro(def, {
        existingComponents: wsState.components,
        position: [0.35 * (wsState.components.length % 4), 0.35 * Math.floor(wsState.components.length / 4)],
      });
      const next = placeScratchpadComponent(wsState, inst);
      commitWorkspaceScratchpad(ws, next, inst.id);
      flashToast(`Instantiated macro ${def.name} as ${inst.id}`);
    } catch (err) {
      flashToast(err instanceof Error ? err.message : String(err));
    }
  };

  const handleRunLiveKernel = async () => {
    try {
      const hasMacros = wsState.components.some((c) => Boolean(c.macroId));
      const runnable = hasMacros ? flattenScratchpadHierarchy(wsState, macroLibrary) : wsState;
      const payload = compileScratchpadToKernelPayload(runnable, ws, { vddV: state.vddSlider }) as unknown as LivePayload;
      setLiveSimStatus(`Dispatching ${payload.kind}...`);
      const resp = await kernelClient.dispatch(ws, payload);
      if (resp.admitted) {
        setLiveSimStatus(`OK (${resp.provenance.solver})`);
        flashToast(`Live ${ws} graph solved via ${resp.provenance.solver}`);
      } else {
        setLiveSimStatus(`Refused: ${resp.reason ?? 'admission refused'}`);
        flashToast(`Kernel refused: ${resp.reason ?? 'unknown'}`);
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setLiveSimStatus(`ERC/Compile error: ${msg}`);
      flashToast(msg);
    }
  };

  const handleParamChange = (comp: SandboxComponent, key: string, rawVal: string) => {
    const num = Number(rawVal);
    const value = rawVal.trim() !== '' && Number.isFinite(num) ? num : rawVal;
    const next = updateScratchpadComponent(wsState, comp.id, {
      params: { ...(comp.params ?? {}), [key]: value },
    });
    commitWorkspaceScratchpad(ws, next);
  };

  return (
    <div data-testid="freeform-scratchpad-panel" style={cardStyle}>
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 6 }}>
        <div style={headingStyle}>FREEFORM 3D SCRATCHPAD ({ws.toUpperCase()})</div>
        <span style={{ fontSize: 10.5, fontFamily: 'monospace', color: '#94a3b8' }}>
          {summary.componentCount} parts · {summary.wireCount} wires
        </span>
      </div>

      <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap', marginBottom: 8 }}>
        <button
          data-testid="scratchpad-tool-place"
          style={pillBtn(state.activeTool === 'place', '#38bdf8')}
          onClick={() => {
            store.set({ activeTool: 'place', placingKind: catalog[0]?.kind ?? 'custom_part' });
            flashToast('Place tool active — click anywhere on the 3D bench');
          }}
        >
          Click-to-Place [C]
        </button>
        <button
          data-testid="scratchpad-tool-wire"
          style={pillBtn(state.activeTool === 'wire', '#f59e0b')}
          onClick={() => {
            store.set({ activeTool: 'wire', pendingWireFrom: null });
            flashToast('Wire tool active — click source then target in 3D');
          }}
        >
          Click-to-Wire [W]
        </button>
        <button
          data-testid="scratchpad-snap-toggle"
          style={pillBtn(snapToGrid, '#22c55e')}
          onClick={() => setSnapToGrid((v) => !v)}
        >
          Snap: {snapToGrid ? 'ON' : 'OFF'}
        </button>
        {wsState.components.length > 0 && (
          <button
            data-testid="scratchpad-run-live"
            style={pillBtn(true, '#10b981')}
            onClick={() => void handleRunLiveKernel()}
          >
            Run Live Kernel
          </button>
        )}
        {onSaveProject && (
          <button
            data-testid="scratchpad-save-eplab"
            style={pillBtn(false, '#22c55e')}
            onClick={onSaveProject}
          >
            Save .eplab
          </button>
        )}
      </div>

      {wsState.components.length > 0 && (
        <div
          data-testid="scratchpad-erc-banner"
          style={{
            marginBottom: 8,
            padding: '4px 6px',
            borderRadius: 5,
            fontSize: 10,
            fontFamily: 'monospace',
            background: summary.erc.clean ? 'rgba(16,185,129,0.12)' : 'rgba(239,68,68,0.14)',
            border: `1px solid ${summary.erc.clean ? '#10b98155' : '#ef444466'}`,
            color: summary.erc.clean ? '#6ee7b7' : '#fca5a5',
          }}
        >
          ERC: {summary.erc.clean ? 'CLEAN' : `${summary.erc.errorCount} ERR`} · {summary.erc.warningCount} WARN
          {summary.busCount > 0 ? ` · ${summary.busCount} buses` : ''}
          {liveSimStatus ? ` · ${liveSimStatus}` : ''}
        </div>
      )}

      <div style={{ fontSize: 10.5, color: '#94a3b8', marginBottom: 4 }}>
        Domain palette (select for 3D click-place or click + to drop now):
      </div>
      <div style={{ display: 'flex', flexWrap: 'wrap', marginBottom: 8 }}>
        {catalog.map((item) => (
          <button
            key={item.kind}
            data-testid={`scratchpad-add-${item.kind}`}
            style={pillBtn(state.placingKind === item.kind, '#38bdf8')}
            onClick={() => handlePlaceKind(item.kind)}
            title={`Place ${item.label} (${item.defaultNodes.join(', ')})`}
          >
            + {item.label}
          </button>
        ))}
      </div>

      <div style={{ borderTop: '1px solid rgba(148,163,184,0.14)', paddingTop: 6, marginBottom: 8 }}>
        <div style={{ fontSize: 10.5, color: '#cbd5e1', fontWeight: 600, marginBottom: 4 }}>
          Invent arbitrary custom component
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 4, marginBottom: 4 }}>
          <input
            data-testid="scratchpad-custom-label"
            style={inputStyle}
            placeholder="Label (e.g. Q5 Mux)"
            value={customName}
            onChange={(e) => setCustomName(e.target.value)}
          />
          <input
            data-testid="scratchpad-custom-kind"
            style={inputStyle}
            placeholder="Kind (e.g. q5_mux)"
            value={customKind}
            onChange={(e) => setCustomKind(e.target.value)}
          />
        </div>
        <div style={{ display: 'flex', gap: 4 }}>
          <input
            data-testid="scratchpad-custom-nodes"
            style={inputStyle}
            placeholder="Nodes comma-separated"
            value={customNodes}
            onChange={(e) => setCustomNodes(e.target.value)}
          />
          <button
            data-testid="scratchpad-add-custom"
            style={{ ...pillBtn(true, '#a855f7'), marginRight: 0, marginBottom: 0, whiteSpace: 'nowrap' }}
            onClick={handlePlaceCustom}
          >
            + Invent
          </button>
        </div>
      </div>

      {wsState.components.length >= 2 && (
        <div style={{ borderTop: '1px solid rgba(148,163,184,0.14)', paddingTop: 6, marginBottom: 8 }}>
          <div style={{ fontSize: 10.5, color: '#cbd5e1', fontWeight: 600, marginBottom: 4 }}>
            Connect components (3D Manhattan trace)
          </div>
          <div style={{ display: 'flex', gap: 4, marginBottom: 4 }}>
            <select style={inputStyle} value={wireFrom} onChange={(e) => setWireFrom(e.target.value)}>
              <option value="">From...</option>
              {wsState.components.map((c) => (
                <option key={c.id} value={c.id}>{c.id}</option>
              ))}
            </select>
            <select style={inputStyle} value={wireTo} onChange={(e) => setWireTo(e.target.value)}>
              <option value="">To...</option>
              {wsState.components.map((c) => (
                <option key={c.id} value={c.id}>{c.id}</option>
              ))}
            </select>
            <button
              data-testid="scratchpad-connect-wire"
              style={{ ...pillBtn(true, '#f59e0b'), marginRight: 0, marginBottom: 0, whiteSpace: 'nowrap' }}
              onClick={handleConnectWire}
            >
              Wire
            </button>
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr 1fr', gap: 4 }}>
            <input
              data-testid="scratchpad-wire-from-pin"
              style={inputStyle}
              placeholder="From pin / slice"
              value={wireFromPin}
              onChange={(e) => setWireFromPin(e.target.value)}
            />
            <input
              data-testid="scratchpad-wire-to-pin"
              style={inputStyle}
              placeholder="To pin / slice"
              value={wireToPin}
              onChange={(e) => setWireToPin(e.target.value)}
            />
            <input
              data-testid="scratchpad-wire-bus-name"
              style={inputStyle}
              placeholder="Bus/net name"
              value={wireBusName}
              onChange={(e) => setWireBusName(e.target.value)}
            />
          </div>
        </div>
      )}

      {wsState.components.length > 0 && (
        <div style={{ borderTop: '1px solid rgba(148,163,184,0.14)', paddingTop: 6 }}>
          <div style={{ fontSize: 10.5, color: '#94a3b8', marginBottom: 4 }}>
            Placed in {ws} (click to edit in-place):
          </div>
          {wsState.components.map((c) => (
            <div
              key={c.id}
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                padding: '3px 5px',
                marginBottom: 3,
                borderRadius: 4,
                background: state.selectedScratchpadId === c.id ? 'rgba(56,189,248,0.18)' : 'rgba(15,23,42,0.5)',
                fontSize: 11,
                fontFamily: 'monospace',
                color: '#e2e8f0',
              }}
            >
              <button
                style={{ background: 'none', border: 'none', color: 'inherit', cursor: 'pointer', textAlign: 'left', padding: 0, flex: 1 }}
                onClick={() => store.set({ selectedScratchpadId: c.id })}
              >
                {c.label ?? c.id} <span style={{ color: '#64748b' }}>({c.id})</span>
              </button>
              <button
                style={{ background: 'none', border: '1px solid #4a3028', color: '#fca5a5', borderRadius: 4, cursor: 'pointer', fontSize: 10, padding: '1px 5px' }}
                onClick={() => {
                  const next = deleteScratchpadComponent(wsState, c.id);
                  commitWorkspaceScratchpad(ws, next, state.selectedScratchpadId === c.id ? null : state.selectedScratchpadId);
                }}
              >
                del
              </button>
            </div>
          ))}
        </div>
      )}

      {selected && (
        <div
          data-testid="scratchpad-component-editor"
          style={{ marginTop: 8, padding: 6, borderRadius: 6, background: 'rgba(2,6,23,0.65)', border: '1px solid #334155' }}
        >
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 4 }}>
            <div style={{ fontSize: 10.5, fontWeight: 700, color: '#38bdf8' }}>
              EDIT {selected.id} ({selected.kind})
            </div>
            <div style={{ display: 'flex', gap: 3 }}>
              <button
                data-testid="scratchpad-rotate-selected"
                style={{ ...pillBtn(false, '#38bdf8'), marginRight: 0, marginBottom: 0, padding: '2px 5px', fontSize: 9.5 }}
                onClick={() => commitWorkspaceScratchpad(ws, transformScratchpadComponents(wsState, [selected.id], { action: 'rotate90', snap: snapToGrid }))}
              >
                Rot 90°
              </button>
              <button
                data-testid="scratchpad-mirror-selected"
                style={{ ...pillBtn(false, '#38bdf8'), marginRight: 0, marginBottom: 0, padding: '2px 5px', fontSize: 9.5 }}
                onClick={() => commitWorkspaceScratchpad(ws, transformScratchpadComponents(wsState, [selected.id], { action: 'mirrorX', snap: snapToGrid }))}
              >
                Mirror
              </button>
              <button
                data-testid="scratchpad-copy-selected"
                style={{ ...pillBtn(false, '#a855f7'), marginRight: 0, marginBottom: 0, padding: '2px 5px', fontSize: 9.5 }}
                onClick={() => commitWorkspaceScratchpad(ws, transformScratchpadComponents(wsState, [selected.id], { action: 'copy', snap: snapToGrid }))}
              >
                Copy
              </button>
            </div>
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 4, marginBottom: 4 }}>
            <label style={{ fontSize: 10, color: '#94a3b8' }}>
              Label
              <input
                style={inputStyle}
                value={selected.label ?? ''}
                onChange={(e) => commitWorkspaceScratchpad(ws, updateScratchpadComponent(wsState, selected.id, { label: e.target.value }))}
              />
            </label>
            <label style={{ fontSize: 10, color: '#94a3b8' }}>
              Nodes
              <input
                style={inputStyle}
                value={selected.nodes.join(', ')}
                onChange={(e) =>
                  commitWorkspaceScratchpad(
                    ws,
                    updateScratchpadComponent(wsState, selected.id, {
                      nodes: e.target.value.split(',').map((s) => s.trim()).filter(Boolean),
                    })
                  )
                }
              />
            </label>
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 4, marginBottom: 4 }}>
            <label style={{ fontSize: 10, color: '#94a3b8' }}>
              X pos
              <input
                type="number"
                step={0.35}
                style={inputStyle}
                value={selected.position[0]}
                onChange={(e) => {
                  const x = Number(e.target.value);
                  if (Number.isFinite(x)) {
                    commitWorkspaceScratchpad(ws, updateScratchpadComponent(wsState, selected.id, { position: [x, selected.position[1]] }));
                  }
                }}
              />
            </label>
            <label style={{ fontSize: 10, color: '#94a3b8' }}>
              Z pos
              <input
                type="number"
                step={0.35}
                style={inputStyle}
                value={selected.position[1]}
                onChange={(e) => {
                  const z = Number(e.target.value);
                  if (Number.isFinite(z)) {
                    commitWorkspaceScratchpad(ws, updateScratchpadComponent(wsState, selected.id, { position: [selected.position[0], z] }));
                  }
                }}
              />
            </label>
          </div>
          {selected.params && Object.keys(selected.params).length > 0 && (
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 4 }}>
              {Object.entries(selected.params).map(([k, v]) => (
                <label key={k} style={{ fontSize: 10, color: '#94a3b8' }}>
                  {k}
                  <input
                    style={inputStyle}
                    value={String(v ?? '')}
                    onChange={(e) => handleParamChange(selected, k, e.target.value)}
                  />
                </label>
              ))}
            </div>
          )}
        </div>
      )}

      <div style={{ marginTop: 8, borderTop: '1px solid rgba(148,163,184,0.14)', paddingTop: 6 }}>
        <div style={{ fontSize: 10.5, color: '#cbd5e1', fontWeight: 600, marginBottom: 4 }}>
          Hierarchical Subcircuits &amp; Reusable Macros ({Object.keys(macroLibrary).length})
        </div>
        <div style={{ display: 'flex', gap: 4, marginBottom: 4 }}>
          <input
            data-testid="scratchpad-macro-name"
            style={inputStyle}
            placeholder="Macro name (e.g. full_adder)"
            value={macroName}
            onChange={(e) => setMacroName(e.target.value)}
          />
          <button
            data-testid="scratchpad-save-macro"
            disabled={wsState.components.length === 0}
            style={{ ...pillBtn(true, '#6366f1'), marginRight: 0, marginBottom: 0, whiteSpace: 'nowrap' }}
            onClick={handleSaveAsMacro}
          >
            Group → Macro
          </button>
        </div>
        {Object.values(macroLibrary).length > 0 && (
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, marginBottom: 4 }}>
            {Object.values(macroLibrary).map((m) => (
              <button
                key={m.id}
                data-testid={`scratchpad-inst-macro-${m.id}`}
                style={pillBtn(false, '#818cf8')}
                onClick={() => handleInstantiateMacro(m)}
                title={`Instantiate ${m.name} (${m.ports.length} ports)`}
              >
                + {m.name} ({m.ports.length}p)
              </button>
            ))}
          </div>
        )}
        {macroExportPreview && (
          <pre
            data-testid="scratchpad-macro-export-preview"
            style={{
              margin: '4px 0 0 0',
              padding: 5,
              maxHeight: 84,
              overflow: 'auto',
              background: '#060b14',
              border: '1px solid #2b3a4e',
              borderRadius: 4,
              fontSize: 9,
              color: '#cbd5e1',
            }}
          >
            {macroExportPreview}
          </pre>
        )}
      </div>

      {wsState.wires.length > 0 && (
        <div style={{ marginTop: 6, borderTop: '1px solid rgba(148,163,184,0.14)', paddingTop: 4 }}>
          <div style={{ fontSize: 10, color: '#94a3b8', marginBottom: 2 }}>Wires ({wsState.wires.length}):</div>
          {wsState.wires.map((w, idx) => (
            <div key={`${w.from}-${w.fromPin ?? ''}-${w.to}-${w.toPin ?? ''}-${idx}`} style={{ display: 'flex', justifyContent: 'space-between', fontSize: 10.5, fontFamily: 'monospace', color: '#cbd5e1', marginBottom: 2 }}>
              <span>
                {w.from}{w.fromPin ? `.${w.fromPin}` : ''} -&gt; {w.to}{w.toPin ? `.${w.toPin}` : ''}
                {w.busName ? ` [${w.busName}]` : ''}
              </span>
              <button
                style={{ background: 'none', border: '1px solid #475569', color: '#fca5a5', borderRadius: 4, cursor: 'pointer', fontSize: 9.5, padding: '0 4px' }}
                onClick={() => commitWorkspaceScratchpad(ws, disconnectScratchpadWire(wsState, w.from, w.to, w.fromPin, w.toPin))}
              >
                cut
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}