/**
 * Wave 6B (#178 / audit Sec. 12) — Net-Wired Reusable Virtual Lab Instruments Engine.
 *
 * Every instrument (DMM, Oscilloscope, Function Generator, Logic Analyzer) binds directly
 * to arbitrary circuit net names and derives readouts exclusively from live solver voltages,
 * currents, and time-series samples (zero hardcoded readings, fail-closed on unbound nets).
 */

export const LOGIC_THRESHOLD_PRESETS = Object.freeze({
  cmos_5v: Object.freeze({ label: '5V CMOS', vLow: 1.5, vHigh: 3.5 }),
  cmos_3v3: Object.freeze({ label: '3.3V CMOS', vLow: 0.99, vHigh: 2.31 }),
  ttl_5v: Object.freeze({ label: '5V TTL', vLow: 0.8, vHigh: 2.0 }),
});

function finiteOrThrow(val, label) {
  const n = Number(val);
  if (!Number.isFinite(n)) {
    throw new Error(`Invalid non-finite parameter '${label}'`);
  }
  return n;
}

function assertNetExists(netName, availableNodes, context) {
  if (typeof netName !== 'string' || !netName.trim()) {
    throw new Error(`${context}: net name must be non-empty`);
  }
  if (Array.isArray(availableNodes) && availableNodes.length > 0 && !availableNodes.includes(netName)) {
    throw new Error(`${context}: net '${netName}' is not present in circuit nodes [${availableNodes.join(', ')}]`);
  }
}

/**
 * Evaluate a Function Generator's open-circuit voltage at time `timeS`.
 */
export function evalFuncGenAt(config, timeS = 0) {
  const waveform = String(config?.waveform || 'SINE').toUpperCase();
  const freqHz = finiteOrThrow(config?.freqHz ?? 1000, 'freqHz');
  const amplitudeV = finiteOrThrow(config?.amplitudeV ?? 2.5, 'amplitudeV');
  const offsetV = finiteOrThrow(config?.offsetV ?? 0, 'offsetV');
  const dutyPct = finiteOrThrow(config?.dutyPct ?? 50, 'dutyPct');
  const t = finiteOrThrow(timeS, 'timeS');

  if (freqHz < 0) throw new Error(`Function generator freqHz must be >= 0 (got ${freqHz})`);
  if (dutyPct <= 0 || dutyPct >= 100) {
    throw new Error(`Function generator dutyPct must be in (0, 100) (got ${dutyPct})`);
  }

  if (waveform === 'DC' || freqHz === 0) {
    return offsetV + amplitudeV;
  }

  const phase = ((t * freqHz) % 1 + 1) % 1;
  switch (waveform) {
    case 'SINE':
      return offsetV + amplitudeV * Math.sin(2 * Math.PI * phase);
    case 'SQUARE':
      return offsetV + (phase < 0.5 ? amplitudeV : -amplitudeV);
    case 'PULSE':
      return offsetV + (phase < dutyPct / 100 ? amplitudeV : 0);
    case 'TRIANGLE':
      return offsetV + amplitudeV * (phase < 0.5 ? 4 * phase - 1 : 3 - 4 * phase);
    default:
      throw new Error(`Unsupported function generator waveform '${waveform}'`);
  }
}

/**
 * Stamp a finite-impedance Function Generator (ideal VSource + R_out series resistor)
 * directly into an external circuit netlist for MNA or MCU co-simulation.
 */
