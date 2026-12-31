import { expect, test } from '@playwright/test';

test('Track 12 Quantum Lab: Full-Stack QPU 6-level CZ, I/Q readout, DEM QEC & cryostat bridge', async ({ page }) => {
  test.setTimeout(120_000);
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));
  page.on('console', (msg) => {
    if (msg.type() === 'error' && !/favicon/i.test(msg.text())) errors.push(msg.text());
  });

  await page.goto('/');
  await expect(page.getByText('SHA-256 10/10 ✓', { exact: true })).toBeVisible({ timeout: 30_000 });
  await expect(page.getByTestId('kernel-status-badge')).toContainText('KERNEL: WASM', { timeout: 30_000 });

  await page.getByRole('button', { name: 'Quantum', exact: true }).click();
  const isOpen = await page.evaluate(() => Boolean((window as unknown as { __lab?: { store?: { get?: () => { inspectorOpen?: boolean } } } }).__lab?.store?.get?.().inspectorOpen));
  if (!isOpen) {
    await page.keyboard.press('Tab');
  }
  await expect(page.getByTestId('quantum-studio')).toBeVisible({ timeout: 15_000 });

  // Open Full-Stack QPU tab and run calibration + DEM + cryostat bridge
  await page.getByTestId('quantum-tab-fullstack').click();
  await expect(page.getByTestId('quantum-panel-fullstack')).toBeVisible();
  await page.getByTestId('fullstack-run-btn').click();
  await expect(page.getByTestId('fullstack-result')).toContainText('6-Lvl CZ:', { timeout: 30_000 });
  await expect(page.getByTestId('fullstack-result')).toContainText('Readout I/Q:', { timeout: 10_000 });
  await expect(page.getByTestId('fullstack-result')).toContainText('FEASIBLE', { timeout: 10_000 });

  expect(errors).toEqual([]);
});