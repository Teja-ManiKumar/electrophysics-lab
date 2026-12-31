import { chromium, expect, test, type Page, type TestInfo } from '@playwright/test';

async function capture(page: Page, info: TestInfo, label: string) {
  const target = info.outputPath(label + '.png');
  const png = await page.screenshot({ path: target });
  expect(png.subarray(1, 4).toString()).toBe('PNG');
  await info.attach(label, { path: target, contentType: 'image/png' });
}

test('WP-8.1 verifies live kernel badge, input-driven telemetry, over-budget refusal & parity', async ({ page }, info) => {
  const endpoint = process.env.EP_WP81_DESKTOP_CDP;
  const desktop = endpoint ? await chromium.connectOverCDP(endpoint) : null;
  if (desktop) {
    const nativePage = desktop.contexts().flatMap((c) => c.pages())
      .find((candidate) => new URL(candidate.url()).hostname === 'tauri.localhost');
    if (!nativePage) throw new Error('Native WebView2 workbench missing');
    page = nativePage;
  }

  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));
  page.on('console', (msg) => {
    if (msg.type() === 'error' && !/favicon/i.test(msg.text())) errors.push(msg.text());
  });

  try {
    if (desktop) { await page.evaluate(() => localStorage.clear()); await page.reload(); }
    else await page.goto('/');

    const expectedBadge = desktop ? 'KERNEL: NATIVE RUST' : 'KERNEL: WASM';
    const expectedBackend = desktop ? 'native-rust' : 'wasm';

    await expect(page.getByText('SHA-256 10/10 ✓', { exact: true })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId('kernel-status-badge')).toHaveText(expectedBadge, { timeout: 30_000 });

    await page.getByRole('button', { name: 'Silicon CAD', exact: true }).click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.currentWorkspace)).toBe('silicon');

    const circuitRes = await page.evaluate(async () => {
      const k = (window as any).__lab.kernel;
      return k.solveDivider('silicon', 1.8, 1000, 1000);
    });
    expect(circuitRes.admitted).toBe(true);
    expect(circuitRes.backend).toBe(expectedBackend);
    expect(circuitRes.referenceVerified).toBe(true);
    expect(circuitRes.data.nodes.mid).toBeCloseTo(0.9, 6);
    expect(circuitRes.frame.format).toBe('invention-lab/solver-frame/1');

    const chipRes = await page.evaluate(async () => {
      return (window as any).__lab.kernel.dispatch('soc', { kind: 'chipStep', m: 16, n: 16, k: 16, tileTempsC: [70, 82] });
    });
    expect(chipRes.admitted).toBe(true);
    expect(chipRes.backend).toBe(expectedBackend);
    expect(chipRes.data.soc.cycleReductionPct).toBeGreaterThan(0);

    const logicRes = await page.evaluate(async () => {
      return (window as any).__lab.kernel.dispatch('logic', { kind: 'logicAnalyze', radix: 4, gate: 'AND' });
    });
    expect(logicRes.admitted).toBe(true);
    expect(logicRes.data.rowCount).toBe(16);

    const qasmRes = await page.evaluate(async () => {
      return (window as any).__lab.kernel.dispatch('quantum', {
        kind: 'quantumQasm',
        qasm: 'OPENQASM 2.0;\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];',
        seed: 7,
        readoutFidelity: 1.0,
      });
    });
    expect(qasmRes.admitted).toBe(true);
    expect(qasmRes.data.measurements).toBe(2);

    const refused = await page.evaluate(async () => {
      return (window as any).__lab.kernel.checkAdmission('quantum', { kind: 'quantum_interactive', nQubits: 8 });
    });
    expect(refused.admitted).toBe(false);
    expect(refused.reason).toContain('8 qubits > 6');
    await expect(page.getByTestId('kernel-refusal-badge')).toBeVisible();
    await expect(page.getByTestId('kernel-refusal-badge')).toContainText('8 qubits > 6');

    await capture(page, info, desktop ? 'wp81-native-rust-kernel' : 'wp81-wasm-kernel');
    expect(errors).toEqual([]);
  } finally {
    await desktop?.close();
  }
});
