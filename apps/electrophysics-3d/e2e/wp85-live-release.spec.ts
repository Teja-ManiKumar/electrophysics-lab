import { test, expect } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import path from 'node:path';

const SHOT_DIR = path.resolve(process.cwd(), 'test-results', 'wp85-screenshots');

test.describe('WP-8.5 Co-Inventor, 5-workspace visual sweep & admission refusals', () => {
  test('sweeps all 5 workspaces with screenshots, runs & replays 3-domain Co-Inventor, and surfaces admission refusals', async ({ page }) => {
    test.setTimeout(180_000);
    mkdirSync(SHOT_DIR, { recursive: true });

    const errors: string[] = [];
    page.on('pageerror', (e) => errors.push(`pageerror: ${e.message}`));
    page.on('console', (m) => {
      if (m.type() === 'error') errors.push(`console.error: ${m.text()}`);
    });

    await page.goto('/', { waitUntil: 'domcontentloaded' });
    await page.locator('div[title*="ViewCube"] canvas').waitFor({ state: 'visible', timeout: 60_000 });
    await expect(page.getByText('SHA-256 10/10 ✓', { exact: true })).toBeVisible({ timeout: 60_000 });

    // 1. Sweep all 5 workspaces with visible interactions and screenshots
    const workspaces: Array<{ button: string; slug: string }> = [
      { button: 'Quantum Lab', slug: '01-quantum' },
      { button: 'Silicon CAD', slug: '02-silicon' },
      { button: 'Logic & Custom ICs', slug: '03-logic' },
      { button: 'SoC Architect', slug: '04-soc' },
      { button: 'Reference Library', slug: '05-library' },
    ];

    for (const ws of workspaces) {
      await page.getByRole('button', { name: ws.button, exact: true }).click({ timeout: 20_000 });
      await page.waitForTimeout(350);
      await page.screenshot({ path: path.join(SHOT_DIR, `wp85-${ws.slug}.png`), fullPage: false });
    }

    // 2. Open AI Co-Inventor dock tab and run + replay all 3 domains via live Rust/WASM kernel
    await page.getByRole('button', { name: 'Quantum Lab', exact: true }).click();
    await page.evaluate(() => {
      const lab = (window as unknown as { __lab?: { store?: { set: (p: Record<string, unknown>) => void } } }).__lab;
      lab?.store?.set({ dockOpen: true, dockTab: 'ai' });
    });
    await expect(page.getByTestId('coinventor-studio')).toBeVisible({ timeout: 15_000 });

    const domains: Array<{ id: 'quantum' | 'silicon' | 'soc'; workspaceButton: string }> = [
      { id: 'quantum', workspaceButton: 'Quantum Lab' },
      { id: 'silicon', workspaceButton: 'Silicon CAD' },
      { id: 'soc', workspaceButton: 'SoC Architect' },
    ];

    for (const d of domains) {
      await page.getByRole('button', { name: d.workspaceButton, exact: true }).click();
      await page.getByTestId(`coinventor-domain-${d.id}`).click();
      await page.getByTestId('coinventor-seed').fill('2024');
      await page.getByTestId('coinventor-spsa').fill('10');
      await page.getByTestId('coinventor-nm').fill('20');
      await page.getByTestId('coinventor-budget').fill('180');

      await page.getByTestId('coinventor-run').click();
      await expect(page.getByTestId('coinventor-trace-svg')).toBeVisible({ timeout: 30_000 });
      await expect(page.getByTestId('coinventor-provenance-badge')).toBeVisible();

      const sha1 = (await page.getByTestId('coinventor-bundle-sha').innerText()).trim();
      expect(sha1).toMatch(/^[a-f0-9]{64}$/);

      await page.getByTestId('coinventor-replay').click();
      await expect(page.getByTestId('coinventor-replay-status')).toContainText('REPLAY VERIFIED', { timeout: 30_000 });

      const sha2 = (await page.getByTestId('coinventor-bundle-sha').innerText()).trim();
      expect(sha2).toBe(sha1);

      await page.getByTestId('coinventor-apply').click();
      await page.screenshot({ path: path.join(SHOT_DIR, `wp85-coinventor-${d.id}.png`), fullPage: false });
    }

    // 3. Verify fail-closed admission refusal (over-budget evalBudget=9999, never silently clamped)
    await page.getByTestId('coinventor-budget').fill('9999');
    await page.getByTestId('coinventor-run').click();
    await expect(page.getByTestId('coinventor-refusal')).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId('coinventor-refusal')).toContainText('budget');
    await expect(page.getByTestId('admission-banner-dock')).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId('admission-banner-dock')).toContainText('ADMISSION REFUSED');

    // 4. Zero console or uncaught page errors across the full 5-workspace + Co-Inventor sweep
    expect(errors).toEqual([]);
  });
});