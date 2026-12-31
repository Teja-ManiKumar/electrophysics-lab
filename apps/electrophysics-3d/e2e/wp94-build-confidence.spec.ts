import { test, expect } from '@playwright/test';

test.describe('WP-9.4 Live Build-Success % and Risk Breakdown Dashboard', () => {
  test('detects failing circuit, highlights 3D component, enforces staleness on edit, improves yield on re-test, exports sealed bundle, and blocks uncalibrated %', async ({ page }) => {
    test.setTimeout(120_000);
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

    // Switch to Silicon CAD and open Build Confidence dashboard in BottomDock
    await page.getByRole('button', { name: 'Silicon CAD', exact: true }).click();
    await page.getByTestId('wp94-open-dock-btn').click();
    const panel = page.getByTestId('wp94-build-confidence-panel');
    await expect(panel).toBeVisible({ timeout: 15_000 });

    // 1. Run failing over-voltage / narrow Q4 margin campaign (default: VDD 1.92 V, +-10% ripple, NM 0.28 V)
    await page.getByTestId('wp94-run-btn').click();
    await expect(page.getByTestId('wp94-wilson-bounds')).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId('wp94-provenance')).toContainText('SIMULATED_PHYSICS_MODEL');
    await expect(page.getByTestId('wp94-hw-qual')).toContainText('UNQUALIFIED_NO_GO');

    const lowText = ((await page.getByTestId('wp94-gauge-value').textContent()) ?? '').trim();
    const lowPct = Number.parseFloat(lowText.replace('%', ''));
    expect(Number.isFinite(lowPct)).toBe(true);
    expect(lowPct).toBeLessThan(60);
    const lowBounds = (await page.getByTestId('wp94-wilson-bounds').innerText()).trim();

    // 2. Click top ranked failure row and assert 3D highlight attribution
    await expect(page.getByTestId('wp94-failure-row-0')).toBeVisible();
    await page.getByTestId('wp94-failure-row-0').click();
    await expect(page.getByTestId('wp94-highlight-banner')).toBeVisible();
    await expect(page.getByTestId('wp94-highlight-banner')).toContainText('3D Focus:');

    // 3. Edit parameters to fix the failing circuit -> stale guard MUST trigger immediately
    await page.getByTestId('wp94-vdd-input').fill('1.80');
    await expect(page.getByTestId('wp94-stale-banner')).toBeVisible();
    await expect(page.getByTestId('wp94-gauge-value')).toHaveText('STALE');
    await expect(page.getByTestId('wp94-export-bundle-btn')).toBeDisabled();

    await page.getByTestId('wp94-ripple-select').selectOption('pct_5');
    await page.getByTestId('wp94-nm-input').fill('0.16');
    await page.getByTestId('wp94-delay-input').fill('130');

    // 4. Re-test yield via standalone Rust/WASM Monte Carlo sweep and confirm higher verified Build-Success %
    await page.getByTestId('wp94-retest-btn').click();
    await expect(page.getByTestId('wp94-stale-banner')).toHaveCount(0, { timeout: 30_000 });
    await expect(page.getByTestId('wp94-wilson-bounds')).toBeVisible();
    const highText = ((await page.getByTestId('wp94-gauge-value').textContent()) ?? '').trim();
    const highPct = Number.parseFloat(highText.replace('%', ''));
    expect(Number.isFinite(highPct)).toBe(true);
    expect(highPct).toBeGreaterThan(lowPct + 30);
    expect(highPct).toBeGreaterThan(85);
    const highBounds = (await page.getByTestId('wp94-wilson-bounds').innerText()).trim();
    expect(highBounds).not.toBe(lowBounds);

    // 5. Export sealed yield evidence bundle and confirm SHA-256 round-trip verification
    await expect(page.getByTestId('wp94-export-bundle-btn')).toBeEnabled();
    await page.getByTestId('wp94-export-bundle-btn').click();
    await expect(page.getByTestId('wp94-bundle-status')).toContainText('SEALED & VERIFIED');

    // 6. Verify uncalibrated component refuses % display (shows UNKNOWN) and disables export
    await page.getByTestId('wp94-uncal-input').fill('CUSTOM_UNSEALED_FET_1');
    await page.getByTestId('wp94-retest-btn').click();
    await expect(page.getByTestId('wp94-gauge-value')).toHaveText('UNKNOWN', { timeout: 20_000 });
    await expect(page.getByTestId('wp94-export-bundle-btn')).toBeDisabled();

    // 7. Verify dock has no horizontal overflow
    const overflow = await panel.evaluate((el) => el.scrollWidth - el.clientWidth);
    expect(overflow).toBeLessThanOrEqual(2);

    expect(externalRequests).toEqual([]);
    expect(errors).toEqual([]);
  });
});