export function stampFuncGenElements(config, timeS = 0, availableNodes = []) {
  const id = String(config?.id || 'fg1').replace(/[^A-Za-z0-9_]/g, '_');
  const outNet = String(config?.outNet || '').trim();
  const refNet = String(config?.refNet || 'gnd').trim();
  const rOutOhm = finiteOrThrow(config?.rOutOhm ?? 50, 'rOutOhm');
  if (rOutOhm <= 0) {
    throw new Error(`Function generator '${id}' rOutOhm must be > 0 (got ${rOutOhm})`);
  }
  if (availableNodes.length > 0) {
    assertNetExists(outNet, availableNodes, `FunctionGenerator '${id}' outNet`);
    assertNetExists(refNet, availableNodes, `FunctionGenerator '${id}' refNet`);
  } else if (!outNet || !refNet) {
    throw new Error(`FunctionGenerator '${id}' requires non-empty outNet and refNet`);
  }

  const openCircuitV = evalFuncGenAt(config, timeS);
  const internalNode = `__fg_${id}_int`;
  return {
    id,
    outNet,
    refNet,
    rOutOhm,
    openCircuitV,
    addedNodes: [internalNode],
    elements: [
      {
        kind: 'vSource',
        a: internalNode,
        b: refNet,
        v: openCircuitV,
        label: `V_${id}`,
      },
      {
        kind: 'resistor',
        a: internalNode,
        b: outNet,
        r: rOutOhm,
        label: `Rout_${id}`,
      },
    ],
  };
}

/**
 * Digital Multimeter (DMM) measurement bound to two arbitrary nets (`posNet`, `negNet`).
 */
export function measureDmm(config, telemetry = {}) {
  const id = String(config?.id || 'dmm1');
  const mode = String(config?.mode || 'DC_V').toUpperCase();
  const posNet = String(config?.posNet || '').trim();
  const negNet = String(config?.negNet || 'gnd').trim();
  const availableNodes = Array.isArray(telemetry.availableNodes) ? telemetry.availableNodes : [];
  if (availableNodes.length > 0) {
    assertNetExists(posNet, availableNodes, `DMM '${id}' posNet`);
    assertNetExists(negNet, availableNodes, `DMM '${id}' negNet`);
  }

  const nodeVoltages = telemetry.nodeVoltages || {};
  const samples = Array.isArray(telemetry.samples) ? telemetry.samples : [];
  const getV = (map, net) => {
    if (net === 'gnd' || net === '0') return Number(map[net] ?? 0);
    if (!Object.prototype.hasOwnProperty.call(map, net)) {
      throw new Error(`DMM '${id}': net '${net}' missing from solved nodeVoltages`);
    }
    return Number(map[net]);
  };

  if (mode === 'DC_V' || mode === 'AC_RMS_V') {
    let diffs = [];
    if (samples.length > 0) {
      diffs = samples.map((s) => getV(s.nodeVoltages || {}, posNet) - getV(s.nodeVoltages || {}, negNet));
    } else {
      diffs = [getV(nodeVoltages, posNet) - getV(nodeVoltages, negNet)];
    }
    const meanV = diffs.reduce((acc, v) => acc + v, 0) / diffs.length;
    const acVar = diffs.reduce((acc, v) => acc + (v - meanV) ** 2, 0) / diffs.length;
    const acRmsV = Math.sqrt(acVar);
    const value = mode === 'DC_V' ? meanV : acRmsV;
    return {
      id,
      kind: 'dmm',
      mode,
      posNet,
      negNet,
      value,
      unit: 'V',
      meanV,
      acRmsV,
      minV: Math.min(...diffs),
      maxV: Math.max(...diffs),
      sampleCount: diffs.length,
    };
  }

  if (mode === 'CURRENT_MA') {
    const shuntOhm = finiteOrThrow(config?.shuntOhm ?? 0.1, 'shuntOhm');
    if (shuntOhm <= 0) throw new Error(`DMM '${id}' shuntOhm must be > 0`);
    const vDiff = getV(nodeVoltages, posNet) - getV(nodeVoltages, negNet);
    const currentMa = (vDiff / shuntOhm) * 1000;
    return {
      id,
      kind: 'dmm',
      mode,
      posNet,
      negNet,
      value: currentMa,
      unit: 'mA',
      shuntOhm,
      dropV: vDiff,
    };
  }

  if (mode === 'RESISTANCE_OHM' || mode === 'CONTINUITY') {
    const rOhm = finiteOrThrow(telemetry.elementResistanceOhm ?? config?.testResistanceOhm ?? NaN, 'resistanceOhm');
    if (rOhm < 0) throw new Error(`DMM '${id}' resistance cannot be negative`);
    const beep = rOhm < 50.0;
    return {
      id,
      kind: 'dmm',
      mode,
      posNet,
      negNet,
      value: rOhm,
      unit: 'Ohm',
      continuityBeep: beep,
    };
  }

  throw new Error(`Unsupported DMM mode '${mode}'`);
}

