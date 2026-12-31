import { test, expect } from '@playwright/test';

test.describe('WP-9.2 Standalone parallel Monte Carlo yield engine', () => {
  test('runs a 1,000-trial sweep with deterministic replay, live progress, mid-run cancellation, and over-budget refusal', async ({ page }) => {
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

    // Open Silicon CAD workspace and slide open the right property inspector
    await page.getByRole('button', { name: 'Silicon CAD', exact: true }).click();
    await page.keyboard.press('Tab');
    const panel = page.getByTestId('wp92-monte-carlo-panel');
    await panel.scrollIntoViewIfNeeded();
    await expect(panel).toBeInViewport({ timeout: 20_000 });

    // 1. Run 1,000-trial sweep (seed 2026) and verify completion, histogram, and nonzero spread
    await page.getByTestId('wp92-trials-input').fill('1000');
    await page.getByTestId('wp92-seed-input').fill('2026');
    await page.getByTestId('wp92-run-btn').click();

    await expect(page.getByTestId('wp92-status')).toContainText('COMPLETE', { timeout: 30_000 });
    await expect(page.getByTestId('wp92-progress-text')).toContainText('1000 / 1000 (100%)');
    await expect(page.getByTestId('wp92-histogram')).toBeVisible();
    const survival1 = (await page.getByTestId('wp92-survival').innerText()).trim();
    const delay1 = (await page.getByTestId('wp92-delay-spread').innerText()).trim();
    const digest1 = (await page.getByTestId('wp92-digest').innerText()).trim();
    expect(digest1).toMatch(/^[a-f0-9]{64}$/);

    // Parse p05 / p50 / p95 delay spread and assert strict nonzero spread
    const m = delay1.match(/([0-9.]+)\s*\/\s*([0-9.]+)\s*\/\s*([0-9.]+)/);
    expect(m).not.toBeNull();
    expect(Number(m![3])).toBeGreaterThan(Number(m![1]));

    // 2. Deterministic replay with the same seed produces exact same survival and digest
    await page.getByTestId('wp92-run-btn').click();
    await expect(page.getByTestId('wp92-status')).toContainText('COMPLETE', { timeout: 30_000 });
    expect((await page.getByTestId('wp92-survival').innerText()).trim()).toBe(survival1);
    expect((await page.getByTestId('wp92-digest').innerText()).trim()).toBe(digest1);

    // 3. Launch a 10,000-trial sweep and cancel mid-run
    await page.getByTestId('wp92-trials-input').fill('10000');
    await page.getByTestId('wp92-run-btn').click();
    await expect(page.getByTestId('wp92-cancel-btn')).toBeEnabled({ timeout: 10_000 });
    await page.getByTestId('wp92-cancel-btn').click();
    await expect(page.getByTestId('wp92-status')).toContainText('CANCELLED', { timeout: 15_000 });
    const cancelProgress = (await page.getByTestId('wp92-progress-text').innerText()).trim();
    expect(cancelProgress).toContain('CANCELLED');
    expect(cancelProgress).not.toContain('10000 / 10000');

    // 4. Over-budget trial count refuses fail-closed
    await page.getByTestId('wp92-trials-input').fill('100000');
    await page.getByTestId('wp92-run-btn').click();
    await expect(page.getByTestId('wp92-refusal')).toBeVisible({ timeout: 10_000 });
    await expect(page.getByTestId('wp92-refusal')).toContainText('trial cap');

    expect(externalRequests).toEqual([]);
    expect(errors).toEqual([]);
  });
});
