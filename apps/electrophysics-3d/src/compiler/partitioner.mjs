/**
 * Phase 4B — Unified 4-Pass Multi-Domain Netlist Partitioner.
 *
 * Pass 1: Union-Find electrical net extraction + floating-pin / missing-GND checks.
 * Pass 2: Domain island classification (analog, digital, mcu, coupled).
 * Pass 3: Automatic DAC/ADC boundary bridge injection at digital/MCU <-> analog nets.
 * Pass 4: Order-independent canonical SHA-256 provenance digest.
 */

const ANALOG_KINDS = new Set([
  'resistor', 'capacitor', 'inductor', 'diode', 'mosfet', 'opamp',
  'vsource', 'isource', 'pcb_trace', 'custom_ad', 'ground',
]);

const DIGITAL_KINDS = new Set([
  'gate', 'logic_and', 'logic_or', 'logic_not', 'logic_xor', 'dff',
  'q4_gate', 'epic_ic',
]);

const MCU_KINDS = new Set([
  'atmega328p', 'avr8', 'rv32im', 'gpu', 'tpu',
]);

const COUPLED_KINDS = new Set([
  'dc_motor', 'stepper', 'servo', 'heatsink', 'cryo_stage',
]);

const GROUND_PORT_RE = /^(gnd|vss|ground|0)$/i;

export function classifyDomain(kind) {
  const k = String(kind ?? '').toLowerCase();
  if (ANALOG_KINDS.has(k)) return 'analog';
  if (DIGITAL_KINDS.has(k)) return 'digital';
  if (MCU_KINDS.has(k)) return 'mcu';
  if (COUPLED_KINDS.has(k)) return 'coupled';
  return 'unknown';
}

class UnionFind {
  constructor() {
    this.parent = new Map();
  }
  add(x) {
    if (!this.parent.has(x)) this.parent.set(x, x);
  }
  find(x) {
    this.add(x);
    let r = x;
    while (this.parent.get(r) !== r) r = this.parent.get(r);
    let curr = x;
    while (curr !== r) {
      const next = this.parent.get(curr);
      this.parent.set(curr, r);
      curr = next;
    }
    return r;
  }
  union(a, b) {
    const ra = this.find(a);
    const rb = this.find(b);
    if (ra === rb) return;
    if (ra < rb) this.parent.set(rb, ra);
    else this.parent.set(ra, rb);
  }
}

// Compact pure-JS SHA-256 (synchronous, works identically in Node.js and browsers)
const K256 = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

function sha256HexSync(str) {
  const bytes = new TextEncoder().encode(str);
  const bitLen = bytes.length * 8;
  const padLen = ((bytes.length + 9 + 63) & ~63);
  const buf = new Uint8Array(padLen);
  buf.set(bytes);
  buf[bytes.length] = 0x80;
  const view = new DataView(buf.buffer);
  view.setUint32(padLen - 8, Math.floor(bitLen / 0x100000000), false);
  view.setUint32(padLen - 4, bitLen >>> 0, false);

  let h0 = 0x6a09e667, h1 = 0xbb67ae85, h2 = 0x3c6ef372, h3 = 0xa54ff53a;
  let h4 = 0x510e527f, h5 = 0x9b05688c, h6 = 0x1f83d9ab, h7 = 0x5be0cd19;
  const w = new Uint32Array(64);

  for (let off = 0; off < padLen; off += 64) {
    for (let i = 0; i < 16; i += 1) w[i] = view.getUint32(off + i * 4, false);
    for (let i = 16; i < 64; i += 1) {
      const s0 = ((w[i - 15] >>> 7) | (w[i - 15] << 25)) ^ ((w[i - 15] >>> 18) | (w[i - 15] << 14)) ^ (w[i - 15] >>> 3);
      const s1 = ((w[i - 2] >>> 17) | (w[i - 2] << 15)) ^ ((w[i - 2] >>> 19) | (w[i - 2] << 13)) ^ (w[i - 2] >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }
    let a = h0, b = h1, c = h2, d = h3, e = h4, f = h5, g = h6, h = h7;
    for (let i = 0; i < 64; i += 1) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const t1 = (h + S1 + ch + K256[i] + w[i]) >>> 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const t2 = (S0 + maj) >>> 0;
      h = g; g = f; f = e; e = (d + t1) >>> 0;
      d = c; c = b; b = a; a = (t1 + t2) >>> 0;
    }
    h0 = (h0 + a) >>> 0; h1 = (h1 + b) >>> 0; h2 = (h2 + c) >>> 0; h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0; h5 = (h5 + f) >>> 0; h6 = (h6 + g) >>> 0; h7 = (h7 + h) >>> 0;
  }
  return [h0, h1, h2, h3, h4, h5, h6, h7].map((v) => v.toString(16).padStart(8, '0')).join('');
}

function canonicalStringify(value) {
  if (value === null || typeof value !== 'object') return JSON.stringify(value);
  if (Array.isArray(value)) return `[${value.map(canonicalStringify).join(',')}]`;
  const keys = Object.keys(value).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}:${canonicalStringify(value[k])}`).join(',')}}`;
}

/**
 * Compile a unified multi-domain workspace graph into partitioned islands,
 * canonical nets, injected DAC/ADC boundary bridges, and a SHA-256 provenance digest.
 */
