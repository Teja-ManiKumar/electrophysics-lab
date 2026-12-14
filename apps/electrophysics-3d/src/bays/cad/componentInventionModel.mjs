/**
 * Wave 7B (#179 / audit Sec. 9, Sec. 10, Sec. 14) — Component Invention Studio &
 * Progressive Aging Model Library, Fail-Closed Validators & Portable Bundle Exporter.
 *
 * All custom user-authored components carry strict `USER_DEFINED_UNVALIDATED_MODEL`
 * provenance and are unit-checked in `ep-circuit::invention_engine`.
 */

export const SUPPORTED_SI_UNITS = Object.freeze([
  '1', 'V', 'A', 'Ohm', 'S', 'W', 'J', 's', 'Hz', '1/s', 'F', 'H', 'C', 'K',
  '1/V', '1/K', '1/A', 'V/s', 'A/s', 'A/V', 'A/V^2', 'A/V^3',
  '1/(V*s)', '1/(A*s)', 'K/W', 'W/K', 'J/K', 'V/K', 'A/K',
]);

export const COMPONENT_INVENTION_PRESETS = Object.freeze({
  memristor_ode_dae: {
    id: 'memristor_ode_dae',
    title: 'Hysteretic Memristor (ODE + DAE)',
    description: '2-terminal state-variable memristor with drift ODE and algebraic conductance DAE.',
    request: {
      component: {
        name: 'memristor_ode_dae',
        terminals: ['a', 'b'],
        params: [
          { name: 'k_drift', value: 50.0, unit: '1/(V*s)' },
          { name: 'g_off', value: 1e-4, unit: 'S' },
          { name: 'g_on', value: 1e-2, unit: 'S' },
        ],
        states: [
          {
            name: 'x',
            initial: 0.1,
            unit: '1',
            odeExpr: 'k_drift * v * (1 - x)',
            min: 0.0,
            max: 1.0,
          },
        ],
        algebraicVars: [
          {
            name: 'g_eff',
            initial: 1e-3,
            unit: 'S',
            residualExpr: 'g_eff - (g_off + (g_on - g_off) * x)',
          },
        ],
        terminalCurrents: {
          a: 'g_eff * v',
        },
        strictUnits: true,
      },
      sweepTerminal: 'a',
      vStart: -1.0,
      vEnd: 1.5,
      sweepPoints: 26,
      fixedVoltages: { b: 0.0 },
      tempC: 27.0,
      transientDrive: { kind: 'sine', amplitudeV: 1.2, offsetV: 0.3, freqHz: 20.0 },
      dtS: 5e-4,
      transientSteps: 100,
    },
  },
  piecewise_jfet: {
    id: 'piecewise_jfet',
    title: '3-Terminal Piecewise FET (Exact AD gm)',
    description: '3-terminal gate/drain/source square-law FET with piecewise cutoff & KCL source return.',
    request: {
      component: {
        name: 'custom_piecewise_fet',
        terminals: ['g', 'd', 's'],
        params: [
          { name: 'vth', value: 0.7, unit: 'V' },
          { name: 'k', value: 2e-3, unit: 'A/V^2' },
          { name: 'lam', value: 0.05, unit: '1/V' },
        ],
        states: [],
        algebraicVars: [],
        terminalCurrents: {
          g: '0',
          d: 'if(v_g - v_s > vth, k * (v_g - v_s - vth)^2 * (1 + lam * (v_d - v_s)), 0)',
        },
        strictUnits: true,
      },
      sweepTerminal: 'g',
      vStart: 0.0,
      vEnd: 2.0,
      sweepPoints: 21,
      fixedVoltages: { d: 3.3, s: 0.0 },
      tempC: 27.0,
      transientDrive: { kind: 'ramp', amplitudeV: 2.0, offsetV: 0.0, freqHz: 50.0 },
      dtS: 2e-4,
      transientSteps: 50,
    },
  },
  tunnel_diode_ndr: {
    id: 'tunnel_diode_ndr',
    title: 'Esaki Tunnel Diode (NDR Region)',
    description: '2-terminal quantum-tunneling diode exhibiting negative differential conductance (dI/dV < 0).',
    request: {
      component: {
        name: 'esaki_tunnel_diode',
        terminals: ['a', 'c'],
        params: [
          { name: 'i_p', value: 0.01, unit: 'A' },
          { name: 'v_p', value: 0.12, unit: 'V' },
          { name: 'i_s', value: 1e-6, unit: 'A' },
          { name: 'v_t', value: 0.05, unit: 'V' },
        ],
        states: [],
        algebraicVars: [],
        terminalCurrents: {
          a: 'i_p * (v / v_p) * exp(1 - v / v_p) + i_s * (exp(v / v_t) - 1)',
        },
        strictUnits: true,
      },
      sweepTerminal: 'a',
      vStart: 0.0,
      vEnd: 0.6,
      sweepPoints: 61,
      fixedVoltages: { c: 0.0 },
      tempC: 27.0,
      transientDrive: { kind: 'ramp', amplitudeV: 0.6, offsetV: 0.0, freqHz: 100.0 },
      dtS: 2e-4,
      transientSteps: 40,
    },
  },
  thermal_ptc_ode: {
    id: 'thermal_ptc_ode',
    title: 'Self-Heating PTC Thermistor (Coupled Thermal ODE)',
    description: '2-terminal electro-thermal PTC device solving d(dT)/dt with algebraic R_eff(dT) current foldback.',
    request: {
      component: {
        name: 'self_heating_ptc',
        terminals: ['p', 'n'],
        params: [
          { name: 'r0', value: 10.0, unit: 'Ohm' },
          { name: 'alpha', value: 0.08, unit: '1/K' },
          { name: 'r_th', value: 40.0, unit: 'K/W' },
          { name: 'c_th', value: 0.005, unit: 'J/K' },
        ],
        states: [
          {
            name: 'dt_k',
            initial: 0.0,
            unit: 'K',
            odeExpr: '(v * v / r_eff - dt_k / r_th) / c_th',
            min: 0.0,
            max: 300.0,
          },
        ],
        algebraicVars: [
          {
            name: 'r_eff',
            initial: 10.0,
            unit: 'Ohm',
            residualExpr: 'r_eff - r0 * (1 + alpha * dt_k)',
          },
        ],
        terminalCurrents: {
          p: 'v / r_eff',
        },
        strictUnits: true,
      },
      sweepTerminal: 'p',
      vStart: 0.0,
      vEnd: 5.0,
      sweepPoints: 11,
      fixedVoltages: { n: 0.0 },
      tempC: 27.0,
      transientDrive: { kind: 'dc', amplitudeV: 5.0, offsetV: 0.0, freqHz: 0.0 },
      dtS: 0.01,
      transientSteps: 60,
    },
  },
});

