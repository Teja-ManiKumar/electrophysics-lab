import { chromium, expect, test, type Page, type TestInfo } from '@playwright/test';

async function capture(page: Page, info: TestInfo, label: string) {
  const target = info.outputPath(label + '.png');
  const png = await page.screenshot({ path: target });
  expect(png.subarray(1, 4).toString()).toBe('PNG');
  await info.attach(label, { path: target, contentType: 'image/png' });
}

test('WP-8.3 SoC Architect live chip studio: RV32IM, SIMT GPU, INT8/Q4 TPU, NoC/DVFS, tile binding & refusals', async ({ page }, info) => {
  test.setTimeout(120_000);

  const endpoint = process.env.EP_WP83_DESKTOP_CDP;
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

    // Open SoC Architect workspace and slide open the right Inspector drawer ([Tab] toggle)
    await page.getByRole('button', { name: 'SoC Architect', exact: true }).click();
    await page.keyboard.press('Tab');
    await expect
      .poll(async () => await page.evaluate(() => Boolean((window as any).__lab?.store?.get?.().inspectorOpen)), { timeout: 10_000 })
      .toBe(true);
    await expect(page.getByTestId('chip-studio-panel')).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId('chip-cpu-run-btn')).toBeInViewport({ timeout: 10_000 });

    // 1. RV32IM CPU live execution & register verification
    await page.getByTestId('chip-cpu-program').selectOption('asm');
    await page.getByTestId('chip-cpu-run-btn').click();
    await expect(page.getByTestId('chip-cpu-readout')).toContainText('x5=55', { timeout: 15_000 });
    await expect(page.getByTestId('chip-cpu-readout')).toContainText('x7=54');
    let selectedTile = await page.evaluate(() => (window as any).__lab.worldRef.current.bay3.getSelection()?.tileId);
    expect(selectedTile).toBe('cpu');
    await capture(page, info, desktop ? 'wp83-cpu-native' : 'wp83-cpu-wasm');

    // Switch to C-Binary MUL loop and verify clean run isolation (x5=30)
    await page.getByTestId('chip-cpu-program').selectOption('cbinary');
    await page.getByTestId('chip-cpu-run-btn').click();
    await expect(page.getByTestId('chip-cpu-readout')).toContainText('x5=30', { timeout: 15_000 });

    // 2. SIMT GPU uniform vs seeded divergent warps + invalid extent refusal
    await page.getByTestId('chip-tab-gpu').click();
    await page.getByTestId('chip-gpu-lanes').fill('64');
    await page.getByTestId('chip-gpu-warp-width').selectOption('32');
    await page.getByTestId('chip-gpu-div-mod').selectOption('0');
    await page.getByTestId('chip-gpu-run-btn').click();
    await expect(page.getByTestId('chip-gpu-readout')).toContainText('cycles=2 · divergenceEvents=0 · occupancy=1.000', { timeout: 15_000 });

    await page.getByTestId('chip-gpu-div-mod').selectOption('2');
    await page.getByTestId('chip-gpu-run-btn').click();
    await expect(page.getByTestId('chip-gpu-readout')).toContainText('cycles=4 · divergenceEvents=2 · occupancy=1.000', { timeout: 15_000 });
    selectedTile = await page.evaluate(() => (window as any).__lab.worldRef.current.bay3.getSelection()?.tileId);
    expect(selectedTile).toBe('gpu');
    await capture(page, info, desktop ? 'wp83-gpu-native' : 'wp83-gpu-wasm');

    // Invalid GPU extent refusal
    await page.getByTestId('chip-gpu-lanes').fill('0');
    await page.getByTestId('chip-gpu-run-btn').click();
    await expect(page.getByTestId('chip-refusal-banner')).toContainText('lanes=0');

    // 3. Systolic TPU INT8/QDQ & Q4 multi-radix + invalid extent refusal
    await page.getByTestId('chip-tab-tpu').click();
    await page.getByTestId('chip-tpu-mode').selectOption('int8');
    await page.getByTestId('chip-tpu-m').fill('16');
    await page.getByTestId('chip-tpu-n').fill('16');
    await page.getByTestId('chip-tpu-k').fill('16');
    await page.getByTestId('chip-tpu-run-btn').click();
    await expect(page.getByTestId('chip-tpu-readout')).toContainText('mode=INT8', { timeout: 15_000 });
    await expect(page.getByTestId('chip-tpu-readout')).toContainText('cycles=120');
    await expect(page.getByTestId('chip-tpu-readout')).toContainText('macOps=4096');

    await page.getByTestId('chip-tpu-mode').selectOption('q4');
    await page.getByTestId('chip-tpu-run-btn').click();
    await expect(page.getByTestId('chip-tpu-readout')).toContainText('mode=Q4', { timeout: 15_000 });
    await expect(page.getByTestId('chip-tpu-readout')).toContainText('cycles=152 (compute 120 + dequant 32)');
    await expect(page.getByTestId('chip-tpu-readout')).toContainText('Q4 digits[0..7]');
    selectedTile = await page.evaluate(() => (window as any).__lab.worldRef.current.bay3.getSelection()?.tileId);
    expect(selectedTile).toBe('tpu');
    await capture(page, info, desktop ? 'wp83-tpu-native' : 'wp83-tpu-wasm');

    // Invalid TPU extent refusal
    await page.getByTestId('chip-tpu-m').fill('0');
    await page.getByTestId('chip-tpu-run-btn').click();
    await expect(page.getByTestId('chip-refusal-banner')).toContainText('TPU GEMM dimensions refused');

    // 4. Unified Memory NoC & Closed-Loop DVFS (Hold -> Throttle -> Runaway)
    await page.getByTestId('chip-tab-noc').click();
    await page.getByTestId('chip-noc-arch').selectOption('unified');
    await page.getByTestId('chip-noc-dim').fill('32');
    await page.getByTestId('chip-dvfs-temp').fill('65');
    await page.getByTestId('chip-noc-run-btn').click();
    await expect(page.getByTestId('chip-noc-readout')).toContainText('DVFS: Hold', { timeout: 15_000 });

    await page.getByTestId('chip-dvfs-temp').fill('140');
    await page.getByTestId('chip-noc-run-btn').click();
    await expect(page.getByTestId('chip-noc-readout')).toContainText(/DVFS: Throttle/i, { timeout: 15_000 });

    await page.getByTestId('chip-dvfs-temp').fill('210');
    await page.getByTestId('chip-noc-run-btn').click();
    await expect(page.getByTestId('chip-noc-readout')).toContainText('DVFS: Runaway', { timeout: 15_000 });
    selectedTile = await page.evaluate(() => (window as any).__lab.worldRef.current.bay3.getSelection()?.tileId);
    expect(selectedTile).toBe('mem');
    await capture(page, info, desktop ? 'wp83-noc-dvfs-native' : 'wp83-noc-dvfs-wasm');

    // 5. WP-4.7 tile drill-down panel preserved alongside ChipStudio
    await page.getByTestId('wp47-selected-tile').scrollIntoViewIfNeeded();
    await expect(page.getByTestId('wp47-selected-tile')).toBeVisible();

    expect(errors).toEqual([]);
  } finally {
    await desktop?.close();
  }
});