export function partitionMultiDomainNetlist(graph) {
  const components = Array.isArray(graph?.components) ? graph.components : [];
  const wires = Array.isArray(graph?.wires) ? graph.wires : [];

  const diagnostics = [];
  const uf = new UnionFind();
  const compById = new Map();
  const pinMeta = new Map(); // "compId:port" -> { componentId, port, direction, domain }

  // Pass 1a: Register all component pins & classify domains
  const islands = { analog: [], digital: [], mcu: [], coupled: [] };
  const sortedComps = [...components].sort((a, b) => String(a.id).localeCompare(String(b.id)));

  for (const c of sortedComps) {
    if (!c || !c.id) {
      diagnostics.push({ severity: 'error', code: 'INVALID_COMPONENT', message: 'Component missing id' });
      continue;
    }
    if (compById.has(c.id)) {
      diagnostics.push({ severity: 'error', code: 'DUPLICATE_COMPONENT_ID', message: `Duplicate component id '${c.id}'` });
      continue;
    }
    const domain = classifyDomain(c.kind);
    if (domain === 'unknown') {
      diagnostics.push({ severity: 'error', code: 'UNKNOWN_COMPONENT_KIND', message: `Unknown component kind '${c.kind}' on '${c.id}'` });
      continue;
    }
    compById.set(c.id, { ...c, domain });
    islands[domain].push(c.id);

    const ports = Array.isArray(c.ports) ? c.ports : [];
    for (const p of ports) {
      const portName = typeof p === 'string' ? p : p.name;
      const direction = typeof p === 'string' ? 'bidir' : (p.direction ?? 'bidir');
      const key = `${c.id}:${portName}`;
      uf.add(key);
      pinMeta.set(key, { componentId: c.id, port: portName, direction, domain });
    }
  }

  // Pass 1b: Union connected pins across all wires / tie-strips
  for (const w of wires) {
    const a = `${w.fromComponent}:${w.fromPort}`;
    const b = `${w.toComponent}:${w.toPort}`;
    if (!pinMeta.has(a) || !pinMeta.has(b)) {
      diagnostics.push({
        severity: 'error',
        code: 'DANGLING_WIRE_ENDPOINT',
        message: `Wire references unknown pin (${a} -> ${b})`,
      });
      continue;
    }
    uf.union(a, b);
  }

  // Group pins by Union-Find root and assign deterministic NetIds
  const groupsByRoot = new Map();
  for (const key of [...pinMeta.keys()].sort()) {
    const root = uf.find(key);
    if (!groupsByRoot.has(root)) groupsByRoot.set(root, []);
    groupsByRoot.get(root).push(key);
  }

  const nets = [];
  const pinToNet = new Map();
  let hasGround = false;
  let nextNetIdx = 0;

  const sortedGroups = [...groupsByRoot.values()].sort((a, b) => a[0].localeCompare(b[0]));
  for (const members of sortedGroups) {
    const isGroundNet = members.some((k) => {
      const m = pinMeta.get(k);
      const comp = compById.get(m.componentId);
      return comp?.kind === 'ground' || GROUND_PORT_RE.test(m.port);
    });
    if (isGroundNet) hasGround = true;

    const netId = isGroundNet ? 'gnd' : `net_${nextNetIdx++}`;
    for (const k of members) pinToNet.set(k, netId);

    const domains = [...new Set(members.map((k) => pinMeta.get(k).domain))].sort();
    nets.push({ id: netId, pins: members, domains });

    // Flag floating pins (degree 0, not ground)
    if (members.length === 1 && !isGroundNet) {
      diagnostics.push({
        severity: 'warning',
        code: 'FLOATING_PIN_Z',
        message: `Floating pin '${members[0]}' is unconnected (High-Z)`,
      });
    }
  }

  if (!hasGround && components.length > 0) {
    diagnostics.push({
      severity: 'error',
      code: 'MISSING_GROUND_REFERENCE',
      message: 'Circuit has no GND/VSS reference node; MNA solve refused fail-closed',
    });
  }

  // Pass 3: Automatic Boundary Bridge Injection (digital/mcu <-> analog/coupled)
  const bridges = [];
  for (const net of nets) {
    if (net.id === 'gnd') continue;
    const hasContinuous = net.domains.includes('analog') || net.domains.includes('coupled');
    const hasDiscrete = net.domains.includes('digital') || net.domains.includes('mcu');
    if (!hasContinuous || !hasDiscrete) continue;

    for (const pinKey of net.pins) {
      const m = pinMeta.get(pinKey);
      if (m.domain !== 'digital' && m.domain !== 'mcu') continue;
      if (GROUND_PORT_RE.test(m.port) || /^(vdd|vcc)$/i.test(m.port)) continue;

      const comp = compById.get(m.componentId);
      const params = comp?.params ?? {};
      const vddNet = pinToNet.get(`${m.componentId}:vdd`) ?? pinToNet.get(`${m.componentId}:vcc`) ?? 'vdd';
      const vssNet = pinToNet.get(`${m.componentId}:gnd`) ?? pinToNet.get(`${m.componentId}:vss`) ?? 'gnd';
      const baseBridge = {
        componentId: m.componentId,
        port: m.port,
        analogNet: net.id,
        vddNet,
        vssNet,
        radix: params.radix ?? 'binary',
        rOnOhm: Number(params.rOnOhm ?? 25.0),
        cPinF: Number(params.cPinF ?? 5e-12),
      };

      if (m.direction === 'output' || m.direction === 'bidir') {
        bridges.push({ kind: 'dac', ...baseBridge });
      }
      if (m.direction === 'input' || m.direction === 'bidir') {
        bridges.push({ kind: 'adc', ...baseBridge });
      }
    }
  }

  const ok = !diagnostics.some((d) => d.severity === 'error');
  const canonicalPayload = {
    islands,
    nets,
    bridges,
    componentParams: sortedComps.map((c) => ({
      id: c.id,
      kind: c.kind,
      params: c.params ?? {},
    })),
  };
  const provenanceSha256 = sha256HexSync(canonicalStringify(canonicalPayload));

  return {
    ok,
    islands,
    nets,
    bridges,
    diagnostics,
    provenanceSha256,
  };
}