import { test, expect } from '@playwright/test';

test.describe('WP-9.3 Multi-domain failure aggregator & Wilson 95% CI', () => {
  test('attributes multi-domain failures with Wilson 95% bounds, keeps hardware UNQUALIFIED_NO_GO, and returns UNKNOWN on uncalibrated parts', async ({ page }) => {
    test.setTimeout(120_000);
    const errors: string[] = [];
    page.on('pageerror', (e) => errors.push(`pageerror: ${e.message}`));
    page.on('console', (m) => {
      if (m.type() === 'error') errors.push(`console.error: ${m.text()}`);
    });

    await page.goto('/', { waitUntil: 'domcontentloaded' });
    await page.locator('div[title*="ViewCube"] canvas').waitFor({ state: 'visible', timeout: 60_000 });
    await expect(page.getByText('SHA-256 10/10 ✓', { exact: true })).toBeVisible({ timeout: 60_000 });

    await page.getByRole('button', { name: 'Silicon CAD', exact: true }).click();
    await page.keyboard.press('Tab');
    const panel = page.getByTestId('wp93-yield-breakdown');
    await panel.scrollIntoViewIfNeeded();
    await expect(panel).toBeInViewport({ timeout: 20_000 });

    // 1. Run failing stress-fault preset and verify Wilson 95% CI + ranked root causes + UNQUALIFIED_NO_GO
    await page.getByTestId('wp93-preset-overvoltage_thermal_fault').click();
    await page.getByTestId('wp93-run-btn').click();
    await expect(page.getByTestId('wp93-report-card')).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId('wp93-wilson-ci')).toContainText('Wilson 95% CI:');
    await expect(page.getByTestId('wp93-hw-qual')).toContainText('UNQUALIFIED_NO_GO');
    await expect(page.getByTestId('wp93-failure-sky130_soa_overstress')).toContainText('MN_Q4');
    await expect(page.getByTestId('wp93-failure-copper_fusing')).toContainText('RAIL_VDD');
    await expect(page.getByTestId('wp93-failure-fr4_delamination')).toContainText('PCB_FR4');
    await expect(page.getByTestId('wp93-failure-silicon_thermal_runaway')).toContainText('DIE_SI');
    await expect(page.getByTestId('wp93-failure-cryo_quench')).toContainText('CRYO_MX_15MK');

    // 2. Run uncalibrated preset and verify fail-closed UNKNOWN
    await page.getByTestId('wp93-preset-uncalibrated_part').click();
    await page.getByTestId('wp93-run-btn').click();
    await expect(page.getByTestId('wp93-yield-status')).toContainText('UNKNOWN', { timeout: 20_000 });
    await expect(page.getByTestId('wp93-unknown-reason')).toContainText('INSUFFICIENT_MODEL_DATA');
    await expect(page.getByTestId('wp93-hw-qual')).toContainText('UNQUALIFIED_NO_GO');

    expect(errors).toEqual([]);
  });
});
