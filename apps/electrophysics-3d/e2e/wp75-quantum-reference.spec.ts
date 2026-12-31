import { chromium, expect, test, type Page, type TestInfo } from '@playwright/test';

async function capture(page: Page, info: TestInfo, label: string) {
  const target = info.outputPath(label + '.png');
  const png = await page.screenshot({ path: target });
  expect(png.subarray(1, 4).toString()).toBe('PNG');
  await info.attach(label, { path: target, contentType: 'image/png' });
}

test('WP-7.5 switches all 3 quantum modalities with hardware/optical readouts & verifies Reference Library spec browser', async ({ page }, info) => {
  const endpoint = process.env.EP_WP75_DESKTOP_CDP;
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
    await page.getByRole('button', { name: 'Quantum Lab', exact: true }).click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.currentWorkspace)).toBe('quantum');
    await page.evaluate(() => (window as any).__lab.store.set({ inspectorOpen: true }));

    // --- 1. Dilution refrigerator modality: machined flanges, SMA collars, strap clamps + pulse interaction ---
    await page.getByRole('button', { name: 'Dilution refrigerator', exact: true }).click();
    await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.setPulseLevel(0.9));
    const fridge = await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.getModalityReadout());
    expect(fridge.mode).toBe('fridge');
    expect(fridge.provenance).toBe('SIMULATED_PHYSICS_MODEL');
    expect(fridge.fridge.flangeCount).toBe(4);
    expect(fridge.fridge.smaCollarCount).toBe(21);
    expect(fridge.fridge.strapCollarCount).toBe(6);
    expect(fridge.pulseLevel).toBeGreaterThan(0.5);
    await capture(page, info, 'quantum-fridge-rig');

    // --- 2. Photonic MZI modality: physical cladding glass + thermo-optic heater phase interaction ---
    await page.getByRole('button', { name: 'Photonic MZI chip', exact: true }).click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.bay1.getMode())).toBe('mzi');
    await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.setMziHeaterPowerMw(5.0));
    const mzi = await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.getModalityReadout());
    expect(mzi.mode).toBe('mzi');
    expect(mzi.provenance).toBe('SIMULATED_OPTICAL_MODEL');
    expect(mzi.mzi.hasPhysicalCladding).toBe(true);
    expect(mzi.mzi.phaseRad).toBeCloseTo(Math.PI, 4);
    expect(mzi.mzi.crossTransmission).toBeCloseTo(1.0, 4);
    await capture(page, info, 'quantum-mzi-rig');

    // --- 3. Neutral-atom UHV tweezer modality: CF flanges, transparent glazing, Rydberg drive & atom pickability ---
    await page.getByRole('button', { name: 'Tweezer grid', exact: true }).click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.bay1.getMode())).toBe('tweezer');
    await page.evaluate(() => (window as any).__lab.worldRef.current.bay1.setTweezerRydbergDrive(0.85));
    const tweezer = await page.evaluate(() => {
      const bay1 = (window as any).__lab.worldRef.current.bay1;
      const readout = bay1.getModalityReadout();
      const shell = bay1.group.getObjectByName('uhv-chamber-shell');
      return { readout, shellOpacity: shell?.material?.opacity ?? 1 };
    });
    expect(tweezer.readout.mode).toBe('tweezer');
    expect(tweezer.readout.provenance).toBe('SIMULATED_QUANTUM_MODEL');
    expect(tweezer.readout.tweezer.atomCount).toBe(64);
    expect(tweezer.readout.tweezer.blockadeHaloCount).toBe(12);
    expect(tweezer.readout.tweezer.cfFlangeCount).toBe(4);
    expect(tweezer.readout.tweezer.rydbergDrive).toBeCloseTo(0.85, 3);
    expect(tweezer.shellOpacity).toBeLessThan(0.35);
    await capture(page, info, 'quantum-tweezer-rig');

    // --- 4. Reference Library Engineering Specification Browser ---
    await page.getByRole('button', { name: 'Reference Library', exact: true }).click();
    await expect(page.getByTestId('reference-spec-browser')).toBeVisible();
    await expect(page.getByTestId('spec-browser-integrity')).toContainText('SHA-256 10/10 ✓');

    // Citation 1: SKY130A gate oxide SOA max Vgs = 1.95 V (02_semiconductor_pdk_silicon)
    const search = page.getByTestId('spec-search-input');
    await search.fill('core_soa_max_vgs_v');
    const row1 = page.getByTestId('spec-row-02_semiconductor_pdk_silicon:parameters.sky130a.core_soa_max_vgs_v');
    await expect(row1).toBeVisible();
    await row1.click();
    await expect(page.getByTestId('spec-detail-value')).toHaveText('1.95');
    await expect(page.getByTestId('spec-detail-unit')).toContainText('V');
    await expect(page.getByTestId('spec-detail-source-id')).toHaveText('02_semiconductor_pdk_silicon');
    await expect(page.getByTestId('spec-detail-citation')).toContainText('SkyWater');
    await expect(page.getByTestId('spec-detail-sha256')).toHaveText(/^[a-f0-9]{64}$/);

    // Citation 2: Copper melting threshold = 1085 °C (06_failure_physics_thresholds) + keyboard navigation
    await search.fill('cu_melting_c');
    const row2 = page.getByTestId('spec-row-06_failure_physics_thresholds:failure_thresholds.cu_melting_c');
    await expect(row2).toBeVisible();
    await row2.click();
    await expect(page.getByTestId('spec-detail-value')).toHaveText('1085');
    await expect(page.getByTestId('spec-detail-unit')).toContainText('°C');
    await expect(page.getByTestId('spec-detail-source-id')).toHaveText('06_failure_physics_thresholds');

    // Keyboard navigation across multiple rows (ArrowDown moves selection)
    await search.fill('sky130a');
    await expect(page.getByTestId('spec-results-list').locator('[role="option"]').first()).toBeVisible();
    const beforeKey = await page.getByTestId('spec-detail-pane').innerText();
    await search.press('ArrowDown');
    await expect.poll(() => page.getByTestId('spec-detail-pane').innerText()).not.toBe(beforeKey);
    await capture(page, info, 'reference-spec-browser');

    // Workspace round-trip preserves browser search & selection state
    await page.getByRole('button', { name: 'Quantum Lab', exact: true }).click();
    await expect(page.getByTestId('reference-spec-browser')).toBeHidden();
    await page.getByRole('button', { name: 'Reference Library', exact: true }).click();
    await expect(page.getByTestId('reference-spec-browser')).toBeVisible();
    await expect(page.getByTestId('spec-search-input')).toHaveValue('sky130a');

    expect(errors).toEqual([]);
  } finally {
    await desktop?.close();
  }
});
