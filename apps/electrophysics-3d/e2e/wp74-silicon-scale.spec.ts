import { chromium, expect, test, type Page, type TestInfo } from '@playwright/test';

async function capture(page: Page, info: TestInfo, label: string) {
  const target = info.outputPath(label + '.png');
  const png = await page.screenshot({ path: target });
  expect(png.subarray(1, 4).toString()).toBe('PNG');
  await info.attach(label, { path: target, contentType: 'image/png' });
}

test('WP-7.4 Wafer Bench default, Q4 Cell Stack 12-layer scale inspection, zero wafer Q4 picks & probe/edit restore after switching twice', async ({ page }, info) => {
  const endpoint = process.env.EP_WP74_DESKTOP_CDP;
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
    await page.getByRole('button', { name: 'Silicon CAD', exact: true }).click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.currentWorkspace)).toBe('silicon');
    await page.evaluate(() => (window as any).__lab.store.set({ inspectorOpen: true, sandboxOpen: true }));
    await expect(page.getByTestId('silicon-view-mode-control')).toBeVisible();

    // 1. Default mode is Wafer Bench: zero stray Q4 towers and zero Q4 picks in wafer hover targets.
    const waferInitial = await page.evaluate(() => {
      const world = (window as any).__lab.worldRef.current;
      const bay = world.bay2;
      const q4InBay = Boolean(bay.group.getObjectByName('sky130-poly-cell-stage'));
      const q4InHover = world.hoverables.some((o: any) => String(o.name || '').startsWith('poly-cell-') || String(o.name || '').startsWith('q4_'));
      return {
        view: bay.getViewState(),
        q4InBay,
        q4InHover,
        hasWafer: Boolean(bay.group.getObjectByName('wafer')),
        hasSpringProbe: Boolean(bay.group.getObjectByName('spring probe')),
      };
    });
    expect(waferInitial.view.mode).toBe('wafer');
    expect(waferInitial.view.q4Mounted).toBe(false);
    expect(waferInitial.q4InBay).toBe(false);
    expect(waferInitial.q4InHover).toBe(false);
    expect(waferInitial.hasWafer).toBe(true);
    expect(waferInitial.hasSpringProbe).toBe(true);

    // 2. Place a supply rail + resistor, route a wire, and seat a spring-loaded P probe on the wafer bench.
    await page.evaluate(() => {
      const btn = [...document.querySelectorAll('button')].find((b) => b.textContent?.includes('+ rail'));
      btn?.click();
    });
    await expect.poll(() => page.evaluate(() => (window as any).__lab.store.get().sandboxComponents.length)).toBe(1);
    await page.evaluate(() => {
      const lab = (window as any).__lab;
      const comps = lab.store.get().sandboxComponents;
      lab.store.set({
        sandboxComponents: [
          ...comps,
          { id: 'resistor_1', kind: 'resistor', params: {}, nodes: ['drain', 'gnd'], position: [1.5, 0.8] },
        ],
      });
    });
    await expect.poll(() => page.evaluate(() => (window as any).__lab.store.get().sandboxComponents.length)).toBe(2);

    // Route wire rail_0 -> resistor_1 via W tool clicks.
    await page.keyboard.press('w');
    const ptRail = await page.evaluate(() => {
      const lab = (window as any).__lab;
      return lab.projectToScreen(lab.worldRef.current.bay2.group.getObjectByName('sandbox-rail_0'));
    });
    const ptRes = await page.evaluate(() => {
      const lab = (window as any).__lab;
      return lab.projectToScreen(lab.worldRef.current.bay2.group.getObjectByName('sandbox-resistor_1'));
    });
    await page.mouse.click(ptRail.x, ptRail.y);
    await page.mouse.click(ptRes.x, ptRes.y);
    await expect.poll(() => page.evaluate(() => (window as any).__lab.store.get().wires?.length ?? 0)).toBe(1);

    // Pin spring-loaded probe on resistor_1 via P tool.
    await page.keyboard.press('p');
    await page.mouse.click(ptRes.x, ptRes.y);
    await expect.poll(() => page.evaluate(() => {
      const probes = (window as any).__lab.worldRef.current.bay2.getProbeContactTelemetry();
      const user = probes.find((p: any) => p.kind === 'user');
      return Boolean(user && user.contacted && user.springCompression > 0.04 && user.voltageV !== null);
    }), { timeout: 15_000 }).toBe(true);

    // Set a settled custom user wafer camera pose so restore verification is
    // deterministic at both 60 FPS native WebView2 and slower SwiftShader speeds.
    await page.evaluate(() => {
      const rig = (window as any).__lab.cameraRig;
      rig.target.set(0.4, 1.2, -0.2);
      rig.goalTarget.set(0.4, 1.2, -0.2);
      rig.radius = rig.goalRadius = 12.25;
      rig.azimuth = rig.goalAzimuth = 0.55;
      rig.elevation = rig.goalElevation = 0.62;
    });

    const beforeSwitch = await page.evaluate(() => {
      const lab = (window as any).__lab;
      const rig = lab.cameraRig;
      return {
        camera: {
          rx: rig.target.x, ry: rig.target.y, rz: rig.target.z,
          radius: rig.radius, azimuth: rig.azimuth, elevation: rig.elevation,
        },
        components: lab.store.get().sandboxComponents.map((c: any) => c.id),
        wires: lab.store.get().wires?.length ?? 0,
        probes: lab.worldRef.current.bay2.getProbeContactTelemetry(),
      };
    });
    await capture(page, info, 'silicon-wafer-bench');

    // 3. Switch to Q4 Cell Stack mode: verify separate root, 12 sealed layers, beveled metals, translucent dielectrics & framing.
    await page.getByTestId('silicon-mode-q4-stack').click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.bay2.getViewMode())).toBe('q4-stack');
    const q4Audit = await page.evaluate(() => {
      const world = (window as any).__lab.worldRef.current;
      const bay = world.bay2;
      const waferMesh = bay.group.getObjectByName('wafer');
      return {
        view: bay.getViewState(),
        waferVisible: Boolean(waferMesh?.visible),
        layers: bay.polyCellViewer.getLayerAudit('q4_inv'),
        cells: [...bay.polyCellViewer.cells.keys()],
        q4HoverCount: world.hoverables.filter((o: any) => String(o.name || '').startsWith('q4_')).length,
      };
    });
    expect(q4Audit.view.q4Mounted).toBe(true);
    expect(q4Audit.view.scaleTransform.units).toBe('um');
    expect(q4Audit.view.scaleTransform.sceneUnitsPerUm).toBe(1);
    expect(q4Audit.waferVisible).toBe(false);
    expect(q4Audit.cells.sort()).toEqual(['q4_half_adder', 'q4_inv', 'q4_mux4', 'q4_thresh_det']);
    expect(q4Audit.layers).toHaveLength(12);
    expect(q4Audit.q4HoverCount).toBeGreaterThan(20);
    for (const metalKey of ['li1', 'met1', 'met2', 'met3']) {
      const row = q4Audit.layers.find((l: any) => l.key === metalKey);
      expect(row?.geometryTypes).toContain('ExtrudeGeometry');
      expect(row?.materialKind).toBe('beveled-metal');
    }
    for (const dielectricKey of ['nwell', 'psub', 'diffusion']) {
      const row = q4Audit.layers.find((l: any) => l.key === dielectricKey);
      expect(row?.materialKind).toBe('glossy-translucent-dielectric');
      expect(row?.transparent).toBe(true);
    }
    await capture(page, info, 'silicon-q4-cell-stack');

    // 4. Switch back and forth TWICE (wafer -> q4-stack -> wafer) and verify full camera, edit state & probe contact restoration.
    await page.getByTestId('silicon-mode-wafer').click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.bay2.getViewMode())).toBe('wafer');
    await page.getByTestId('silicon-mode-q4-stack').click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.bay2.getViewMode())).toBe('q4-stack');
    await page.getByTestId('silicon-mode-wafer').click();
    await expect.poll(() => page.evaluate(() => (window as any).__lab.worldRef.current.bay2.getViewMode())).toBe('wafer');

    const afterTwice = await page.evaluate(() => {
      const lab = (window as any).__lab;
      const world = lab.worldRef.current;
      const bay = world.bay2;
      const rig = lab.cameraRig;
      return {
        camera: {
          rx: rig.target.x, ry: rig.target.y, rz: rig.target.z,
          radius: rig.radius, azimuth: rig.azimuth, elevation: rig.elevation,
        },
        q4InBay: Boolean(bay.group.getObjectByName('sky130-poly-cell-stage')),
        q4InHover: world.hoverables.some((o: any) => String(o.name || '').startsWith('q4_')),
        components: lab.store.get().sandboxComponents.map((c: any) => c.id),
        wires: lab.store.get().wires?.length ?? 0,
        probes: bay.getProbeContactTelemetry(),
      };
    });

    expect(afterTwice.q4InBay).toBe(false);
    expect(afterTwice.q4InHover).toBe(false);
    expect(afterTwice.components).toEqual(beforeSwitch.components);
    expect(afterTwice.wires).toBe(beforeSwitch.wires);
    expect(afterTwice.camera.rx).toBeCloseTo(beforeSwitch.camera.rx, 3);
    expect(afterTwice.camera.rz).toBeCloseTo(beforeSwitch.camera.rz, 3);
    expect(afterTwice.camera.radius).toBeCloseTo(beforeSwitch.camera.radius, 3);
    expect(afterTwice.camera.azimuth).toBeCloseTo(beforeSwitch.camera.azimuth, 3);
    expect(afterTwice.camera.elevation).toBeCloseTo(beforeSwitch.camera.elevation, 3);
    const userProbeAfter = afterTwice.probes.find((p: any) => p.kind === 'user');
    expect(userProbeAfter?.contacted).toBe(true);
    expect(userProbeAfter?.springCompression).toBeGreaterThan(0.04);
    expect(userProbeAfter?.node).toBe('drain');
    expect(userProbeAfter?.voltageV).toBeGreaterThan(0);

    expect(errors).toEqual([]);
  } finally {
    await desktop?.close();
  }
});
