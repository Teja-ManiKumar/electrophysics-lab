import { chromium, expect, test, type Page, type TestInfo } from '@playwright/test';

async function capture(page: Page, info: TestInfo, label: string) {
  const target = info.outputPath(label + '.png');
  const png = await page.screenshot({ path: target });
  expect(png.subarray(1, 4).toString()).toBe('PNG');
  await info.attach(label, { path: target, contentType: 'image/png' });
}

async function waitViewSettled(page: Page, expectedMode: 'closed' | 'cutaway' | 'exploded') {
  await expect.poll(async () => page.evaluate(() => {
    const bay = (window as any).__lab.worldRef.current.bay3;
    const st = bay.getPackageViewState();
    return st.transitionComplete ? st.mode : 'moving';
  }), { timeout: 10_000 }).toBe(expectedMode);

  return page.evaluate(() => {
    const bay = (window as any).__lab.worldRef.current.bay3;
    const lid = bay.group.getObjectByName('packageLid');
    const cap = lid?.getObjectByName('ihs-cutaway-cap');
    return {
      state: bay.getPackageViewState(),
      lidY: lid ? lid.position.y : 0,
      capVisible: Boolean(cap?.visible),
    };
  });
}

test('WP-7.3 SoC cutaway default visibility, three view modes, reference geometry and live tile telemetry', async ({ page }, info) => {
  const endpoint = process.env.EP_WP73_DESKTOP_CDP;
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
    if (desktop) await page.reload();
    else await page.goto('/');
    await expect(page.getByText('SHA-256 10/10 ✓', { exact: true })).toBeVisible({ timeout: 30_000 });
    await page.getByRole('button', { name: 'SoC Architect', exact: true }).click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.currentWorkspace)).toBe('soc');
    await page.evaluate(() => (window as any).__lab.store.set({ inspectorOpen: true }));
    await expect(page.getByTestId('soc-package-view-control')).toBeVisible();

    // 1. Default state: visibly lifted cutaway IHS with die unobstructed.
    const initial = await waitViewSettled(page, 'cutaway');
    expect(initial.state.dieVisible).toBe(true);
    expect(initial.capVisible).toBe(false);
    expect(Math.abs(initial.lidY - initial.state.targetLidY)).toBeLessThanOrEqual(initial.state.tolerance);
    await capture(page, info, 'soc-cutaway-default');

    // 2. Verify reference-scaled package structures & exact counts.
    const structure = await page.evaluate(() => {
      const bay = (window as any).__lab.worldRef.current.bay3;
      const pcb = bay.group.getObjectByName('pcb');
      const interposer = bay.group.getObjectByName('silicon-interposer');
      const lid = bay.group.getObjectByName('packageLid');
      return {
        counts: bay.packageStructureCounts(),
        pcbDims: pcb?.userData.dimensionsMm,
        interposerDims: interposer?.userData.dimensionsMm,
        lidDims: lid?.userData.dimensionsMm,
      };
    });
    expect(structure.counts).toEqual({
      gpuEus: 96,
      tpuTiles: 64,
      cpuCores: 8,
      smdCaps: 12,
      bgaBalls: 40,
      hbmStacks: 2,
    });
    expect(structure.pcbDims).toEqual({ w: 12.5, d: 9.0 });
    expect(structure.interposerDims).toEqual({ w: 10.0, d: 7.0 });
    expect(structure.lidDims).toMatchObject({ w: 12.5, d: 9.0 });

    // 3. Cycle all three view modes repeatedly and verify exact endpoint snapping + die visibility.
    await page.getByTestId('soc-view-closed').click();
    const closed = await waitViewSettled(page, 'closed');
    expect(closed.state.dieVisible).toBe(false);
    expect(closed.capVisible).toBe(true);
    expect(Math.abs(closed.lidY - closed.state.targetLidY)).toBeLessThanOrEqual(closed.state.tolerance);
    await capture(page, info, 'soc-closed');

    await page.getByTestId('soc-view-exploded').click();
    const exploded = await waitViewSettled(page, 'exploded');
    expect(exploded.state.dieVisible).toBe(true);
    expect(exploded.capVisible).toBe(false);
    expect(Math.abs(exploded.lidY - exploded.state.targetLidY)).toBeLessThanOrEqual(exploded.state.tolerance);
    await capture(page, info, 'soc-exploded');

    // Repeated switch confirms deterministic endpoint convergence without drift.
    await page.getByTestId('soc-view-closed').click();
    const closedAgain = await waitViewSettled(page, 'closed');
    expect(Math.abs(closedAgain.lidY - closedAgain.state.targetLidY)).toBeLessThanOrEqual(closedAgain.state.tolerance);

    await page.getByTestId('soc-view-cutaway').click();
    const cutawayAgain = await waitViewSettled(page, 'cutaway');
    expect(cutawayAgain.state.dieVisible).toBe(true);
    expect(Math.abs(cutawayAgain.lidY - cutawayAgain.state.targetLidY)).toBeLessThanOrEqual(cutawayAgain.state.tolerance);

    // 4. Live execution + raycast tile pick on the remodeled cutaway die.
    await page.getByTestId('soc-play').click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.bay3.livePacketStats().emitted), { timeout: 15_000 }).toBeGreaterThan(0);

    await page.getByTitle('Close (Esc)', { exact: true }).click();
    await expect.poll(() => page.evaluate(() => {
      const a = (window as any).__lab.worldRef.current.bay3.tileScreenAnchor('tpu-tile-3-4');
      return Boolean(a?.visible && document.elementFromPoint(a.x, a.y) instanceof HTMLCanvasElement);
    })).toBe(true);
    const pt = await page.evaluate(() => (window as any).__lab.worldRef.current.bay3.tileScreenAnchor('tpu-tile-3-4'));
    await page.mouse.click(pt.x, pt.y);
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.bay3.getSelection()?.tileId)).toBe('tpu-tile-3-4');

    await page.evaluate(() => (window as any).__lab.store.set({ inspectorOpen: true }));
    await expect(page.getByTestId('wp47-stress-panel')).toContainText('SIMULATED_PHYSICS_MODEL');
    await expect(page.getByTestId('wp47-stress-panel')).toContainText('Zone power');
    expect(errors).toEqual([]);
  } finally {
    await desktop?.close();
  }
});
