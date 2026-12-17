import { test, expect } from '@playwright/test';

test.use({
  launchOptions: { args: ['--enable-unsafe-swiftshader', '--use-angle=swiftshader'] },
});

test('Wave 10F E2E: Wave 4-10 studios, lazy-loaded chunks & direct-manipulation canvas editing', async ({ page }) => {
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(`pageerror: ${String(err)}`));
  page.on('console', (msg) => {
    if (msg.type() === 'error') errors.push(`console.error: ${msg.text()}`);
  });

  await page.goto('/');
  await expect(page.locator('div[title*="ViewCube"] canvas')).toBeVisible({ timeout: 60_000 });
  await expect(page.getByTestId('kernel-status-badge')).toContainText('KERNEL: WASM', { timeout: 30_000 });

  // 1. Wave 9 Quantum Studio (QASM + Hamiltonian tabs)
  await expect(page.getByTestId('quantum-studio')).toBeVisible({ timeout: 15_000 });
  await page.getByTestId('quantum-tab-hamiltonian').click();
  await expect(page.getByTestId('quantum-studio')).toBeVisible();

  // 2. Wave 8 SoC Studio: Custom ISA direct-manipulation die floorplan + Freeform SKY130A Layout
  await page.getByRole('button', { name: 'SoC', exact: true }).click();
  await expect(page.getByTestId('chip-studio-panel')).toBeVisible({ timeout: 15_000 });
  await page.getByTestId('chip-tab-custom-isa').click();
  await expect(page.getByTestId('wave8-custom-isa-panel')).toBeVisible();
  const fpSvg = page.getByTestId('wave10f-floorplan-svg');
  await expect(fpSvg).toBeVisible();
  const firstBlock = fpSvg.locator('g[data-testid^="wave10f-floorplan-block-"]').first();
  const blkBox = await firstBlock.boundingBox();
  if (blkBox) {
    await page.mouse.move(blkBox.x + blkBox.width / 2, blkBox.y + blkBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(blkBox.x + blkBox.width / 2 + 12, blkBox.y + blkBox.height / 2 + 8);
    await page.mouse.up();
  }
  await page.getByTestId('wave8-run-custom-arch').click();
  await expect(page.getByTestId('wave8-custom-isa-panel')).toContainText('Retired:', { timeout: 15_000 });

  await page.getByTestId('chip-tab-freeform-layout').click();
  await expect(page.getByTestId('wave8-freeform-layout-panel')).toBeVisible();
  await page.getByTestId('wave8-run-freeform-layout').click();
  const layoutSvg = page.getByTestId('wave10f-layout-svg');
  await expect(layoutSvg).toBeVisible({ timeout: 15_000 });
  await layoutSvg.locator('rect').first().click();

  // 3. Wave 5 Logic & ICs Studio (lazy-loaded chunk)
  await page.getByRole('button', { name: 'Logic & ICs', exact: true }).click();
  await expect(page.getByTestId('logic-studio-panel')).toBeVisible({ timeout: 15_000 });

  // 4. Wave 4 & 10D Board Lab: Direct-manipulation Schematic Capture & 2D PCB Editor
  await page.getByRole('button', { name: 'Board Lab', exact: true }).click();
  await expect(page.getByTestId('wp101-board-studio')).toBeVisible({ timeout: 15_000 });
  await page.getByTestId('wp101-view-schematic').click();
  await expect(page.getByTestId('v10-schematic-capture')).toBeVisible({ timeout: 15_000 });
  await expect(page.getByTestId('wp101-schematic-svg')).toBeVisible();
  await page.getByTestId('schematic-tool-wire').click();
  await page.getByTestId('schematic-tool-select').click();

  await page.getByTestId('wp101-view-pcb').click();
  await expect(page.getByTestId('v9-pcb-studio-panel')).toBeVisible({ timeout: 15_000 });
  await expect(page.getByTestId('v9-pcb-2d-canvas')).toBeVisible();
  await page.getByTestId('pcb-tool-route').click();
  await page.getByTestId('pcb-tool-select').click();

  expect(errors, `Unexpected browser errors:\n${errors.join('\n')}`).toEqual([]);
});