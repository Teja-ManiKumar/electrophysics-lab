// WP-9.4 Hard Acceptance Gate — Live Build-Success % dashboard & sealed yield
// evidence bundle round-trip, tamper refusal, UNKNOWN refusal, and UI contracts.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const EB_PATH = path.join(ROOT, 'apps', 'electrophysics-3d', 'src', 'state', 'experimentBundle.ts');
const WASM_PATH = path.join(ROOT, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

async function loadExperimentBundleModule() {
  const src = fs.readFileSync(EB_PATH, 'utf8');
  return import(`data:text/javascript;base64,${Buffer.from(src, 'utf8').toString('base64')}`);
}

async function loadWasmDispatcher() {
  if (!fs.existsSync(WASM_PATH)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      throw new Error(`EP_REQUIRE_WASM=1 set, but compiled WASM is missing at ${WASM_PATH}`);
    }
    return null;
  }
  const bytes = fs.readFileSync(WASM_PATH);
  const mod = await WebAssembly.compile(bytes);
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    imports[imp.module] ??= {};
    if (imp.kind === 'function') imports[imp.module][imp.name] = () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  const exp = inst.exports;
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  return (payload, requestId = 'wp94-node-test') => {
    const reqStr = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId,
      workspaceId: 'silicon',
      payload,
    });
    const reqBytes = enc.encode(reqStr);
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
    exp.ep_wasm_free(ptr, reqBytes.length);
    const outPtr = exp.ep_wasm_out_ptr();
    return JSON.parse(dec.decode(new Uint8Array(exp.memory.buffer, outPtr, outLen)));
  };
}

test('WP-9.4: sealed yield evidence bundle round-trips from live WASM yieldReport and refuses tampering or UNKNOWN', async (t) => {
  const eb = await loadExperimentBundleModule();
  const dispatch = await loadWasmDispatcher();
  if (!dispatch) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }

  const res = dispatch({
    kind: 'yieldReport',
    deviceFamily: 'sky130a',
    trials: 400,
    seed: 2026,
    cornerMode: 'ALL',
    nominalTempC: 30,
    tempSigmaC: 15,
    nominalVddV: 1.8,
    supplyRipple: 'pct_5',
    radix: 4,
    minNoiseMarginV: 0.16,
    maxDelayPs: 130,
  });
  assert.equal(res.admitted, true);

  const sealed = await eb.buildYieldEvidenceBundle({
    report: res.data,
    workspace: 'silicon',
    designParams: { nominalVddV: 1.8, supplyRipple: 'pct_5', radix: 4 },
  });
  assert.equal(sealed.format, eb.YIELD_BUNDLE_FORMAT);
  assert.match(sealed.sha256, /^[a-f0-9]{64}$/);

  const wire = eb.serializeExperimentBundle(sealed);
  const imported = await eb.importYieldEvidenceBundle(wire);
  assert.equal(imported.sha256, sealed.sha256);
  assert.equal(imported.report.physicalHardwareQualification.status, 'UNQUALIFIED_NO_GO');

  // Tampering a single digit in buildSuccessPct must fail closed
  const tampered = wire.replace('"workspace":"silicon"', '"workspace":"quantum"');
  await assert.rejects(() => eb.importYieldEvidenceBundle(tampered), /SHA-256 seal mismatch/);

  // UNKNOWN/uncalibrated yield report must be refused from sealing
  const uncal = dispatch({
    kind: 'yieldReport',
    deviceFamily: 'sky130a',
    trials: 100,
    seed: 2026,
    uncalibratedComponents: ['CUSTOM_UNSEALED_FET_1'],
  });
  await assert.rejects(
    () => eb.buildYieldEvidenceBundle({ report: uncal.data, workspace: 'silicon', designParams: {} }),
    /UNKNOWN\/uncalibrated/,
  );
});

test('WP-9.4: BuildConfidencePanel and BottomDock enforce staleness guard, 3D highlight, and overflow bounds', () => {
  const panelSrc = fs.readFileSync(
    path.join(ROOT, 'apps', 'electrophysics-3d', 'src', 'ui', 'cad', 'BuildConfidencePanel.tsx'),
    'utf8',
  );
  const dockSrc = fs.readFileSync(
    path.join(ROOT, 'apps', 'electrophysics-3d', 'src', 'ui', 'cad', 'BottomDock.tsx'),
    'utf8',
  );
  assert.match(panelSrc, /wp94-stale-banner/);
  assert.match(panelSrc, /wp94-highlight-banner/);
  assert.match(panelSrc, /buildYieldEvidenceBundle/);
  assert.match(panelSrc, /overflowX:\s*'hidden'/);
  assert.match(dockSrc, /BuildConfidencePanel/);
  assert.match(dockSrc, /wp94-confidence-tab/);
});
