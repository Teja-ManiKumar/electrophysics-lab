import { test, expect } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import path from 'node:path';

const SHOT_DIR = path.resolve(process.cwd(), 'test-results', 'wp104-screenshots');

test.describe('WP-10.4 Sensor-to-firmware studio, 6-workspace Graphics Quality sweep & v5.0.0 release', () => {
  test('sweeps all 6 workspaces across Ultra/High/Medium/Low presets and runs E2E Sensor->MCU->Output + Build-Success % stress sweep', async ({ page }) => {
    test.setTimeout(180_000);
    mkdirSync(SHOT_DIR, { recursive: true });

    const errors: string[] = [];
    const externalRequests: string[] = [];

    page.on('pageerror', (e) => errors.push(`pageerror: ${e.message}`));
    page.on('console', (m) => {
      if (m.type() === 'error') errors.push(`console.error: ${m.text()}`);
    });
    page.on('request', (req) => {
      const url = req.url();
      if (!url.startsWith('http://localhost:') && !url.startsWith('http://127.0.0.1:') && !url.startsWith('data:') && !url.startsWith('blob:')) {
        externalRequests.push(url);
      }
    });

    await page.goto('/', { waitUntil: 'domcontentloaded' });
    await page.locator('div[title*="ViewCube"] canvas').waitFor({ state: 'visible', timeout: 60_000 });
    await expect(page.getByText('SHA-256 10/10 ✓', { exact: true })).toBeVisible({ timeout: 60_000 });

    // 1. Sweep all 6 workspaces across Graphics Quality Presets (Ultra -> High -> Medium -> Low)
    const workspaces: Array<{ button: string; slug: string }> = [
      { button: 'Quantum Lab', slug: '01-quantum' },
      { button: 'Silicon CAD', slug: '02-silicon' },
      { button: 'Logic & Custom ICs', slug: '03-logic' },
      { button: 'SoC Architect', slug: '04-soc' },
      { button: 'Board Lab', slug: '05-board' },
      { button: 'Reference Library', slug: '06-library' },
    ];
    const presetSelect = page.getByTestId('graphics-preset-select');
    const presets: Array<'ultra' | 'high' | 'medium' | 'low'> = ['ultra', 'high', 'medium', 'low'];

    for (const ws of workspaces) {
      await page.getByRole('button', { name: ws.button, exact: true }).click({ timeout: 20_000 });
      for (const preset of presets) {
        await presetSelect.selectOption(preset);
        await expect(presetSelect).toHaveValue(preset);
      }
      await presetSelect.selectOption('high');
      await page.waitForTimeout(200);
      await page.screenshot({ path: path.join(SHOT_DIR, `wp104-${ws.slug}.png`), fullPage: false });
    }

    // 2. Run end-to-end Sensor -> MCU -> Program Logic -> Output + Build-Success % stress sweep in Board Lab
    await page.getByRole('button', { name: 'Board Lab', exact: true }).click();
    await expect(page.getByTestId('wp104-automation-panel')).toBeVisible({ timeout: 15_000 });

    await page.getByTestId('wp104-scenario-select').selectOption('ntc_fan_relay');
    await page.getByTestId('wp104-temp-input').fill('68');
    await page.getByTestId('wp104-run-automation-btn').click();

    await expect(page.getByTestId('wp104-automation-result')).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId('wp104-automation-result')).toContainText('AUTO=ntc_fan_relay:ACT=ON');
    await expect(page.getByTestId('wp104-automation-result')).toContainText('ENERGIZED');
    await expect(page.getByTestId('wp104-build-success')).toContainText('Build-Success:');
    await expect(page.getByTestId('wp104-build-success')).toContainText('n=80');

    await page.screenshot({ path: path.join(SHOT_DIR, 'wp104-07-board-automation.png'), fullPage: false });

    expect(externalRequests).toEqual([]);
    expect(errors).toEqual([]);
  });
});
