import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  V3_WORKBENCH_ENGINE_KINDS,
  STARTER_VERILOG_RTL,
  STARTER_DRC_RULES_SEXPR,
  STARTER_OPENQASM_CIRCUIT,
  STARTER_QEC_DEM_TEXT,
  STARTER_GDB_WORDS_HEX,
  STARTER_GDB_COMMANDS,
  buildRtlCompilePayload,
  buildTpuAccelPayload,
  buildBusFabricPayload,
  buildGdbSessionPayload,
  buildPnsRoutePayload,
  buildDrcConstraintsPayload,
  buildQuantumTranspilePayload,
  buildQuantumTrajectoryPayload,
  buildQecDemDecodePayload,
  buildQuantumXebPayload,
  buildAcausalDaePayload,
  buildFmiCoSimPayload,
  formatPanelRefusal,
} from '../apps/electrophysics-3d/src/bays/cad/v3WorkbenchEnginesModel.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const uiRoot = path.join(root, 'apps', 'electrophysics-3d', 'src', 'ui');
const wasmPath = path.join(root, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

function walkTsxFiles(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) return walkTsxFiles(full);
    return entry.name.endsWith('.tsx') ? [full] : [];
  });
}

async function loadWasmDispatcher() {
  const bytes = fs.readFileSync(wasmPath);
  const mod = await WebAssembly.compile(bytes);
  const decoder = new TextDecoder();
  const encoder = new TextEncoder();
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    imports[imp.module][imp.name] = () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  const exp = inst.exports;
  return (workspaceId, payload) => {
    const reqJson = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: `v3-009-${payload.kind}`,
      workspaceId,
      payload,
    });
    const reqBytes = encoder.encode(reqJson);
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const len = Math.min(outLen, exp.ep_wasm_out_len());
      return JSON.parse(decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, len)));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };
}

test('V3-009: zero dead V2/V3 LivePayload variants — all 11 engines are wired into mounted .tsx studio panels', () => {
  const tsxFiles = walkTsxFiles(uiRoot);
  const corpus = tsxFiles.map((f) => ({
    rel: path.relative(root, f),
    src: fs.readFileSync(f, 'utf8'),
  }));

  for (const kind of V3_WORKBENCH_ENGINE_KINDS) {
    const wiredIn = corpus.filter(
      ({ src }) =>
        src.includes(`kind: '${kind}'`) &&
        src.includes('kernelClient.dispatch')
    );
    assert.ok(
      wiredIn.length >= 1,
      `LivePayload kind '${kind}' must be dispatched by at least one live .tsx studio panel`
    );
  }

  // Verify every new panel is actually mounted in its parent studio
  const mounts = [
    ['apps/electrophysics-3d/src/ui/logic/LogicStudio.tsx', 'V3RtlCompilerPanel'],
    ['apps/electrophysics-3d/src/ui/soc/ChipStudio.tsx', 'V3SocEnginesPanel'],
    ['apps/electrophysics-3d/src/ui/board/BoardStudio.tsx', 'V3PcbEnginesPanel'],
    ['apps/electrophysics-3d/src/ui/quantum/QuantumStudio.tsx', 'V3QuantumEnginesPanel'],
    ['apps/electrophysics-3d/src/ui/cad/V6MultiPhysicsStudio.tsx', 'V3AcausalFmiPanel'],
  ];
  for (const [rel, symbol] of mounts) {
    const src = fs.readFileSync(path.join(root, rel), 'utf8');
    assert.ok(src.includes(`<${symbol}`), `${rel} must mount <${symbol} />`);
  }
});

test('V3-009: all 11 interactive panel payloads execute live in WASM and surface verbatim fail-closed refusals', async (t) => {
  if (!fs.existsSync(wasmPath)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      assert.fail(`EP_REQUIRE_WASM=1 but missing ${wasmPath}`);
    }
    t.skip('ep_kernel_wasm.wasm not built in plain Node CI (verified in WASM job with EP_REQUIRE_WASM=1)');
    return;
  }
  const dispatchWasm = await loadWasmDispatcher();

  const positiveCases = [
    ['logic', buildRtlCompilePayload(STARTER_VERILOG_RTL, 'custom_alu4', 1000)],
    ['soc', buildTpuAccelPayload({ m: 4, k: 4, n: 4, aVal: 1, bVal: 2, arrayDim: 2 })],
    ['soc', buildBusFabricPayload({ name: 'ui_fabric_v3', freqMhz: 125 })],
    ['soc', buildGdbSessionPayload(STARTER_GDB_WORDS_HEX, STARTER_GDB_COMMANDS)],
    ['board', buildPnsRoutePayload({ net: 'UI_SPI_MOSI', x2Mm: 28 })],
    ['board', buildDrcConstraintsPayload(STARTER_DRC_RULES_SEXPR, 0.25)],
    ['quantum', buildQuantumTranspilePayload(STARTER_OPENQASM_CIRCUIT)],
    ['quantum', buildQuantumTrajectoryPayload(STARTER_OPENQASM_CIRCUIT, { numTrajectories: 8 })],
    ['quantum', buildQecDemDecodePayload(STARTER_QEC_DEM_TEXT, '0')],
    ['quantum', buildQuantumXebPayload({ numQubits: 3, depthsCsv: '2, 6, 12' })],
    ['silicon', buildAcausalDaePayload({ rOhm: 1000, cF: 1e-3, tEndS: 1.0 })],
    ['silicon', buildFmiCoSimPayload({ rOhm: 1000, cF: 1e-3, tEndS: 1.0, stepSizeS: 0.05 })],
  ];

  for (const [ws, payload] of positiveCases) {
    const resp = dispatchWasm(ws, payload);
    assert.equal(resp.admitted, true, `Panel payload ${payload.kind} refused: ${JSON.stringify(resp)}`);
    assert.equal(formatPanelRefusal(payload.kind, resp), null);
  }

  // Negative controls: malformed inputs MUST refuse fail-closed with verbatim panel refusal text
  const negativeCases = [
    ['logic', buildRtlCompilePayload('   ', 'custom_alu4', 1000)],
    ['board', buildDrcConstraintsPayload('((broken-sexpr', 0.25)],
    ['quantum', buildQecDemDecodePayload('error(1.9) D0 D1\n', '0')],
    ['silicon', buildFmiCoSimPayload({ modelDescriptionXml: '<bad-xml>' })],
  ];
  for (const [ws, payload] of negativeCases) {
    const resp = dispatchWasm(ws, payload);
    assert.equal(resp.admitted, false, `Malformed ${payload.kind} should fail closed`);
    const banner = formatPanelRefusal(payload.kind, resp);
    assert.ok(banner && banner.startsWith(`REFUSED (${payload.kind}):`) && banner.length > 25);
  }
});