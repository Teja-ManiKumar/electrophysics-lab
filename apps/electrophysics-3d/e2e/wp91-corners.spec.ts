import { test, expect } from '@playwright/test';

test.describe('WP-9.1 Multi-corner (TT/SS/FF, -40..125 C) & tolerance vault in Silicon CAD', () => {
  test('switches corners and temperatures live, enforces FF > TT > SS and cold > hot drift, and refuses out-of-envelope/ASAP7 fail-closed', async ({ page }) => {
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

    // Open Silicon CAD workspace and slide open the right property inspector (Tab hotkey)
    await page.getByRole('button', { name: 'Silicon CAD', exact: true }).click();
    await page.keyboard.press('Tab');
    await expect(page.getByTestId('wp91-corner-vault')).toBeInViewport({ timeout: 20_000 });
    await expect(page.getByTestId('wp91-readout')).toBeVisible({ timeout: 20_000 });
    await expect(page.getByTestId('wp91-provenance-badge')).toContainText('SIMULATED_PHYSICS_MODEL');
    await expect(page.getByTestId('wp91-citation')).toContainText('SKY130A');

    const readIdUa = async (): Promise<number> => {
      const txt = (await page.getByTestId('wp91-id-ua').innerText()).trim();
      const val = Number.parseFloat(txt);
      expect(Number.isFinite(val)).toBe(true);
      return val;
    };

    // 1. Verify TT -> SS -> FF live monotonicity at 30 C
    await page.getByTestId('wp91-temp-preset-30').click();
    await page.getByTestId('wp91-corner-TT').click();
    await expect(page.getByTestId('wp91-active-corner')).toHaveText('TT');
    await expect(page.getByTestId('wp91-active-temp')).toHaveText('30.0 °C');
    const idTt = await readIdUa();

    await page.getByTestId('wp91-corner-SS').click();
    await expect(page.getByTestId('wp91-active-corner')).toHaveText('SS');
    const idSs = await readIdUa();

    await page.getByTestId('wp91-corner-FF').click();
    await expect(page.getByTestId('wp91-active-corner')).toHaveText('FF');
    const idFf = await readIdUa();

    expect(idFf).toBeGreaterThan(idTt);
    expect(idTt).toBeGreaterThan(idSs);
    expect(idSs).toBeGreaterThan(0);

    // 2. Verify strong-inversion temperature drift (-40 C > 30 C > 125 C) at TT
    await page.getByTestId('wp91-corner-TT').click();
    await expect(page.getByTestId('wp91-active-corner')).toHaveText('TT');

    await page.getByTestId('wp91-temp-preset--40').click();
    await expect(page.getByTestId('wp91-active-temp')).toHaveText('-40.0 °C');
    const idCold = await readIdUa();

    await page.getByTestId('wp91-temp-preset-125').click();
    await expect(page.getByTestId('wp91-active-temp')).toHaveText('125.0 °C');
    const idHot = await readIdUa();

    expect(idCold).toBeGreaterThan(idTt);
    expect(idTt).toBeGreaterThan(idHot);

    // 3. Verify deterministic seeded perturbation repeatability
    await page.getByTestId('wp91-temp-preset-30').click();
    await expect(page.getByTestId('wp91-active-temp')).toHaveText('30.0 °C');
    await page.getByTestId('wp91-seed-input').fill('2026');
    await expect(page.getByTestId('wp91-seed-readout')).toContainText('seed 2026');
    const seeded1 = await readIdUa();
    await page.getByTestId('wp91-seed-input').fill('2027');
    await expect(page.getByTestId('wp91-seed-readout')).toContainText('seed 2027');
    await page.getByTestId('wp91-seed-input').fill('2026');
    await expect(page.getByTestId('wp91-seed-readout')).toContainText('seed 2026');
    const seeded2 = await readIdUa();
    expect(seeded2).toBe(seeded1);

    // 4. Verify fail-closed out-of-envelope temperature refusal (150 C > 125 C)
    await page.getByTestId('wp91-temp-input').fill('150');
    await expect(page.getByTestId('wp91-refusal')).toBeVisible({ timeout: 10_000 });
    await expect(page.getByTestId('wp91-refusal')).toContainText('INSUFFICIENT_MODEL_DATA');

    // 5. Verify fail-closed uncharacterized ASAP7 refusal
    await page.getByTestId('wp91-temp-input').fill('30');
    await expect(page.getByTestId('wp91-readout')).toBeVisible({ timeout: 10_000 });
    await page.getByTestId('wp91-device-select').selectOption('asap7_nfet');
    await expect(page.getByTestId('wp91-refusal')).toBeVisible({ timeout: 10_000 });
    await expect(page.getByTestId('wp91-refusal')).toContainText('ASAP7');
    await expect(page.getByTestId('wp91-refusal')).toContainText('INSUFFICIENT_MODEL_DATA');

    // Zero external calls and zero console/page errors
    expect(externalRequests).toEqual([]);
    expect(errors).toEqual([]);
  });
});
