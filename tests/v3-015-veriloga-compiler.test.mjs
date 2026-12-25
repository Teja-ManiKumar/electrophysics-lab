import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(root, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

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
  return (payload, workspaceId = 'silicon') => {
    const reqJson = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'v3-015-wasm',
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

test('V3-015 WASM: live verilogACompile verifies Shockley diode AD Jacobian (<1e-8), KCL=0, ddt(Q) AC & fail-closed diagnostics', async (t) => {
  if (!fs.existsSync(wasmPath)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      assert.fail(`EP_REQUIRE_WASM=1 but missing ${wasmPath}`);
    }
    t.skip('ep_kernel_wasm.wasm not built in plain Node CI (verified in EP_REQUIRE_WASM=1 job)');
    return;
  }
  const dispatch = await loadWasmDispatcher();

  const src = `
    module va_diode(a, k);
      inout a, k;
      electrical a, k;
      parameter real Is = 1e-14 from (0.0:inf);
      parameter real Cjo = 1e-12 from [0.0:inf);
      real vd, id;
      analog begin
        vd = V(a, k);
        id = Is * (limexp(vd / $vt) - 1.0);
        I(a, k) <+ id + ddt(Cjo * vd);
        I(a, k) <+ white_noise(2.0 * 1.602176634e-19 * abs(id), "shot");
      end
    endmodule
  `;
  const resp = dispatch({
    kind: 'verilogACompile',
    source: src,
    vStart: 0.2,
    vStop: 0.7,
    points: 11,
    acFreqHz: 1e6,
  });
  assert.equal(resp.admitted, true, JSON.stringify(resp));
  assert.equal(resp.data.moduleName, 'va_diode');
  assert.ok(resp.data.maxJacobianFdRelErr < 1e-8, `AD err=${resp.data.maxJacobianFdRelErr}`);
  assert.ok(resp.data.maxKclResidual < 1e-12, `KCL=${resp.data.maxKclResidual}`);
  assert.ok(resp.data.acY00ImS > 0, 'ddt(Cjo*vd) must produce positive AC susceptance');
  assert.ok(resp.data.noisePsdAtAcFreqA2PerHz > 0, 'white_noise must produce positive PSD');

  // Fail-closed negative control: undeclared node refused with line/col diagnostic
  const bad = dispatch({
    kind: 'verilogACompile',
    source: 'module bad(a, b); inout a, b; electrical a, b; analog begin I(a, missing_node) <+ V(a, b); end endmodule',
  });
  assert.equal(bad.admitted, false);
  assert.match(bad.reason, /undeclared electrical node 'missing_node'/);
});