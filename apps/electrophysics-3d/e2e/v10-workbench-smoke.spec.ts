import { test, expect } from '@playwright/test';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const appRoot = path.resolve(here, '..');

test.use({
  launchOptions: { args: ['--enable-unsafe-swiftshader', '--use-angle=swiftshader'] },
});

test('v10.0 React workbench boots cleanly with a valid, executable WASM kernel', async ({ page }) => {
  // 1. Built dist must include valid ep_kernel_wasm.wasm
  const distWasm = path.join(appRoot, 'dist', 'wasm', 'ep_kernel_wasm.wasm');
  expect(existsSync(distWasm), `Missing built kernel at ${distWasm}`).toBe(true);
  const diskBytes = readFileSync(distWasm);
  expect(diskBytes.length).toBeGreaterThan(50_000);
  expect(WebAssembly.validate(diskBytes)).toBe(true);

  // 2. Capture fatal browser errors while booting the React workbench
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(`pageerror: ${String(err)}`));
  page.on('console', (msg) => {
    if (msg.type() === 'error') errors.push(`console.error: ${msg.text()}`);
  });

  await page.goto('/');
  await expect(page.locator('div[title*="ViewCube"] canvas')).toBeVisible({ timeout: 60_000 });

  // 3. Preview server serves /wasm/ep_kernel_wasm.wasm and browser can execute schematicErc
  const wasmResp = await page.request.get('/wasm/ep_kernel_wasm.wasm');
  expect(wasmResp.status()).toBe(200);
  const servedBytes = await wasmResp.body();
  expect(servedBytes.length).toBe(diskBytes.length);

  const ercResult = await page.evaluate(async () => {
    const res = await fetch('/wasm/ep_kernel_wasm.wasm');
    const bytes = await res.arrayBuffer();
    const mod = await WebAssembly.compile(bytes);
    const dec = new TextDecoder();
    const enc = new TextEncoder();
    let mem: WebAssembly.Memory | null = null;
    const imports: WebAssembly.Imports = {};
    for (const imp of WebAssembly.Module.imports(mod)) {
      if (!imports[imp.module]) imports[imp.module] = {};
      if (imp.kind !== 'function') continue;
      (imports[imp.module] as Record<string, unknown>)[imp.name] = imp.name.includes('wbindgen_throw')
        ? (ptr: number, len: number) => {
            throw new Error(mem ? dec.decode(new Uint8Array(mem.buffer, ptr, len)) : 'wasm panic');
          }
        : () => 0;
    }
    const inst = await WebAssembly.instantiate(mod, imports);
    const exp = inst.exports as Record<string, unknown>;
    mem = exp.memory as WebAssembly.Memory;
    const req = enc.encode(JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'v10-smoke-erc',
      workspaceId: 'board',
      payload: {
        kind: 'schematicErc',
        supplyV: 5.0,
        components: [
          { id: 'r1', kind: 'resistor', label: 'R1', valueOhm: 1000, netA: 'VDD', netB: 'OUT' },
          { id: 'r2', kind: 'resistor', label: 'R2', valueOhm: 1000, netA: 'OUT', netB: 'GND' },
        ],
      },
    }));
    const alloc = exp.ep_wasm_alloc as (n: number) => number;
    const dispatch = exp.ep_wasm_dispatch as (p: number, n: number) => number;
    const outPtrFn = exp.ep_wasm_out_ptr as () => number;
    const outLenFn = exp.ep_wasm_out_len as () => number;
    const free = exp.ep_wasm_free as (p: number, n: number) => void;
    const ptr = alloc(req.length);
    try {
      new Uint8Array(mem.buffer, ptr, req.length).set(req);
      const n = dispatch(ptr, req.length);
      const len = Math.min(n, outLenFn());
      return JSON.parse(dec.decode(new Uint8Array(mem.buffer, outPtrFn(), len)));
    } finally {
      free(ptr, req.length);
    }
  });

  expect(ercResult.admitted).toBe(true);
  expect(ercResult.data?.erc?.clean).toBe(true);
  expect(errors, `Unexpected browser errors:\n${errors.join('\n')}`).toEqual([]);
});