export const PROGRESSIVE_AGING_PRESETS = Object.freeze({
  redundant_power_rail_em: {
    id: 'redundant_power_rail_em',
    title: 'Dual Power Rail EM Cascade + Blech Stub',
    description: 'Blech-immortal stub + redundant rails where Rail A EM void shifts 2x current onto Rail B, collapsing Core Logic.',
    request: {
      tAmbC: 85.0,
      dtHours: 50.0,
      steps: 400,
      components: [
        {
          id: 'short_stub',
          mechanism: 'interconnect_em',
          r0Ohm: 0.1,
          currentA: 0.002,
          crossSectionUm2: 2.0,
          lengthUm: 10.0,
          blechCritAPerCm: 3000.0,
          emAHours: 1e6,
          emN: 1.5,
          emEaEv: 0.75,
          rThCPerW: 15.0,
          tMaxC: 175.0,
        },
        {
          id: 'rail_a',
          mechanism: 'interconnect_em',
          r0Ohm: 0.1,
          currentA: 0.20,
          crossSectionUm2: 2.0,
          lengthUm: 500.0,
          blechCritAPerCm: 3000.0,
          emAHours: 5000.0,
          emN: 1.5,
          emEaEv: 0.75,
          rThCPerW: 15.0,
          tMaxC: 175.0,
        },
        {
          id: 'rail_b',
          mechanism: 'interconnect_em',
          r0Ohm: 0.1,
          currentA: 0.10,
          crossSectionUm2: 2.0,
          lengthUm: 500.0,
          blechCritAPerCm: 3000.0,
          emAHours: 5000.0,
          emN: 1.5,
          emEaEv: 0.75,
          rThCPerW: 15.0,
          tMaxC: 175.0,
        },
        {
          id: 'core_logic',
          mechanism: 'gate_oxide_tddb',
          r0Ohm: 0.5,
          currentA: 0.01,
          oxideFieldMvPerCm: 5.0,
          tddbAHours: 1e4,
          tddbGammaCmPerMv: 1.2,
          tddbEaEv: 0.70,
          rThCPerW: 15.0,
          tMaxC: 175.0,
        },
      ],
      edges: [
        { from: 'rail_a', to: 'rail_b', coupling: { kind: 'current_redistribution', multiplier: 2.0 } },
        { from: 'rail_b', to: 'core_logic', coupling: { kind: 'rail_dependency' } },
      ],
    },
  },
  hot_gate_tddb_bti_cascade: {
    id: 'hot_gate_tddb_bti_cascade',
    title: 'Electro-Thermal + BTI Drift + TDDB Surge Cascade',
    description: 'High-current power trace heats adjacent MOSFET and induces voltage surge into thin gate oxide on failure.',
    request: {
      tAmbC: 105.0,
      dtHours: 25.0,
      steps: 300,
      components: [
        {
          id: 'pwr_trace',
          mechanism: 'interconnect_em',
          r0Ohm: 0.5,
          currentA: 0.25,
          crossSectionUm2: 2.0,
          lengthUm: 500.0,
          blechCritAPerCm: 3000.0,
          emAHours: 3000.0,
          emN: 1.5,
          emEaEv: 0.75,
          rThCPerW: 30.0,
          tMaxC: 175.0,
        },
        {
          id: 'driver_mos',
          mechanism: 'mosfet_bti',
          r0Ohm: 0.4,
          currentA: 0.05,
          oxideFieldMvPerCm: 6.5,
          btiAV: 0.55,
          btiTimeExp: 0.25,
          btiEaEv: 0.08,
          vthShiftLimitV: 0.08,
          rThCPerW: 20.0,
          tMaxC: 175.0,
        },
        {
          id: 'gate_ox',
          mechanism: 'gate_oxide_tddb',
          r0Ohm: 0.2,
          currentA: 0.01,
          oxideFieldMvPerCm: 8.0,
          tddbAHours: 100.0,
          tddbGammaCmPerMv: 1.5,
          tddbEaEv: 0.55,
          rThCPerW: 15.0,
          tMaxC: 175.0,
        },
      ],
      edges: [
        { from: 'pwr_trace', to: 'driver_mos', coupling: { kind: 'thermal_coupling', deltaTCPerW: 40.0 } },
        { from: 'pwr_trace', to: 'gate_ox', coupling: { kind: 'voltage_surge', fieldMultiplier: 1.8 } },
      ],
    },
  },
});