/**
 * Multi-channel Net-Wired Oscilloscope with edge trigger and real waveform metrology.
 */
export function captureOscilloscope(config, samples = [], availableNodes = []) {
  const id = String(config?.id || 'scope1');
  const channelsCfg = Array.isArray(config?.channels) ? config.channels : [];
  if (channelsCfg.length === 0 || channelsCfg.length > 4) {
    throw new Error(`Oscilloscope '${id}' requires 1..4 channels (got ${channelsCfg.length})`);
  }
  if (!Array.isArray(samples) || samples.length === 0) {
    throw new Error(`Oscilloscope '${id}' requires at least 1 time-series sample`);
  }

  for (const ch of channelsCfg) {
    if (availableNodes.length > 0) {
      assertNetExists(ch.net, availableNodes, `Oscilloscope '${id}' channel '${ch.id}'`);
    }
  }

  const times = samples.map((s, idx) => finiteOrThrow(s.timeS ?? idx, `samples[${idx}].timeS`));
  const trigChId = config?.triggerChannel || channelsCfg[0].id;
  const trigLevelV = finiteOrThrow(config?.triggerLevelV ?? 2.5, 'triggerLevelV');
  const trigEdge = String(config?.triggerEdge || 'rising').toLowerCase();

  const trigCh = channelsCfg.find((c) => c.id === trigChId) || channelsCfg[0];
  let triggered = false;
  let triggerTimeS = times[0];
  let triggerIndex = 0;
  for (let i = 1; i < samples.length; i++) {
    const vPrev = Number(samples[i - 1]?.nodeVoltages?.[trigCh.net]);
    const vCurr = Number(samples[i]?.nodeVoltages?.[trigCh.net]);
    if (!Number.isFinite(vPrev) || !Number.isFinite(vCurr)) continue;
    const hitRising = trigEdge === 'rising' && vPrev < trigLevelV && vCurr >= trigLevelV;
    const hitFalling = trigEdge === 'falling' && vPrev > trigLevelV && vCurr <= trigLevelV;
    if (hitRising || hitFalling) {
      triggered = true;
      triggerIndex = i;
      const frac = Math.abs(vCurr - vPrev) > 1e-12 ? (trigLevelV - vPrev) / (vCurr - vPrev) : 0;
      triggerTimeS = times[i - 1] + frac * (times[i] - times[i - 1]);
      break;
    }
  }

  const channels = channelsCfg.map((ch) => {
    const coupling = String(ch.coupling || 'DC').toUpperCase();
    const raw = samples.map((s, idx) => {
      const map = s.nodeVoltages || {};
      if (!Object.prototype.hasOwnProperty.call(map, ch.net)) {
        throw new Error(`Oscilloscope '${id}' channel '${ch.id}': net '${ch.net}' missing at sample ${idx}`);
      }
      return finiteOrThrow(map[ch.net], `${ch.net}[${idx}]`);
    });

    const vMin = Math.min(...raw);
    const vMax = Math.max(...raw);
    const vMean = raw.reduce((a, b) => a + b, 0) / raw.length;
    const vpp = vMax - vMin;
    const values = coupling === 'AC' ? raw.map((v) => v - vMean) : raw;
    const vRms = Math.sqrt(values.reduce((acc, v) => acc + v * v, 0) / values.length);

    const mid = (vMin + vMax) / 2;
    const risingTimes = [];
    let highCount = 0;
    for (let i = 0; i < raw.length; i++) {
      if (raw[i] >= mid && vpp > 1e-6) highCount++;
      if (i > 0 && vpp > 1e-6 && raw[i - 1] < mid && raw[i] >= mid) {
        const frac = (mid - raw[i - 1]) / (raw[i] - raw[i - 1]);
        risingTimes.push(times[i - 1] + frac * (times[i] - times[i - 1]));
      }
    }
    let freqHz = null;
    if (risingTimes.length >= 2) {
      const span = risingTimes[risingTimes.length - 1] - risingTimes[0];
      if (span > 0) {
        freqHz = (risingTimes.length - 1) / span;
      }
    }
    const dutyPct = vpp > 1e-6 ? (highCount / raw.length) * 100 : null;

    return {
      id: ch.id,
      net: ch.net,
      coupling,
      vMin,
      vMax,
      vMean,
      vpp,
      vRms,
      freqHz,
      dutyPct,
      points: values.map((v, i) => ({
        tRelS: times[i] - triggerTimeS,
        tAbsS: times[i],
        v,
      })),
    };
  });

  return {
    id,
    kind: 'oscilloscope',
    triggered,
    triggerChannel: trigCh.id,
    triggerLevelV: trigLevelV,
    triggerEdge: trigEdge,
    triggerIndex,
    triggerTimeS,
    sampleCount: samples.length,
    channels,
  };
}

