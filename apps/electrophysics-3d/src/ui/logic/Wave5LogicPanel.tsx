import React, { useState, useSyncExternalStore } from 'react';
import { store, flashToast } from '../../state/store.js';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { LivePayload } from '../../desktop/contracts.js';
import { circuitToSymbolicSpec } from './logicEngine.js';

const getStore = () => store.get();
const subscribeStore = (fn: () => void) => store.subscribe(fn);

const LOGIC7_STATES = ['0', '1', 'X', 'Z', 'L', 'H', 'W'] as const;

function refusalText(res: unknown, fallback: string): string {
  const rec = (res && typeof res === 'object' ? res : {}) as Record<string, unknown>;
  if (typeof rec.reason === 'string' && rec.reason.length > 0) return rec.reason;
  if (typeof rec.refusalReason === 'string' && rec.refusalReason.length > 0) return rec.refusalReason;
  return fallback;
}

export function Wave5LogicPanel(): React.ReactElement {
  const snap = useSyncExternalStore(subscribeStore, getStore);
  const logic = snap.logic;

  // 1. 7-State Bus Simulator state
  const [drvData, setDrvData] = useState<string>('0');
  const [drvEn, setDrvEn] = useState<string>('0');
  const [busAssist, setBusAssist] = useState<'PULLUP' | 'PULLDOWN' | 'CONTEND_1'>('PULLUP');
  const [bus7Result, setBus7Result] = useState<Record<string, any> | null>(null);
  const [bus7Error, setBus7Error] = useState<string | null>(null);

  // 2. Unrestricted Custom Alphabet & Operator Inventor state
  const [algebraPreset, setAlgebraPreset] = useState<'custom' | 'kleene_k3' | 'lukasiewicz_l3' | 'belnap_fde' | 'gf4'>('belnap_fde');
  const [alphaName, setAlphaName] = useState('Pentavalent Cyclic');
  const [alphaSymbols, setAlphaSymbols] = useState('S0, S1, S2, S3, S4');
  const [opName, setOpName] = useState('MIX5');
  const [opArity, setOpArity] = useState<1 | 2>(2);
  const [opExpr, setOpExpr] = useState('(2 * a + b + 1) % r');
  const [algebraResult, setAlgebraResult] = useState<Record<string, any> | null>(null);
  const [algebraError, setAlgebraError] = useState<string | null>(null);

  // 3. Canonical ROBDD / ROMDD Symbolic Equivalence Prover state
  const [refTarget, setRefTarget] = useState<string>('GATE:AND');
  const [equivResult, setEquivResult] = useState<Record<string, any> | null>(null);
  const [equivError, setEquivError] = useState<string | null>(null);

  const runLogic7 = async () => {
    setBus7Error(null);
    const gates: Array<{ id: string; op: string; inputs: string[]; outputNet: string }> = [
      { id: 'tri0', op: 'TRISTATE', inputs: ['data', 'en'], outputNet: 'bus' },
    ];
    const inputs: Record<string, string> = { data: drvData, en: drvEn };
    if (busAssist === 'PULLUP') {
      gates.push({ id: 'pu0', op: 'PULLUP', inputs: [], outputNet: 'bus' });
    } else if (busAssist === 'PULLDOWN') {
      gates.push({ id: 'pd0', op: 'PULLDOWN', inputs: [], outputNet: 'bus' });
    } else {
      inputs.contend = '1';
      gates.push({ id: 'drv1', op: 'BUF', inputs: ['contend'], outputNet: 'bus' });
    }
    const res = await kernelClient.dispatch('logic', {
      kind: 'logic7State',
      inputs,
      gates,
    });
    if (!res.admitted || !res.data) {
      setBus7Result(null);
      setBus7Error(refusalText(res, '7-state simulation refused'));
      return;
    }
    setBus7Result(res.data as Record<string, any>);
  };

  const runCustomAlgebra = async () => {
    setAlgebraError(null);
    let payload: Extract<LivePayload, { kind: 'logicCustomAlgebra' }>;
    if (algebraPreset !== 'custom') {
      payload = { kind: 'logicCustomAlgebra', preset: algebraPreset };
    } else {
      const symbols = alphaSymbols
        .split(',')
        .map((s) => s.trim())
        .filter((s) => s.length > 0);
      payload = {
        kind: 'logicCustomAlgebra',
        alphabet: { name: alphaName.trim() || 'Custom Algebra', symbols },
        operators: [
          {
            name: opName.trim().toUpperCase() || 'CUSTOM_OP',
            arity: opArity,
            definition: { kind: 'expr', source: opExpr.trim() },
          },
        ],
      };
    }
    const res = await kernelClient.dispatch('logic', payload);
    if (!res.admitted || !res.data) {
      setAlgebraResult(null);
      setAlgebraError(refusalText(res, 'Custom algebra compilation refused'));
      return;
    }
    setAlgebraResult(res.data as Record<string, any>);
  };

  const applyCustomAlgebraToStudio = () => {
    if (!algebraResult || !algebraResult.alphabet || !Array.isArray(algebraResult.compiledOperators)) return;
    const alpha = algebraResult.alphabet as { name: string; radix: number; symbols: string[]; voltagesV?: number[] };
    const compiled = algebraResult.compiledOperators as Array<{ name: string; arity: number; table: number[] }>;
    if (compiled.length === 0) return;
    const primaryOp = compiled[0];
    const r = alpha.radix;
    const nextGates = [
      { id: 'gate_0', kind: primaryOp.name, label: `${primaryOp.name}_0`, radix: r, position: [0, 0] as [number, number] },
    ];
    const nextWires = primaryOp.arity === 1
      ? [
          { from: 'IN_A', to: 'gate_0', port: 'a', fromRadix: r, toRadix: r },
          { from: 'gate_0', to: 'OUT_Y', port: 'y', fromRadix: r, toRadix: r },
        ]
      : [
          { from: 'IN_A', to: 'gate_0', port: 'a', fromRadix: r, toRadix: r },
          { from: 'IN_B', to: 'gate_0', port: 'b', fromRadix: r, toRadix: r },
          { from: 'gate_0', to: 'OUT_Y', port: 'y', fromRadix: r, toRadix: r },
        ];
    store.set({
      logic: {
        ...logic,
        family: 'custom',
        customRadix: r,
        customAlphabet: { name: alpha.name, symbols: alpha.symbols, voltagesV: alpha.voltagesV },
        customOperators: compiled.map((c) => ({ name: c.name, arity: c.arity, table: c.table })),
        gates: nextGates,
        wires: nextWires,
        inputs: { a: Math.min(r - 1, logic.inputs.a), b: Math.min(r - 1, logic.inputs.b) },
        lastRefusal: null,
      },
    });
    flashToast(`Applied "${alpha.name}" (${compiled.length} custom ops) to Logic Studio`);
  };

  const runEquivalenceProof = async () => {
    setEquivError(null);
    try {
      const lhsSpec = circuitToSymbolicSpec(logic, logic.customIcs);
      let rhsCircuit: { inputs: string[]; gates: Array<{ id: string; op: string; inputs: string[] }>; outputs: Record<string, string> };
      const mergedOps = [...lhsSpec.customOperators];

      if (refTarget.startsWith('GATE:')) {
        const op = refTarget.slice('GATE:'.length);
        const isUnary = op === 'NOT' || op === 'BUF' || op === 'Q4_INV';
        rhsCircuit = {
          inputs: ['a', 'b'],
          gates: [{ id: 'ref_0', op, inputs: isUnary ? ['a'] : ['a', 'b'] }],
          outputs: { y: 'ref_0' },
        };
      } else if (refTarget.startsWith('IC:')) {
        const icId = refTarget.slice('IC:'.length);
        const pkg = logic.customIcs.find((c) => c.icId === icId);
        if (!pkg || !pkg.implementation) {
          setEquivError(`Custom IC "${icId}" not found`);
          return;
        }
        const rhsSpec = circuitToSymbolicSpec(
          {
            family: logic.family,
            customRadix: lhsSpec.radix,
            customAlphabet: logic.customAlphabet ?? null,
            customOperators: logic.customOperators ?? [],
            gates: (pkg.implementation as Record<string, unknown>).components || [],
            wires: (pkg.implementation as Record<string, unknown>).wires || [],
            customIcs: logic.customIcs,
          },
          logic.customIcs
        );
        rhsCircuit = rhsSpec.circuit;
        for (const cop of rhsSpec.customOperators) {
          if (!mergedOps.some((o) => o.name === cop.name)) mergedOps.push(cop);
        }
      } else {
        setEquivError('Select a reference gate or Custom IC');
        return;
      }

      const lhsAlpha = (lhsSpec as { alphabet?: { name: string; symbols: string[]; voltagesV?: number[] } }).alphabet;
      const typedCustomOps = mergedOps.map((cop) => ({
        name: String(cop.name),
        arity: Number(cop.arity),
        definition: { kind: 'table' as const, outputs: cop.definition.outputs.map((d: number) => Number(d)) },
      }));
      const res = await kernelClient.dispatch('logic', {
        kind: 'logicEquivalence',
        radix: lhsSpec.radix,
        lhs: lhsSpec.circuit,
        rhs: rhsCircuit,
        ...(lhsAlpha ? { alphabet: lhsAlpha } : {}),
        customOperators: typedCustomOps,
      });
      if (!res.admitted || !res.data) {
        setEquivResult(null);
        setEquivError(refusalText(res, 'Symbolic equivalence check refused'));
        return;
      }
      setEquivResult(res.data as Record<string, any>);
    } catch (err) {
      setEquivResult(null);
      setEquivError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div data-testid="wave5-logic-panel" style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
      {/* 1. 7-State Bus & Strength Simulator */}
      <div style={cardStyle}>
        <div style={sectionTitle}>1. 7-State Bus Algebra (0 / 1 / X / Z / L / H / W)</div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr 1.3fr', gap: 6 }}>
          <label style={colLabel}>
            <span>Data</span>
            <select data-testid="logic7-data-select" value={drvData} onChange={(e) => setDrvData(e.target.value)} style={inputStyle}>
              {LOGIC7_STATES.map((s) => <option key={s} value={s}>{s}</option>)}
            </select>
          </label>
          <label style={colLabel}>
            <span>Enable</span>
            <select data-testid="logic7-en-select" value={drvEn} onChange={(e) => setDrvEn(e.target.value)} style={inputStyle}>
              {LOGIC7_STATES.map((s) => <option key={s} value={s}>{s}</option>)}
            </select>
          </label>
          <label style={colLabel}>
            <span>Shared Bus Load</span>
            <select data-testid="logic7-assist-select" value={busAssist} onChange={(e) => setBusAssist(e.target.value as 'PULLUP' | 'PULLDOWN' | 'CONTEND_1')} style={inputStyle}>
              <option value="PULLUP">Weak Pullup (H)</option>
              <option value="PULLDOWN">Weak Pulldown (L)</option>
              <option value="CONTEND_1">Strong Driver (1)</option>
            </select>
          </label>
        </div>
        <button data-testid="logic7-run-btn" onClick={() => { void runLogic7(); }} style={btnStyle}>
          Resolve 7-State Bus via WASM
        </button>
        {bus7Error && <div style={errStyle}>{bus7Error}</div>}
        {bus7Result?.nets?.bus && (
          <div data-testid="logic7-readout" style={monoBox}>
            Bus = <b style={{ color: bus7Result.nets.bus.contention ? '#ff9c7a' : '#8ef0b2' }}>{bus7Result.nets.bus.value}</b>{' '}
            ({bus7Result.nets.bus.strength} · {bus7Result.nets.bus.severity} · {bus7Result.nets.bus.driverCount} drivers)
          </div>
        )}
      </div>

      {/* 2. Unrestricted Custom Alphabet & Operator Inventor */}
      <div style={cardStyle}>
        <div style={sectionTitle}>2. Custom Alphabet &amp; Operator Inventor (2..16 Symbols)</div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: 6 }}>
          <select
            data-testid="custom-algebra-preset-select"
            value={algebraPreset}
            onChange={(e) => setAlgebraPreset(e.target.value as 'custom' | 'kleene_k3' | 'lukasiewicz_l3' | 'belnap_fde' | 'gf4')}
            style={inputStyle}
          >
            <option value="belnap_fde">Belnap 4-Valued Paraconsistent (FDE)</option>
            <option value="gf4">Galois Field GF(4)</option>
            <option value="kleene_k3">Kleene Strong 3-Valued (K3)</option>
            <option value="lukasiewicz_l3">Lukasiewicz 3-Valued (L3)</option>
            <option value="custom">Custom Alphabet &amp; Expression</option>
          </select>
          <button data-testid="custom-algebra-compile-btn" onClick={() => { void runCustomAlgebra(); }} style={btnStyle}>
            Compile &amp; Verify Laws
          </button>
        </div>
        {algebraPreset === 'custom' && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6 }}>
              <input value={alphaName} onChange={(e) => setAlphaName(e.target.value)} placeholder="Alphabet Name" style={inputStyle} />
              <input value={alphaSymbols} onChange={(e) => setAlphaSymbols(e.target.value)} placeholder="Symbols: S0, S1, S2..." style={inputStyle} />
            </div>
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 70px 1.6fr', gap: 6 }}>
              <input value={opName} onChange={(e) => setOpName(e.target.value)} placeholder="Op Name" style={inputStyle} />
              <select value={opArity} onChange={(e) => setOpArity(Number(e.target.value) === 1 ? 1 : 2)} style={inputStyle}>
                <option value={1}>Unary</option>
                <option value={2}>Binary</option>
              </select>
              <input value={opExpr} onChange={(e) => setOpExpr(e.target.value)} placeholder="Expr over a, b, r, max_d" style={inputStyle} />
            </div>
          </div>
        )}
        {algebraError && <div style={errStyle}>{algebraError}</div>}
        {algebraResult && (
          <div data-testid="custom-algebra-readout" style={{ ...monoBox, display: 'flex', flexDirection: 'column', gap: 4 }}>
            <div>
              <b>{algebraResult.alphabet.name}</b> (R={algebraResult.alphabet.radix}): [{algebraResult.alphabet.symbols.join(', ')}]
            </div>
            {(algebraResult.laws as Array<Record<string, any>>).map((law) => (
              <div key={law.name} style={{ color: '#cbd5e1', fontSize: 10.5 }}>
                <b>{law.name}</b>:
                {law.arity === 2
                  ? ` comm=${String(law.commutative)} assoc=${String(law.associative)} idem=${String(law.idempotent)} id=${law.identityElement ?? 'none'} zero=${law.annihilatorElement ?? 'none'}`
                  : ` invol=${String(law.involution)} bij=${String(law.bijective)} fixed=[${(law.fixedPoints || []).join(',')}]`}
              </div>
            ))}
            <button data-testid="apply-custom-algebra-btn" onClick={applyCustomAlgebraToStudio} style={primaryBtnStyle}>
              Apply Alphabet &amp; Operators to Circuit Builder
            </button>
          </div>
        )}
      </div>

      {/* 3. Canonical ROBDD / ROMDD Symbolic Equivalence Prover */}
      <div style={cardStyle}>
        <div style={sectionTitle}>3. Symbolic Equivalence Prover (ROBDD / ROMDD)</div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: 6 }}>
          <select data-testid="equiv-ref-select" value={refTarget} onChange={(e) => setRefTarget(e.target.value)} style={inputStyle}>
            <optgroup label="Reference Primitives">
              <option value="GATE:AND">Primitive AND</option>
              <option value="GATE:OR">Primitive OR</option>
              <option value="GATE:NAND">Primitive NAND</option>
              <option value="GATE:NOR">Primitive NOR</option>
              <option value="GATE:XOR">Primitive XOR</option>
              <option value="GATE:NOT">Primitive NOT(a)</option>
            </optgroup>
            {logic.customIcs.length > 0 && (
              <optgroup label="Packaged Custom ICs">
                {logic.customIcs.map((ic) => (
                  <option key={ic.icId} value={`IC:${ic.icId}`}>
                    Custom IC: {ic.icId}
                  </option>
                ))}
              </optgroup>
            )}
          </select>
          <button data-testid="equiv-prove-btn" onClick={() => { void runEquivalenceProof(); }} style={btnStyle}>
            Prove Equivalence
          </button>
        </div>
        {equivError && <div style={errStyle}>{equivError}</div>}
        {equivResult && (
          <div data-testid="equiv-readout" style={monoBox}>
            Verdict:{' '}
            <b style={{ color: equivResult.equivalent ? '#8ef0b2' : '#ff9c7a' }}>
              {equivResult.equivalent ? 'PROVEN EQUIVALENT' : 'NOT EQUIVALENT'}
            </b>{' '}
            ({equivResult.method}, R={equivResult.radix}, nodes={equivResult.totalMddNodes})
            {equivResult.counterexample && (
              <div style={{ marginTop: 4, color: '#ff9c7a' }}>
                Counterexample: {JSON.stringify(equivResult.counterexample.assignmentSymbols)} -&gt; LHS={equivResult.counterexample.lhsSymbol}, RHS={equivResult.counterexample.rhsSymbol}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

const cardStyle: React.CSSProperties = {
  background: '#141820',
  border: '1px solid #2b3340',
  borderRadius: 6,
  padding: 8,
  display: 'flex',
  flexDirection: 'column',
  gap: 6,
};

const sectionTitle: React.CSSProperties = {
  fontWeight: 700,
  fontSize: 11.5,
  color: '#ffd18b',
};

const colLabel: React.CSSProperties = {
  display: 'flex',
  flexDirection: 'column',
  gap: 2,
  fontSize: 10.5,
  color: '#8fa0b4',
};

const inputStyle: React.CSSProperties = {
  background: '#1a202c',
  color: '#eceff4',
  border: '1px solid #3a4250',
  borderRadius: 5,
  padding: '4px 6px',
  fontSize: 11,
};

const btnStyle: React.CSSProperties = {
  background: '#1f2937',
  color: '#eceff4',
  border: '1px solid #3a4250',
  borderRadius: 5,
  padding: '4px 8px',
  cursor: 'pointer',
  fontSize: 11,
};

const primaryBtnStyle: React.CSSProperties = {
  background: '#d8a03a',
  color: '#14171c',
  border: '1px solid #d8a03a',
  borderRadius: 5,
  padding: '4px 8px',
  cursor: 'pointer',
  fontWeight: 700,
  fontSize: 11,
};

const monoBox: React.CSSProperties = {
  background: '#0f131a',
  border: '1px solid #262e3a',
  borderRadius: 5,
  padding: '6px 8px',
  fontFamily: 'monospace',
  fontSize: 11,
};

const errStyle: React.CSSProperties = {
  color: '#ff9c7a',
  fontFamily: 'monospace',
  fontSize: 10.5,
};