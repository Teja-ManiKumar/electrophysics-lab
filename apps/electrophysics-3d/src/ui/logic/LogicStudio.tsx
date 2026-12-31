import React, { useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { store, flashToast, type LogicWorkspaceState } from '../../state/store.js';
import { COMMAND_TYPES, historyManager } from '../../state/history.js';
import { kernelClient } from '../../desktop/kernelClient.js';
import { LogicHdlTimingPanel } from './LogicHdlTimingPanel.js';
import { Wave5LogicPanel } from './Wave5LogicPanel.js';
import { V3RtlCompilerPanel } from './V3RtlCompilerPanel.js';
import { LogicHazardSynthPanel } from './LogicHazardSynthPanel.js';
import { PhysicsTransparencyCard } from '../cad/PhysicsTransparencyCard.js';
import { placeCustomIcOnPcb } from '../../bays/board/pcbLayoutModel.mjs';
import {
  RADIX_CONFIGS,
  evaluateAluModel,
  exportCustomIcToVerilog,
  getRadixSpec,
  packageCustomIc,
  simulateLogicCircuit,
  validateCustomIcPackage,
  validateLogicCircuit,
} from './logicEngine.js';

type AluKernelInfo = { icId: string; radix: number; width: number; radixEconomy: number };
const aluKernelCache = new Map<string, AluKernelInfo>();
const aluInFlight = new Map<string, Promise<AluKernelInfo | null>>();
const analyzeCache = new Map<string, { rowCount: number | null; marginV: number | null }>();

function fetchKernelAlu(fam: 'binary' | 'balanced_ternary' | 'unbalanced_ternary' | 'q4'): Promise<AluKernelInfo | null> {
  const cached = aluKernelCache.get(fam);
  if (cached) return Promise.resolve(cached);
  const existing = aluInFlight.get(fam);
  if (existing) return existing;
  const req = kernelClient.dispatch('logic', { kind: 'logicAlu', family: fam }).then((res) => {
    aluInFlight.delete(fam);
    if (!res.admitted || !res.data) return null;
    const info: AluKernelInfo = {
      icId: String(res.data.icId ?? ''),
      radix: Number(res.data.radix ?? 4),
      width: Number(res.data.width ?? 1),
      radixEconomy: Number(res.data.radixEconomy ?? 0),
    };
    aluKernelCache.set(fam, info);
    return info;
  });
  aluInFlight.set(fam, req);
  return req;
}

const getStore = () => store.get();
const subscribeStore = (fn: () => void) => store.subscribe(fn);

interface LogicStudioProps {
  onClose: () => void;
}

const GATES_BY_FAMILY: Record<string, string[]> = {
  binary: ['AND', 'OR', 'NAND', 'NOR', 'XOR', 'NOT', 'BUF'],
  'ternary-balanced': ['AND', 'OR', 'NAND', 'NOR', 'XOR', 'NOT'],
  'ternary-unbalanced': ['AND', 'OR', 'NAND', 'NOR', 'XOR', 'NOT'],
  q4: ['AND', 'OR', 'NAND', 'NOR', 'XOR', 'Q4_INV', 'Q4_HALF_ADDER', 'Q4_THRESH_DET'],
  custom: ['AND', 'OR', 'NAND', 'NOR', 'XOR', 'NOT'],
};

export function LogicStudio({ onClose }: LogicStudioProps): React.ReactElement {
  const snap = useSyncExternalStore(subscribeStore, getStore);
  const logic = snap.logic;

  const [tab, setTab] = useState<'builder' | 'packager' | 'alu' | 'hdl' | 'wave5' | 'rtl_v3' | 'hazard_synth'>('builder');
  const [icIdInput, setIcIdInput] = useState('q4_and_macro');
  const [icLabelInput, setIcLabelInput] = useState('Q4 AND Macro');
  const [importText, setImportText] = useState('');
  const [kernelTruthRows, setKernelTruthRows] = useState<number | null>(null);
  const [kernelMarginV, setKernelMarginV] = useState<number | null>(null);
  const [kernelAluInfo, setKernelAluInfo] = useState<{ icId: string; radix: number; width: number; radixEconomy: number } | null>(null);

  const spec = useMemo(() => getRadixSpec(logic.family, logic.customRadix, logic.customAlphabet ?? null), [logic.family, logic.customRadix, logic.customAlphabet]);
  const sim = useMemo(() => simulateLogicCircuit(logic), [logic]);
  const aluEval = useMemo(
    () => evaluateAluModel(logic.alu.family, logic.alu.opcode, logic.alu.operandA, logic.alu.operandB),
    [logic.alu.family, logic.alu.opcode, logic.alu.operandA, logic.alu.operandB]
  );

  // Sync truth table & margin checks through WP-8.1 kernelClient (ep-logic::truth_table)
  useEffect(() => {
    let alive = true;
    const primaryGate = logic.gates[logic.gates.length - 1]?.kind ?? 'AND';
    const kernelGate = ['AND', 'OR', 'NAND', 'NOR', 'XOR', 'NOT'].includes(primaryGate) ? primaryGate : 'AND';
    const key = `${spec.radix}:${kernelGate}`;
    const cached = analyzeCache.get(key);
    if (cached) {
      setKernelTruthRows(cached.rowCount);
      setKernelMarginV(cached.marginV);
      return () => { alive = false; };
    }
    void kernelClient.dispatch('logic', { kind: 'logicAnalyze', radix: spec.radix, gate: kernelGate }).then((res) => {
      if (!alive || !res.admitted || !res.data) return;
      const entry = {
        rowCount: typeof res.data.rowCount === 'number' ? res.data.rowCount : null,
        marginV: typeof res.data.nominalNoiseMarginV === 'number' ? res.data.nominalNoiseMarginV : null,
      };
      analyzeCache.set(key, entry);
      setKernelTruthRows(entry.rowCount);
      setKernelMarginV(entry.marginV);
    });
    return () => { alive = false; };
  }, [spec.radix, logic.gates]);

  // Sync hierarchical ALU composer through WP-8.1 kernelClient only when ALU tab is active
  useEffect(() => {
    if (tab !== 'alu') return;
    let alive = true;
    const fam = logic.alu.family === 'ternary-balanced'
      ? 'balanced_ternary'
      : logic.alu.family === 'ternary-unbalanced'
      ? 'unbalanced_ternary'
      : (logic.alu.family as 'binary' | 'q4');
    setKernelAluInfo(aluKernelCache.get(fam) ?? null);
    void fetchKernelAlu(fam).then((info) => {
      if (alive && info) setKernelAluInfo(info);
    });
    return () => { alive = false; };
  }, [tab, logic.alu.family]);

  const applyValidatedLogic = (candidate: LogicWorkspaceState, successToast?: string): boolean => {
    const check = validateLogicCircuit(candidate);
    if (!check.ok) {
      const reason = check.reason ?? 'Circuit validation refused';
      store.set({ logic: { ...logic, lastRefusal: reason } });
      flashToast(reason);
      return false;
    }
    const before = {
      family: logic.family,
      customRadix: logic.customRadix,
      gates: logic.gates.map((g) => ({ ...g })),
      wires: logic.wires.map((w) => ({ ...w })),
      inputs: { ...logic.inputs },
    };
    const after = {
      family: candidate.family,
      customRadix: candidate.customRadix,
      gates: candidate.gates.map((g) => ({ ...g })),
      wires: candidate.wires.map((w) => ({ ...w })),
      inputs: { ...candidate.inputs },
    };
    const prevSnapshot = JSON.stringify(before);
    const nextHistory = [...logic.undoStack, prevSnapshot].slice(-200);
    const cmd = {
      type: COMMAND_TYPES.SetParam,
      workspace: 'logic',
      label: successToast || 'Edit logic circuit',
      payload: { before, after },
      memBytes: prevSnapshot.length * 4,
      apply() {
        const cur = store.get().logic;
        store.set({ logic: { ...cur, ...after, lastRefusal: null } });
      },
      revert() {
        const cur = store.get().logic;
        store.set({ logic: { ...cur, ...before, lastRefusal: null } });
      },
    };
    historyManager.push(cmd as never, {} as never);
    store.set({
      logic: {
        ...candidate,
        lastRefusal: null,
        undoStack: nextHistory,
        redoStack: [],
      },
    });
    if (successToast) flashToast(successToast);
    return true;
  };

  const handleFamilyChange = (nextFamily: string) => {
    const nextSpec = getRadixSpec(nextFamily, logic.customRadix);
    const r = nextSpec.radix;
    const nextGates = logic.gates.map((g) => ({ ...g, radix: r }));
    const nextWires = logic.wires.map((w) => ({ ...w, fromRadix: r, toRadix: r }));
    const nextA = Math.min(r - 1, logic.inputs.a);
    const nextB = Math.min(r - 1, logic.inputs.b);
    setIcIdInput(`${nextFamily.replace(/[^a-z0-9]/g, '_')}_${(nextGates[nextGates.length - 1]?.kind ?? 'and').toLowerCase()}`);
    setIcLabelInput(`${nextSpec.label} Macro`);
    applyValidatedLogic(
      {
        ...logic,
        family: nextFamily,
        customAlphabet: nextFamily === 'custom' ? logic.customAlphabet ?? null : null,
        gates: nextGates,
        wires: nextWires,
        inputs: { a: nextA, b: nextB },
      },
      `Switched to ${nextSpec.label}`
    );
  };

  const handleGateKindChange = (kind: string) => {
    const nextGates = logic.gates.map((g, idx) => {
      if (idx !== logic.gates.length - 1) return g;
      const updated = { ...g, kind, label: `${kind}_${idx}` };
      delete updated.subIcId;
      return updated;
    });
    setIcIdInput(`${logic.family.replace(/[^a-z0-9]/g, '_')}_${kind.toLowerCase()}`);
    applyValidatedLogic({ ...logic, gates: nextGates }, `Gate updated to ${kind}`);
  };

  const handleUseSubIcInCircuit = (icId: string) => {
    const pkg = logic.customIcs.find((c) => c.icId === icId);
    if (!pkg) return;
    const r = spec.radix;
    const isReplacingSingle = logic.gates.length === 1 && logic.gates[0].kind !== 'SUB_IC';
    if (isReplacingSingle) {
      const nextGates = [
        { id: 'gate_0', kind: 'SUB_IC', subIcId: pkg.icId, label: `IC:${pkg.icId}`, radix: r, position: [0, 0] as [number, number] },
      ];
      const nextWires = [
        { from: 'IN_A', to: 'gate_0', port: 'a', fromRadix: r, toRadix: r },
        { from: 'IN_B', to: 'gate_0', port: 'b', fromRadix: r, toRadix: r },
        { from: 'gate_0', to: 'OUT_Y', port: 'y', fromRadix: r, toRadix: r },
      ];
      applyValidatedLogic({ ...logic, gates: nextGates, wires: nextWires }, `Loaded Sub-IC "${pkg.icId}" into circuit`);
      setTab('builder');
      return;
    }
    const idx = logic.gates.length;
    const prevId = logic.gates[idx - 1].id;
    const newId = `gate_${idx}`;
    const nextGates = [
      ...logic.gates,
      { id: newId, kind: 'SUB_IC', subIcId: pkg.icId, label: `IC:${pkg.icId}`, radix: r, position: [0.4 * idx, 0] as [number, number] },
    ];
    const nextWires = logic.wires
      .filter((w) => w.to !== 'OUT_Y')
      .concat([
        { from: prevId, to: newId, port: 'a', fromRadix: r, toRadix: r },
        { from: 'IN_B', to: newId, port: 'b', fromRadix: r, toRadix: r },
        { from: newId, to: 'OUT_Y', port: 'y', fromRadix: r, toRadix: r },
      ]);
    applyValidatedLogic({ ...logic, gates: nextGates, wires: nextWires }, `Chained Sub-IC "${pkg.icId}" as ${newId}`);
    setTab('builder');
  };

  const handlePlaceIcOnPcb = (icId: string) => {
    const pkg = logic.customIcs.find((c) => c.icId === icId);
    if (!pkg) return;
    try {
      const nextPcb = placeCustomIcOnPcb(snap.board.pcbAssembly as any, pkg);
      const placed = nextPcb.footprints[nextPcb.footprints.length - 1];
      store.set({
        board: {
          ...snap.board,
          viewMode: 'pcb',
          pcbAssembly: nextPcb as unknown as Record<string, unknown>,
        },
      });
      flashToast(`Placed Custom IC "${pkg.icId}" on PCB as ${placed.refdes} (${placed.package})`);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      store.set({ logic: { ...logic, lastRefusal: msg } });
      flashToast(msg);
    }
  };

  const handleExportIcVerilog = (icId: string) => {
    const pkg = logic.customIcs.find((c) => c.icId === icId);
    if (!pkg) return;
    try {
      const verilog = exportCustomIcToVerilog(pkg, logic.customIcs);
      setImportText(verilog);
      flashToast(`Exported Verilog-2005 for "${pkg.icId}" (ready for Silicon RTL-to-GDS)`);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      store.set({ logic: { ...logic, lastRefusal: msg } });
      flashToast(msg);
    }
  };

  const handleAddStageGate = () => {
    const idx = logic.gates.length;
    const prevId = logic.gates[idx - 1].id;
    const newId = `gate_${idx}`;
    const r = spec.radix;
    const nextGates = [
      ...logic.gates,
      { id: newId, kind: 'BUF', label: `BUF_${idx}`, radix: r, position: [0.4 * idx, 0] as [number, number] },
    ];
    const nextWires = logic.wires
      .filter((w) => w.to !== 'OUT_Y')
      .concat([
        { from: prevId, to: newId, port: 'a', fromRadix: r, toRadix: r },
        { from: newId, to: 'OUT_Y', port: 'y', fromRadix: r, toRadix: r },
      ]);
    applyValidatedLogic({ ...logic, gates: nextGates, wires: nextWires }, `Added stage ${newId}`);
  };

  const handleAttemptMixedRadixWire = () => {
    const wrongRadix = spec.radix === 2 ? 4 : 2;
    const badCandidate: LogicWorkspaceState = {
      ...logic,
      wires: [
        ...logic.wires,
        { from: 'IN_A', to: logic.gates[0].id, port: 'bad_mix', fromRadix: wrongRadix, toRadix: spec.radix },
      ],
    };
    applyValidatedLogic(badCandidate);
  };

  const handleUndo = () => {
    if (logic.undoStack.length === 0) return;
    const prevRaw = logic.undoStack[logic.undoStack.length - 1];
    const prev = JSON.parse(prevRaw);
    const curRaw = JSON.stringify({
      family: logic.family,
      customRadix: logic.customRadix,
      gates: logic.gates,
      wires: logic.wires,
      inputs: logic.inputs,
    });
    store.set({
      logic: {
        ...logic,
        ...prev,
        lastRefusal: null,
        undoStack: logic.undoStack.slice(0, -1),
        redoStack: [...logic.redoStack, curRaw],
      },
    });
    flashToast('Undo logic edit');
  };

  const handleRedo = () => {
    if (logic.redoStack.length === 0) return;
    const nextRaw = logic.redoStack[logic.redoStack.length - 1];
    const next = JSON.parse(nextRaw);
    const curRaw = JSON.stringify({
      family: logic.family,
      customRadix: logic.customRadix,
      gates: logic.gates,
      wires: logic.wires,
      inputs: logic.inputs,
    });
    store.set({
      logic: {
        ...logic,
        ...next,
        lastRefusal: null,
        undoStack: [...logic.undoStack, curRaw],
        redoStack: logic.redoStack.slice(0, -1),
      },
    });
    flashToast('Redo logic edit');
  };

  const handlePackageIc = async () => {
    try {
      const pkg = await packageCustomIc(logic, { icId: icIdInput, label: icLabelInput });
      const filtered = logic.customIcs.filter((c) => c.icId !== pkg.icId);
      const nextIcs = [...filtered, pkg];
      const serialized = JSON.stringify(pkg, null, 2);
      setImportText(serialized);
      store.set({
        logic: {
          ...logic,
          customIcs: nextIcs,
          selectedIcId: pkg.icId,
          lastRefusal: null,
        },
      });
      flashToast(`Packaged Custom 3D IC "${pkg.icId}" (SHA-256 sealed)`);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      store.set({ logic: { ...logic, lastRefusal: msg } });
      flashToast(msg);
    }
  };

  const handleImportIc = async () => {
    try {
      const pkg = await validateCustomIcPackage(importText, logic.customIcs);
      const filtered = logic.customIcs.filter((c) => c.icId !== pkg.icId);
      store.set({
        logic: {
          ...logic,
          customIcs: [...filtered, pkg],
          selectedIcId: pkg.icId,
          lastRefusal: null,
        },
      });
      flashToast(`Imported verified Custom IC "${pkg.icId}"`);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      store.set({ logic: { ...logic, lastRefusal: msg } });
      flashToast(msg);
    }
  };

  const handleInstantiateIc = (icId: string) => {
    const pkg = logic.customIcs.find((c) => c.icId === icId);
    if (!pkg) return;
    const idx = logic.instantiatedIcs.length;
    const instanceId = `${pkg.icId}_inst_${idx + 1}`;
    const nextInstances = [
      ...logic.instantiatedIcs,
      {
        instanceId,
        icId: pkg.icId,
        label: pkg.label || pkg.icId,
        radixDomain: pkg.radixDomain,
        pinCount: pkg.pins.length,
        widthUm: pkg.footprint.dimensionsUm.w,
        heightUm: pkg.footprint.dimensionsUm.h,
        position: [0.85 + (idx % 2) * 1.15, -0.85 + Math.floor(idx / 2) * 0.85] as [number, number],
      },
    ];
    store.set({
      logic: {
        ...logic,
        instantiatedIcs: nextInstances,
        selectedIcId: pkg.icId,
        lastRefusal: null,
      },
    });
    flashToast(`Instantiated Custom 3D IC "${instanceId}" in viewport`);
  };

  return (
    <div
      data-testid="logic-studio-panel"
      className="ep-scroll"
      style={{
        position: 'absolute',
        top: 0,
        right: 0,
        bottom: 0,
        width: 404,
        maxWidth: 'calc(100vw - 48px)',
        background: 'var(--ep-bg-panel)',
        borderLeft: '1px solid var(--ep-border-hairline)',
        borderRadius: 0,
        padding: '12px 12px 16px',
        zIndex: 90,
        display: 'flex',
        flexDirection: 'column',
        gap: 10,
        color: 'var(--ep-text-primary)',
        fontSize: 12,
        overflowY: 'auto',
        boxShadow: 'var(--ep-shadow-panel)',
      }}
    >
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', paddingBottom: 8, borderBottom: '1px solid var(--ep-border-hairline)' }}>
        <div>
          <div style={{ fontWeight: 600, fontSize: 13.5, color: 'var(--ep-text-primary)' }}>Logic &amp; Custom ICs Studio</div>
          <div className="ep-mono-num" style={{ fontSize: 11, color: 'var(--ep-text-secondary)' }}>
            {spec.label} · NM {spec.noiseMarginV.toFixed(3)} V · E(R)={spec.radixEconomy.toFixed(3)}
          </div>
        </div>
        <div style={{ display: 'flex', gap: 4 }}>
          <button
            data-testid="logic-undo-btn"
            onClick={handleUndo}
            disabled={logic.undoStack.length === 0}
            style={miniBtn}
            title="Undo logic edit"
          >
            Undo
          </button>
          <button
            data-testid="logic-redo-btn"
            onClick={handleRedo}
            disabled={logic.redoStack.length === 0}
            style={miniBtn}
            title="Redo logic edit"
          >
            Redo
          </button>
          <button onClick={onClose} style={miniBtn} title="Close Logic Studio">
            ✕
          </button>
        </div>
      </div>

      {/* Studio mode tabs */}
      <PhysicsTransparencyCard
        labId="logic"
        telemetry={{
          radix: spec.radix,
          vddV: snap.vddSlider,
        }}
      />
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 3, padding: 3, background: 'var(--ep-bg-void)', border: '1px solid var(--ep-border-hairline)', borderRadius: 6 }}>
        {(
          [
            ['builder', 'Circuit'],
            ['packager', 'Custom ICs'],
            ['wave5', '7-State & Equiv'],
            ['alu', 'ALU'],
            ['hdl', 'HDL / STA'],
            ['rtl_v3', 'RTL V3'],
            ['hazard_synth', 'Hazard / QM / FSM'],
          ] as Array<['builder' | 'packager' | 'alu' | 'hdl' | 'wave5' | 'rtl_v3' | 'hazard_synth', string]>
        ).map(([id, title]) => (
          <button
            key={id}
            data-testid={`logic-tab-${id}`}
            onClick={() => setTab(id)}
            style={{
              background: tab === id ? 'var(--ep-accent-soft)' : 'transparent',
              color: tab === id ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
              border: tab === id ? '1px solid var(--ep-accent-border)' : '1px solid transparent',
              borderRadius: 4,
              padding: '5px 6px',
              cursor: 'pointer',
              fontWeight: tab === id ? 600 : 500,
              fontSize: 11,
              whiteSpace: 'nowrap',
            }}
          >
            {title}
          </button>
        ))}
      </div>

      {logic.lastRefusal && (
        <div
          data-testid="logic-refusal-banner"
          style={{
            background: 'rgba(179, 32, 32, 0.22)',
            border: '1px solid rgba(240, 122, 79, 0.55)',
            color: '#ff9c7a',
            borderRadius: 6,
            padding: '6px 8px',
            fontSize: 11,
            fontFamily: 'var(--ep-font-mono)',
            fontVariantNumeric: 'tabular-nums',
          }}
        >
          {logic.lastRefusal}
        </div>
      )}

      {tab === 'builder' && (
        <>
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ color: '#8fa0b4', fontSize: 11 }}>Radix Family</span>
              <select
                data-testid="logic-family-select"
                value={logic.family}
                onChange={(e) => handleFamilyChange(e.target.value)}
                style={selectStyle}
              >
                {Object.values(RADIX_CONFIGS).map((cfg) => (
                  <option key={cfg.id} value={cfg.id}>
                    {cfg.label}
                  </option>
                ))}
              </select>
            </label>

            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ color: '#8fa0b4', fontSize: 11 }}>Primary Gate</span>
              <select
                data-testid="logic-gate-select"
                value={logic.gates[logic.gates.length - 1]?.kind ?? 'AND'}
                onChange={(e) => handleGateKindChange(e.target.value)}
                style={selectStyle}
              >
                {(GATES_BY_FAMILY[logic.family] || GATES_BY_FAMILY.q4).map((g) => (
                  <option key={g} value={g}>
                    {g}
                  </option>
                ))}
                {Array.isArray(logic.customOperators) && logic.customOperators.length > 0 && (
                  <optgroup label="Custom Operators">
                    {logic.customOperators.map((op) => (
                      <option key={op.name} value={op.name}>
                        {op.name}
                      </option>
                    ))}
                  </optgroup>
                )}
              </select>
            </label>
          </div>

          {logic.family === 'custom' && (
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
              <label style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <span style={{ color: '#8fa0b4', fontSize: 11 }}>Custom Radix R (2..16):</span>
                <input
                  data-testid="logic-custom-radix-input"
                  type="number"
                  min={2}
                  max={16}
                  value={logic.customRadix}
                  onChange={(e) => {
                    const r = Math.max(2, Math.min(16, Math.floor(Number(e.target.value) || 5)));
                    const nextGates = logic.gates.map((g) => ({ ...g, radix: r }));
                    const nextWires = logic.wires.map((w) => ({ ...w, fromRadix: r, toRadix: r }));
                    applyValidatedLogic({
                      ...logic,
                      customRadix: r,
                      customAlphabet: null,
                      gates: nextGates,
                      wires: nextWires,
                      inputs: { a: Math.min(r - 1, logic.inputs.a), b: Math.min(r - 1, logic.inputs.b) },
                    });
                  }}
                  style={{ ...selectStyle, width: 70 }}
                />
              </label>
              {logic.customAlphabet && (
                <span className="ep-mono-num" style={{ fontSize: 10.5, color: 'var(--ep-ok)' }}>
                  Alphabet: {logic.customAlphabet.name}
                </span>
              )}
            </div>
          )}

          {/* Stimulus controls */}
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, background: '#141820', padding: 8, borderRadius: 6, border: '1px solid #2b3340' }}>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ color: '#8fa0b4', fontSize: 11 }}>Input A ({spec.levelsV[logic.inputs.a]?.toFixed(2)} V)</span>
              <select
                data-testid="logic-input-a"
                value={logic.inputs.a}
                onChange={(e) => applyValidatedLogic({ ...logic, inputs: { ...logic.inputs, a: Number(e.target.value) } })}
                style={selectStyle}
              >
                {(spec.digitLabels as string[]).map((lbl: string, idx: number) => (
                  <option key={idx} value={idx}>
                    {lbl} ({spec.levelsV[idx]?.toFixed(2)} V)
                  </option>
                ))}
              </select>
            </label>

            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ color: '#8fa0b4', fontSize: 11 }}>Input B ({spec.levelsV[logic.inputs.b]?.toFixed(2)} V)</span>
              <select
                data-testid="logic-input-b"
                value={logic.inputs.b}
                onChange={(e) => applyValidatedLogic({ ...logic, inputs: { ...logic.inputs, b: Number(e.target.value) } })}
                style={selectStyle}
              >
                {(spec.digitLabels as string[]).map((lbl: string, idx: number) => (
                  <option key={idx} value={idx}>
                    {lbl} ({spec.levelsV[idx]?.toFixed(2)} V)
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
            <button data-testid="logic-add-stage-btn" onClick={handleAddStageGate} style={miniBtn}>
              + Add Buffer Stage ({logic.gates.length} gates)
            </button>
            <button data-testid="logic-mixed-radix-btn" onClick={handleAttemptMixedRadixWire} style={miniBtn}>
              Test Mixed-Radix Guard
            </button>
          </div>

          {sim.ok && sim.truthTable && typeof sim.outputV === 'number' && (
            <div
              data-testid="logic-sim-readout"
              style={{
                background: '#141820',
                border: '1px solid #2b3340',
                borderRadius: 6,
                padding: 8,
                fontFamily: 'var(--ep-font-mono)',
                fontVariantNumeric: 'tabular-nums',
                fontSize: 11,
                display: 'flex',
                flexDirection: 'column',
                gap: 4,
              }}
            >
              <div>
                Output Y: <b style={{ color: '#8ef0b2' }}>digit {sim.outputDigit}</b> ({sim.outputV.toFixed(3)} V)
              </div>
              <div>
                Noise Margin: <b>{sim.noiseMarginV.toFixed(3)} V</b>
                {kernelMarginV !== null ? ` (kernel ${kernelMarginV.toFixed(3)} V)` : ''} · Levels: [{sim.levelsV.join(', ')}] V
              </div>
              <div>
                Truth Table ({sim.truthTable.length} rows{kernelTruthRows !== null ? `, kernel ${kernelTruthRows} rows` : ''}):
              </div>
              <div style={{ maxHeight: 170, overflowY: 'auto', border: '1px solid #262e3a', borderRadius: 4 }}>
                <table data-testid="logic-truth-table" style={{ width: '100%', borderCollapse: 'collapse', fontSize: 11 }}>
                  <thead>
                    <tr style={{ background: '#1c232e', color: '#8fa0b4', textAlign: 'left' }}>
                      <th style={{ padding: '3px 6px' }}>Inputs</th>
                      <th style={{ padding: '3px 6px' }}>Y (digit)</th>
                      <th style={{ padding: '3px 6px' }}>Y (V)</th>
                    </tr>
                  </thead>
                  <tbody>
                    {(sim.truthTable as Array<{ inputs: number[]; output: number; voltageV: number }>).map((row, idx) => {
                      const active = row.inputs[0] === logic.inputs.a && (row.inputs.length === 1 || row.inputs[1] === logic.inputs.b);
                      return (
                        <tr
                          key={idx}
                          style={{
                            background: active ? 'rgba(216, 160, 58, 0.2)' : 'transparent',
                            borderTop: '1px solid #222933',
                          }}
                        >
                          <td style={{ padding: '2px 6px' }}>({row.inputs.join(', ')})</td>
                          <td style={{ padding: '2px 6px', fontWeight: active ? 700 : 400 }}>{row.output}</td>
                          <td style={{ padding: '2px 6px' }}>{row.voltageV.toFixed(2)} V</td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            </div>
          )}
        </>
      )}

      {tab === 'packager' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div style={{ color: '#8fa0b4', fontSize: 11 }}>
            Package the current {spec.label} circuit into a SHA-256 sealed <code>invention-lab/custom-ic/1</code> 3D macro-cell.
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6 }}>
            <input
              data-testid="custom-ic-id-input"
              value={icIdInput}
              onChange={(e) => setIcIdInput(e.target.value)}
              placeholder="ic_id (snake_case)"
              style={selectStyle}
            />
            <input
              data-testid="custom-ic-label-input"
              value={icLabelInput}
              onChange={(e) => setIcLabelInput(e.target.value)}
              placeholder="Macro label"
              style={selectStyle}
            />
          </div>
          <div style={{ display: 'flex', gap: 6 }}>
            <button data-testid="package-custom-ic-btn" onClick={() => { void handlePackageIc(); }} style={primaryBtn}>
              Package as Custom 3D IC
            </button>
            {logic.selectedIcId && (
              <button
                data-testid="instantiate-custom-ic-btn"
                onClick={() => handleInstantiateIc(logic.selectedIcId!)}
                style={miniBtn}
              >
                Instantiate in 3D ({logic.instantiatedIcs.length})
              </button>
            )}
          </div>

          {logic.customIcs.length > 0 && (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
              <div style={{ fontSize: 11, color: '#8fa0b4' }}>Packaged Custom ICs ({logic.customIcs.length}):</div>
              {logic.customIcs.map((ic) => (
                <div
                  key={ic.icId}
                  data-testid={`custom-ic-card-${ic.icId}`}
                  style={{
                    background: '#141820',
                    border: '1px solid #2b3340',
                    borderRadius: 6,
                    padding: '6px 8px',
                    display: 'flex',
                    justifyContent: 'space-between',
                    alignItems: 'center',
                    fontFamily: 'var(--ep-font-mono)',
                    fontVariantNumeric: 'tabular-nums',
                    fontSize: 11,
                  }}
                >
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                    <div>
                      <b>{ic.icId}</b> ({ic.radixDomain}, {ic.pins.length} pins
                      {(ic.implementation as Record<string, unknown>)?.kind === 'subICs' ? ', hierarchical' : ''})
                    </div>
                  </div>
                  <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
                    <button
                      data-testid={`custom-ic-use-sub-${ic.icId}`}
                      onClick={() => handleUseSubIcInCircuit(ic.icId)}
                      style={{ ...miniBtn, fontSize: 10 }}
                    >
                      Use Sub-IC
                    </button>
                    <button
                      data-testid={`custom-ic-pcb-${ic.icId}`}
                      onClick={() => handlePlaceIcOnPcb(ic.icId)}
                      style={{ ...miniBtn, fontSize: 10 }}
                    >
                      Place PCB
                    </button>
                    <button
                      data-testid={`custom-ic-verilog-${ic.icId}`}
                      onClick={() => handleExportIcVerilog(ic.icId)}
                      style={{ ...miniBtn, fontSize: 10 }}
                    >
                      Verilog
                    </button>
                    <button
                      onClick={() => handleInstantiateIc(ic.icId)}
                      style={{ ...miniBtn, fontSize: 10 }}
                    >
                      Instantiate 3D
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}

          <label style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <span style={{ color: '#8fa0b4', fontSize: 11 }}>Custom IC JSON (Export / Fail-Closed Import)</span>
            <textarea
              data-testid="custom-ic-json-textarea"
              value={importText}
              onChange={(e) => setImportText(e.target.value)}
              rows={7}
              placeholder='Paste "invention-lab/custom-ic/1" JSON here...'
              style={{ ...selectStyle, fontFamily: 'var(--ep-font-mono)', fontVariantNumeric: 'tabular-nums', fontSize: 10.5, resize: 'vertical' }}
            />
          </label>
          <button data-testid="import-custom-ic-btn" onClick={() => { void handleImportIc(); }} style={miniBtn}>
            Import &amp; Verify Custom IC JSON
          </button>
        </div>
      )}

      {tab === 'alu' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div style={{ color: '#8fa0b4', fontSize: 11 }}>
            Hierarchical ALU composer backed by <code>ep-logic::AluComposer</code> across Binary, Balanced/Unbalanced Ternary, and Q4.
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ color: '#8fa0b4', fontSize: 11 }}>ALU Radix Family</span>
              <select
                data-testid="alu-family-select"
                value={logic.alu.family}
                onChange={(e) => {
                  const nextFam = e.target.value;
                  const nextR = getRadixSpec(nextFam).radix;
                  store.set({
                    logic: {
                      ...logic,
                      alu: {
                        ...logic.alu,
                        family: nextFam,
                        operandA: Math.min(nextR - 1, logic.alu.operandA),
                        operandB: Math.min(nextR - 1, logic.alu.operandB),
                      },
                    },
                  });
                }}
                style={selectStyle}
              >
                <option value="binary">Binary ALU (R=2)</option>
                <option value="ternary-balanced">Balanced Ternary ALU (R=3)</option>
                <option value="ternary-unbalanced">Unbalanced Ternary ALU (R=3)</option>
                <option value="q4">Quaternary Q4 ALU (R=4)</option>
              </select>
            </label>

            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ color: '#8fa0b4', fontSize: 11 }}>Opcode</span>
              <select
                data-testid="alu-opcode-select"
                value={logic.alu.opcode}
                onChange={(e) =>
                  store.set({ logic: { ...logic, alu: { ...logic.alu, opcode: e.target.value } } })
                }
                style={selectStyle}
              >
                {['ADD', 'SUB', 'AND', 'OR', 'XOR'].map((op) => (
                  <option key={op} value={op}>
                    {op}
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ color: '#8fa0b4', fontSize: 11 }}>Operand A (0..{aluEval.radix - 1})</span>
              <input
                data-testid="alu-operand-a"
                type="number"
                min={0}
                max={aluEval.radix - 1}
                value={logic.alu.operandA}
                onChange={(e) =>
                  store.set({ logic: { ...logic, alu: { ...logic.alu, operandA: Number(e.target.value) } } })
                }
                style={selectStyle}
              />
            </label>

            <label style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{ color: '#8fa0b4', fontSize: 11 }}>Operand B (0..{aluEval.radix - 1})</span>
              <input
                data-testid="alu-operand-b"
                type="number"
                min={0}
                max={aluEval.radix - 1}
                value={logic.alu.operandB}
                onChange={(e) =>
                  store.set({ logic: { ...logic, alu: { ...logic.alu, operandB: Number(e.target.value) } } })
                }
                style={selectStyle}
              />
            </label>
          </div>

          <div
            data-testid="alu-result-readout"
            style={{
              background: '#141820',
              border: '1px solid #2b3340',
              borderRadius: 6,
              padding: 10,
              fontFamily: 'var(--ep-font-mono)',
              fontVariantNumeric: 'tabular-nums',
              fontSize: 11.5,
              display: 'flex',
              flexDirection: 'column',
              gap: 4,
            }}
          >
            <div>
              Kernel Macro:{' '}
              <b data-testid="alu-kernel-status" style={{ color: kernelAluInfo ? '#ffd18b' : '#8fa0b4' }}>
                {kernelAluInfo ? `${kernelAluInfo.icId} [KERNEL VERIFIED]` : 'composing via ep-logic...'}
              </b>{' '}
              (R={aluEval.radix}, E(R)={aluEval.radixEconomy.toFixed(3)})
            </div>
            <div>
              Operation: <b>{aluEval.operandA} {aluEval.opcode} {aluEval.operandB}</b> → Result = <b style={{ color: '#8ef0b2' }}>{aluEval.result}</b> (carry={aluEval.carry}, {aluEval.voltageV.toFixed(2)} V)
            </div>
          </div>
        </div>
      )}
      {tab === 'hdl' && <LogicHdlTimingPanel />}
      {tab === 'wave5' && <Wave5LogicPanel />}
      {tab === 'rtl_v3' && <V3RtlCompilerPanel />}
      {tab === 'hazard_synth' && <LogicHazardSynthPanel />}
    </div>
  );
}

const selectStyle: React.CSSProperties = {
  background: 'var(--ep-bg-input)',
  color: 'var(--ep-text-primary)',
  border: '1px solid var(--ep-border-strong)',
  borderRadius: 5,
  padding: '4px 6px',
  fontSize: 11.5,
};

const miniBtn: React.CSSProperties = {
  background: 'var(--ep-bg-elevated)',
  color: 'var(--ep-text-primary)',
  border: '1px solid var(--ep-border-strong)',
  borderRadius: 5,
  padding: '4px 8px',
  cursor: 'pointer',
  fontSize: 11,
};

const primaryBtn: React.CSSProperties = {
  background: 'var(--ep-accent)',
  color: '#081018',
  border: '1px solid var(--ep-accent)',
  borderRadius: 5,
  padding: '5px 10px',
  cursor: 'pointer',
  fontFamily: 'var(--ep-font-sans)',
  fontWeight: 700,
  fontSize: 11.5,
};