/**
 * Multi-channel Net-Wired Logic Analyzer with CMOS/TTL threshold classification (`0`, `1`, `X`).
 */
export function captureLogicAnalyzer(config, samples = [], availableNodes = []) {
  const id = String(config?.id || 'la1');
  const channelsCfg = Array.isArray(config?.channels) ? config.channels : [];
  if (channelsCfg.length === 0 || channelsCfg.length > 8) {
    throw new Error(`LogicAnalyzer '${id}' requires 1..8 channels (got ${channelsCfg.length})`);
  }
  if (!Array.isArray(samples) || samples.length === 0) {
    throw new Error(`LogicAnalyzer '${id}' requires at least 1 sample`);
  }

  const preset = LOGIC_THRESHOLD_PRESETS[config?.thresholdPreset || 'cmos_5v'] || LOGIC_THRESHOLD_PRESETS.cmos_5v;
  const vLow = finiteOrThrow(config?.vLow ?? preset.vLow, 'vLow');
  const vHigh = finiteOrThrow(config?.vHigh ?? preset.vHigh, 'vHigh');
  if (vHigh <= vLow) {
    throw new Error(`LogicAnalyzer '${id}' requires vHigh > vLow (got vLow=${vLow}, vHigh=${vHigh})`);
  }

  for (const ch of channelsCfg) {
    if (availableNodes.length > 0) {
      assertNetExists(ch.net, availableNodes, `LogicAnalyzer '${id}' channel '${ch.id}'`);
    }
  }

  const times = samples.map((s, idx) => finiteOrThrow(s.timeS ?? idx, `samples[${idx}].timeS`));
  const channels = channelsCfg.map((ch) => {
    const states = [];
    const edges = [];
    let risingEdges = 0;
    let fallingEdges = 0;
    let indeterminateCount = 0;

    for (let i = 0; i < samples.length; i++) {
      const map = samples[i].nodeVoltages || {};
      if (!Object.prototype.hasOwnProperty.call(map, ch.net)) {
        throw new Error(`LogicAnalyzer '${id}' channel '${ch.id}': net '${ch.net}' missing at sample ${i}`);
      }
      const v = finiteOrThrow(map[ch.net], `${ch.net}[${i}]`);
      const st = v <= vLow ? '0' : v >= vHigh ? '1' : 'X';
      if (st === 'X') indeterminateCount++;
      if (i > 0 && states[i - 1] !== st) {
        if (states[i - 1] === '0' && st === '1') risingEdges++;
        if (states[i - 1] === '1' && st === '0') fallingEdges++;
        edges.push({ index: i, timeS: times[i], from: states[i - 1], to: st });
      }
      states.push(st);
    }

    return {
      id: ch.id,
      net: ch.net,
      states,
      traceString: states.join(''),
      risingEdges,
      fallingEdges,
      indeterminateCount,
      edges,
    };
  });

  return {
    id,
    kind: 'logic_analyzer',
    vLow,
    vHigh,
    sampleCount: samples.length,
    channels,
  };
}