const IDENT_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;

/**
 * Fail-closed client-side validation for a Component Invention Studio draft before WASM dispatch.
 */
export function validateComponentInventionDraft(req) {
  const errors = [];
  if (!req || typeof req !== 'object' || !req.component || typeof req.component !== 'object') {
    return { valid: false, errors: ['Missing component specification'] };
  }
  const c = req.component;
  if (typeof c.name !== 'string' || c.name.trim().length === 0) {
    errors.push('Component name must be non-empty');
  }
  if (!Array.isArray(c.terminals) || c.terminals.length < 2 || c.terminals.length > 8) {
    errors.push('Component must declare between 2 and 8 terminals');
  } else {
    const seen = new Set();
    for (const t of c.terminals) {
      if (typeof t !== 'string' || !IDENT_RE.test(t)) {
        errors.push(`Invalid terminal identifier '${t}'`);
      } else if (seen.has(t)) {
        errors.push(`Duplicate terminal '${t}'`);
      }
      seen.add(t);
    }
  }
  const symSeen = new Set();
  for (const p of c.params || []) {
    if (!IDENT_RE.test(p.name || '')) errors.push(`Invalid parameter name '${p.name}'`);
    if (!Number.isFinite(p.value)) errors.push(`Parameter '${p.name}' must be finite`);
    if (p.unit && !SUPPORTED_SI_UNITS.includes(p.unit)) {
      errors.push(`Unsupported SI unit '${p.unit}' on parameter '${p.name}'`);
    }
    if (symSeen.has(p.name)) errors.push(`Duplicate symbol '${p.name}'`);
    symSeen.add(p.name);
  }
  for (const s of c.states || []) {
    if (!IDENT_RE.test(s.name || '')) errors.push(`Invalid state name '${s.name}'`);
    if (!Number.isFinite(s.initial)) errors.push(`State '${s.name}' initial value must be finite`);
    if (!s.odeExpr || !String(s.odeExpr).trim()) errors.push(`State '${s.name}' requires odeExpr`);
    if (symSeen.has(s.name)) errors.push(`Duplicate symbol '${s.name}'`);
    symSeen.add(s.name);
  }
  for (const a of c.algebraicVars || []) {
    if (!IDENT_RE.test(a.name || '')) errors.push(`Invalid algebraic var '${a.name}'`);
    if (!Number.isFinite(a.initial)) errors.push(`Algebraic var '${a.name}' initial value must be finite`);
    if (!a.residualExpr || !String(a.residualExpr).trim()) {
      errors.push(`Algebraic var '${a.name}' requires residualExpr`);
    }
    if (symSeen.has(a.name)) errors.push(`Duplicate symbol '${a.name}'`);
    symSeen.add(a.name);
  }
  const currents = c.terminalCurrents && typeof c.terminalCurrents === 'object' ? c.terminalCurrents : {};
  const definedTerms = Object.keys(currents).filter((k) => String(currents[k] ?? '').trim().length > 0);
  if (definedTerms.length === 0) {
    errors.push('At least one terminal current equation is required');
  }
  if (Array.isArray(c.terminals)) {
    for (const k of definedTerms) {
      if (!c.terminals.includes(k)) errors.push(`terminalCurrents references unknown terminal '${k}'`);
    }
    const missing = c.terminals.filter((t) => !definedTerms.includes(t));
    if (missing.length > 1) {
      errors.push(`At most 1 KCL reference terminal may be omitted (missing: ${missing.join(', ')})`);
    }
  }
  return { valid: errors.length === 0, errors };
}

