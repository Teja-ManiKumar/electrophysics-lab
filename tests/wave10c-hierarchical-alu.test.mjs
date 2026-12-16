import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  TRACK10C_DUMP_SCHEMA,
  buildPostLayoutSpefStaTcl,
  verifyWave10cDumpSeal,
} from '../scripts/v4-oracles/track10c-alu-silicon-oracle.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

let cachedWasm = null;
async function loadWasmDispatcher() {
  if (cachedWasm) return cachedWasm;
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const mod = await WebAssembly.compile(readFileSync(wasmPath));
  let mem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    imports[imp.module][imp.name] = imp.name.includes('wbindgen_throw')
      ? (ptr, len) => { throw new Error(dec.decode(new Uint8Array(mem.buffer, ptr, len))); }
      : () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  mem = inst.exports.memory;
  const exp = inst.exports;
  cachedWasm = (payload, workspaceId = 'silicon') => {
    const reqBytes = enc.encode(JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'wave10c-' + payload.kind,
      workspaceId,
      payload,
    }));
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const len = Math.min(outLen, exp.ep_wasm_out_len());
      return JSON.parse(dec.decode(new Uint8Array(exp.memory.buffer, outPtr, len)));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };
  return cachedWasm;
}

test('Wave 10C: verifyWave10cDumpSeal detects 1-byte tamper & buildPostLayoutSpefStaTcl emits read_spef', () => {
  const mkDesign = (name) => {
    const gds = Buffer.from([0x00, 0x06, 0x00, 0x02, 0x02, 0x58]);
    const spef = '*SPEF "IEEE 1481-1998"\n';
    const verilog = `module ${name}(); endmodule\n`;
    return {
      role: 'clean_alu',
      clockPeriodNs: 20,
      result: {
        designName: name,
        gdsiiBase64: gds.toString('base64'),
        gdsiiSha256: createHash('sha256').update(gds).digest('hex'),
        spef,
        spefSha256: createHash('sha256').update(spef, 'utf8').digest('hex'),
        mappedVerilog: verilog,
        mappedVerilogSha256: createHash('sha256').update(verilog, 'utf8').digest('hex'),
        goldenSpiceNetlist: '.subckt x a\n.ends\n',
      },
    };
  };
  const payloadJson = JSON.stringify({
    designs: [mkDesign('alu2'), mkDesign('alu4'), mkDesign('alu2_defect')],
  });
  const sha = createHash('sha256').update(payloadJson, 'utf8').digest('hex');

  const valid = JSON.stringify({
    schema: TRACK10C_DUMP_SCHEMA,
    crateName: 'ep-chip',
    payloadJson,
    payloadSha256: sha,
  });
  assert.equal(verifyWave10cDumpSeal(valid).ok, true);

  const tampered = JSON.stringify({
    schema: TRACK10C_DUMP_SCHEMA,
    crateName: 'ep-chip',
    payloadJson: payloadJson.replace('alu4', 'alu9'),
    payloadSha256: sha,
  });
  assert.equal(verifyWave10cDumpSeal(tampered).ok, false);

  const tcl = buildPostLayoutSpefStaTcl({
    libPath: 'C:\\libs\\tt.lib',
    verilogPath: 'C:\\tmp\\alu4.v',
    spefPath: 'C:\\tmp\\alu4.spef',
    topModule: 'alu4',
    clockPeriodNs: 20,
  });
  assert.match(tcl, /read_spef "C:\/tmp\/alu4\.spef"/);
  assert.match(tcl, /link_design alu4/);
});

test('Wave 10C WASM: hierarchicalAluCompile synthesizes 4-bit ALU (DRC=0, LVS=clean, Met1-Met4, SPEF) & refuses bad requests', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }
  const call = await loadWasmDispatcher();

  const resp = call({
    kind: 'hierarchicalAluCompile',
    bitWidth: 4,
    designName: 'alu4',
  });
  assert.equal(resp.admitted, true, `4-bit ALU failed: ${resp.reason}`);
  assert.equal(resp.data.signoffPass, true);
  assert.equal(resp.data.drc.clean, true);
  assert.equal(resp.data.lvs.clean, true);
  assert.equal(resp.data.gdsRoundTripVerified, true);
  assert.equal(resp.data.functionalVectorsVerified, 2048);
  assert.equal(resp.data.pnr.rowCount, 4);
  assert.equal(resp.data.pnr.met4PowerStripes, 4);
  assert.ok(resp.data.pnr.tapCellCount >= 12);
  assert.ok(resp.data.lvs.schematicDevices >= 300);
  assert.match(resp.data.spef, /\*SPEF "IEEE 1481-1998"/);
  assert.match(resp.data.spef, /\*D_NET cout /);

  // Fail-closed DRC negative control.
  const defResp = call({
    kind: 'hierarchicalAluCompile',
    bitWidth: 2,
    designName: 'alu2_defect',
    injectDrcDefect: true,
  });
  assert.equal(defResp.admitted, true);
  assert.equal(defResp.data.signoffPass, false);
  assert.equal(defResp.data.drc.clean, false);

  // Fail-closed out-of-range bitWidth refusal.
  const badResp = call({
    kind: 'hierarchicalAluCompile',
    bitWidth: 0,
  });
  assert.equal(badResp.admitted, false);
});