/**
 * Validate every instrument's net bindings against a circuit's node list fail-closed.
 */
export function validateInstrumentRack(instruments = [], availableNodes = []) {
  const errors = [];
  if (!Array.isArray(instruments)) {
    return { ok: false, errors: ['Instrument rack must be an array'] };
  }
  const seenIds = new Set();
  for (const inst of instruments) {
    if (!inst || typeof inst !== 'object') {
      errors.push('Null or non-object instrument entry');
      continue;
    }
    const id = String(inst.id || '').trim();
    if (!id) {
      errors.push('Instrument missing id');
      continue;
    }
    if (seenIds.has(id)) {
      errors.push(`Duplicate instrument id '${id}'`);
      continue;
    }
    seenIds.add(id);

    try {
      switch (inst.kind) {
        case 'dmm':
          assertNetExists(inst.posNet, availableNodes, `DMM '${id}' posNet`);
          assertNetExists(inst.negNet || 'gnd', availableNodes, `DMM '${id}' negNet`);
          break;
        case 'funcgen':
          stampFuncGenElements(inst, 0, availableNodes);
          break;
        case 'oscilloscope':
          if (!Array.isArray(inst.channels) || inst.channels.length === 0 || inst.channels.length > 4) {
            throw new Error(`Oscilloscope '${id}' requires 1..4 channels`);
          }
          for (const ch of inst.channels) {
            assertNetExists(ch.net, availableNodes, `Oscilloscope '${id}' channel '${ch.id}'`);
          }
          break;
        case 'logic_analyzer':
          if (!Array.isArray(inst.channels) || inst.channels.length === 0 || inst.channels.length > 8) {
            throw new Error(`LogicAnalyzer '${id}' requires 1..8 channels`);
          }
          for (const ch of inst.channels) {
            assertNetExists(ch.net, availableNodes, `LogicAnalyzer '${id}' channel '${ch.id}'`);
          }
          break;
        default:
          throw new Error(`Unsupported instrument kind '${inst.kind}'`);
      }
    } catch (err) {
      errors.push(err instanceof Error ? err.message : String(err));
    }
  }
  return { ok: errors.length === 0, errors };
}

/**
 * Evaluate all measurement instruments in a rack against solved circuit voltages & samples.
 */
export function evaluateInstrumentRack(instruments = [], telemetry = {}) {
  const availableNodes = Array.isArray(telemetry.availableNodes) ? telemetry.availableNodes : [];
  const check = validateInstrumentRack(instruments, availableNodes);
  if (!check.ok) {
    return { ok: false, errors: check.errors, readouts: {} };
  }

  const readouts = {};
  const errors = [];
  for (const inst of instruments) {
    try {
      if (inst.kind === 'dmm') {
        readouts[inst.id] = measureDmm(inst, telemetry);
      } else if (inst.kind === 'oscilloscope') {
        readouts[inst.id] = captureOscilloscope(inst, telemetry.samples || [], availableNodes);
      } else if (inst.kind === 'logic_analyzer') {
        readouts[inst.id] = captureLogicAnalyzer(inst, telemetry.samples || [], availableNodes);
      } else if (inst.kind === 'funcgen') {
        readouts[inst.id] = {
          id: inst.id,
          kind: 'funcgen',
          outNet: inst.outNet,
          refNet: inst.refNet || 'gnd',
          openCircuitV: evalFuncGenAt(inst, telemetry.timeS ?? 0),
          rOutOhm: Number(inst.rOutOhm ?? 50),
        };
      }
    } catch (err) {
      errors.push(err instanceof Error ? err.message : String(err));
    }
  }

  return { ok: errors.length === 0, errors, readouts };
}