/**
 * Fail-closed client-side validation for a Progressive Aging & Fault-Propagation graph.
 */
export function validateAgingGraphDraft(req) {
  const errors = [];
  if (!req || typeof req !== 'object') {
    return { valid: false, errors: ['Missing progressive aging request'] };
  }
  if (!Number.isFinite(req.tAmbC)) errors.push('tAmbC must be finite');
  if (!Number.isFinite(req.dtHours) || req.dtHours <= 0) errors.push('dtHours must be > 0');
  if (!Number.isInteger(req.steps) || req.steps < 1 || req.steps > 5000) {
    errors.push('steps must be an integer in 1..5000');
  }
  const ids = new Set();
  if (!Array.isArray(req.components) || req.components.length === 0) {
    errors.push('At least one component is required');
  } else {
    for (const c of req.components) {
      if (!c.id || !String(c.id).trim()) errors.push('Component id must be non-empty');
      else if (ids.has(c.id)) errors.push(`Duplicate component id '${c.id}'`);
      else ids.add(c.id);
    }
  }
  for (const e of req.edges || []) {
    if (!ids.has(e.from) || !ids.has(e.to)) {
      errors.push(`Edge '${e.from} -> ${e.to}' references unknown component`);
    }
    if (e.from === e.to) {
      errors.push(`Self-loop edge on '${e.from}' is not allowed`);
    }
  }
  return { valid: errors.length === 0, errors };
}

/**
 * Export a portable JSON component bundle stamped with USER_DEFINED_UNVALIDATED_MODEL provenance.
 */
export function exportInventedComponentBundle(request, kernelReport = null) {
  return JSON.stringify(
    {
      schema: 'electrophysics-lab/invented-component/1',
      provenance: 'USER_DEFINED_UNVALIDATED_MODEL',
      component: request.component,
      summary: kernelReport
        ? {
            maxKclResidualA: kernelReport.maxKclResidualA,
            maxPowerW: kernelReport.maxPowerW,
            unitChecks: kernelReport.unitChecks,
            dcPoints: Array.isArray(kernelReport.dcSweep) ? kernelReport.dcSweep.length : 0,
            transientSteps: Array.isArray(kernelReport.transientTrace) ? kernelReport.transientTrace.length : 0,
          }
        : null,
    },
    null,
    2,
  );
}