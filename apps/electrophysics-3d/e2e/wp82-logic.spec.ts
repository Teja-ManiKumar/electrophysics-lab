import { chromium, expect, test, type Page, type TestInfo } from '@playwright/test';

async function capture(page: Page, info: TestInfo, label: string) {
  const target = info.outputPath(label + '.png');
  const png = await page.screenshot({ path: target });
  expect(png.subarray(1, 4).toString()).toBe('PNG');
  await info.attach(label, { path: target, contentType: 'image/png' });
}

test('WP-8.2 Logic & Custom ICs workspace: multi-radix builder, mixed-radix refusal, Custom 3D IC, ALU composer & save/reopen', async ({ page }, info) => {
  test.setTimeout(240_000);

  const endpoint = process.env.EP_WP82_DESKTOP_CDP;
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

    await expect(page.getByText('SHA-256 10/10 ✓', { exact: true })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId('kernel-status-badge')).toContainText(desktop ? 'KERNEL: NATIVE RUST' : 'KERNEL: WASM', { timeout: 30_000 });

    // Open Logic & Custom ICs workspace tab (between Silicon CAD and SoC Architect)
    await page.getByRole('button', { name: 'Logic & Custom ICs', exact: true }).click();
    await expect(page.getByTestId('logic-studio-panel')).toBeVisible();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.currentWorkspace)).toBe('logic');

    // 1. Stimulate and verify all 4 radix families against live kernel truth-table & noise-margin fixtures
    const families: Array<{ id: string; radix: number; rows: number; marginText: string; inA: string; inB: string; expectedOut: string }> = [
      { id: 'q4', radix: 4, rows: 16, marginText: 'Noise Margin: 0.300 V', inA: '2', inB: '1', expectedOut: 'digit 1' },
      { id: 'binary', radix: 2, rows: 4, marginText: 'Noise Margin: 0.600 V', inA: '1', inB: '1', expectedOut: 'digit 1' },
      { id: 'ternary-balanced', radix: 3, rows: 9, marginText: 'Noise Margin: 0.450 V', inA: '2', inB: '1', expectedOut: 'digit 1' },
      { id: 'custom', radix: 5, rows: 25, marginText: 'Noise Margin: 0.225 V', inA: '4', inB: '2', expectedOut: 'digit 2' },
    ];
    for (const fam of families) {
      await page.getByTestId('logic-family-select').selectOption(fam.id);
      await page.getByTestId('logic-input-a').selectOption(fam.inA);
      await page.getByTestId('logic-input-b').selectOption(fam.inB);
      await expect(page.getByTestId('logic-sim-readout')).toContainText(`Truth Table (${fam.rows} rows, kernel ${fam.rows} rows)`, { timeout: 15_000 });
      await expect(page.getByTestId('logic-sim-readout')).toContainText(fam.marginText);
      await expect(page.getByTestId('logic-sim-readout')).toContainText(fam.expectedOut);
    }

    // Switch back to Q4, verify command history undo depth > 0, and trigger mixed-radix refusal
    await page.getByTestId('logic-family-select').selectOption('q4');
    const historyDepth = await page.evaluate(() => (window as any).__lab.history.undoDepth('logic'));
    expect(historyDepth).toBeGreaterThan(0);

    await page.getByTestId('logic-mixed-radix-btn').click();
    await expect(page.getByTestId('logic-refusal-banner')).toBeVisible();
    await expect(page.getByTestId('logic-refusal-banner')).toContainText('Mixed-radix connection refused');
    const wireCountAfterRefusal = await page.evaluate(() => (window as any).__lab.store.get().logic.wires.length);
    expect(wireCountAfterRefusal).toBe(3);

    // 2. Package as Custom 3D IC, instantiate in 3D viewport, and verify tampered import refusal
    await page.getByTestId('logic-tab-packager').click();
    await page.getByTestId('custom-ic-id-input').fill('q4_and_custom');
    await page.getByTestId('package-custom-ic-btn').click();
    await expect(page.getByTestId('custom-ic-card-q4_and_custom')).toBeVisible();
    await page.getByTestId('instantiate-custom-ic-btn').click();

    const instantiatedCount = await page.evaluate(() => {
      const grp = (window as any).__lab.worldRef.current.bayLogic.group.getObjectByName('logic-instantiated-ics');
      return grp ? grp.children.length : 0;
    });
    expect(instantiatedCount).toBeGreaterThan(0);

    const rawJson = await page.getByTestId('custom-ic-json-textarea').inputValue();
    const tampered = rawJson.replace('"q4_and_custom"', '"q4_and_tampered"');
    await page.getByTestId('custom-ic-json-textarea').fill(tampered);
    await page.getByTestId('import-custom-ic-btn').click();
    await expect(page.getByTestId('logic-refusal-banner')).toContainText('contentSeal mismatch');

    // 3. Verify Binary, Ternary and Q4 hierarchical ALU composer via live kernel (one dispatch per family)
    await page.getByTestId('logic-tab-alu').click();
    for (const aluCase of [
      { uiFam: 'q4', expectedId: 'alu_q4', a: '2', b: '3', res: 'Result = 1 (carry=1' },
      { uiFam: 'binary', expectedId: 'alu_binary', a: '1', b: '1', res: 'Result = 0 (carry=1' },
      { uiFam: 'ternary-balanced', expectedId: 'alu_balanced_ternary', a: '2', b: '2', res: 'Result = 1 (carry=1' },
    ]) {
      await page.getByTestId('alu-family-select').selectOption(aluCase.uiFam);
      await page.getByTestId('alu-opcode-select').selectOption('ADD');
      await page.getByTestId('alu-operand-a').fill(aluCase.a);
      await page.getByTestId('alu-operand-b').fill(aluCase.b);
      await expect(page.getByTestId('alu-result-readout')).toContainText(aluCase.res);
      await expect(page.getByTestId('alu-kernel-status')).toContainText(`${aluCase.expectedId} [KERNEL VERIFIED]`, { timeout: 150_000 });
    }

    await capture(page, info, desktop ? 'wp82-logic-native-rust' : 'wp82-logic-wasm');

    // 4. Verify Save/Auto-save -> Reload -> Restore preserves Logic workspace, custom ICs & 3D instances
    await page.evaluate(() => (window as any).__lab.project.autosaveNow());
    await page.waitForTimeout(300);
    await page.reload();
    await expect(page.getByText('SHA-256 10/10 ✓', { exact: true })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId('logic-studio-panel')).toBeVisible({ timeout: 15_000 });
    const restoredCustomIcs = await page.evaluate(() => (window as any).__lab.store.get().logic.customIcs.map((c: any) => c.icId));
    expect(restoredCustomIcs).toContain('q4_and_custom');

    // 5. Verify 1-5 workspace hotkeys still work cleanly
    await page.keyboard.press('1');
    await expect.poll(() => page.evaluate(() => (window as any).__lab.store.get().workspace)).toBe('quantum');
    await page.keyboard.press('3');
    await expect.poll(() => page.evaluate(() => (window as any).__lab.store.get().workspace)).toBe('logic');

    expect(errors).toEqual([]);
  } finally {
    await desktop?.close();
  }
});
