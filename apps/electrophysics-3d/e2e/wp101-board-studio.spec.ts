import { test, expect } from '@playwright/test';

test.describe('WP-10.1 Linked 3D breadboard, PCB and schematic studio', () => {
  test('places parts, wires jumpers, verifies identical netlist across 3D Breadboard / 2D Schematic / 3D PCB, probes live voltage, detects rail short, and saves/reopens .eplab', async ({ page }) => {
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

    // 1. Open the 6th toolbar workspace: Board Lab
    await page.getByRole('button', { name: 'Board Lab', exact: true }).click();
    await expect(page.getByTestId('wp101-board-studio')).toBeVisible({ timeout: 15_000 });

    // Verify live multimeter voltage from standalone Rust/WASM ep-kernel
    await expect(page.getByTestId('wp101-multimeter-readout')).toContainText('V(col_top_10)', { timeout: 15_000 });
    const initialVText = (await page.getByTestId('wp101-multimeter-readout').innerText()).trim();
    const initialMatch = initialVText.match(/=\s*([0-9.]+)\s*V/);
    expect(initialMatch).not.toBeNull();
    expect(Number(initialMatch![1])).toBeGreaterThan(0.5);

    // 2. Place a new resistor (R4) on E14 -> top- and wire a blue jumper D10 <-> D14
    await page.getByTestId('wp101-part-kind').selectOption('resistor');
    await page.getByTestId('wp101-part-ohm').fill('2200');
    await page.getByTestId('wp101-pin-a').fill('E14');
    await page.getByTestId('wp101-pin-b').fill('top-');
    await page.getByTestId('wp101-place-btn').click();

    await page.getByTestId('wp101-jump-from').fill('D10');
    await page.getByTestId('wp101-jump-to').fill('D14');
    await page.getByTestId('wp101-wire-btn').click();

    await expect(page.getByTestId('wp101-netlist-sync')).toContainText('4 parts');
    const bbSync = (await page.getByTestId('wp101-netlist-sync').innerText()).trim();
    const fpMatch = bbSync.match(/Netlist:\s*([a-f0-9]{16})/);
    expect(fpMatch).not.toBeNull();
    const fp = fpMatch![1];

    // 3. Switch to 2D Schematic and 3D PCB views and assert identical canonical netlist fingerprint
    await page.getByTestId('wp101-view-schematic').click();
    await expect(page.getByTestId('wp101-schematic-svg')).toBeVisible();
    await expect(page.getByTestId('wp101-netlist-sync')).toContainText(`Netlist: ${fp}`);

    await page.getByTestId('wp101-view-pcb').click();
    await expect(page.getByTestId('wp101-netlist-sync')).toContainText('View: PCB');
    await expect(page.getByTestId('wp101-netlist-sync')).toContainText(`Netlist: ${fp}`);

    // 4. Short power rails -> explicit POWER_RAIL_SHORT fault, then Undo clears fault cleanly
    await page.getByTestId('wp101-jump-from').fill('top+');
    await page.getByTestId('wp101-jump-to').fill('top-');
    await page.getByTestId('wp101-wire-btn').click();
    await expect(page.getByTestId('wp101-fault-banner')).toContainText('POWER_RAIL_SHORT');
    await page.getByTestId('wp101-undo-btn').click();
    await expect(page.getByTestId('wp101-fault-banner')).toHaveCount(0);

    // 5. Save and reopen sealed .eplab project via toolbar Save/Open
    const downloadPromise = page.waitForEvent('download');
    await page.getByRole('button', { name: 'Save', exact: true }).click();
    const dl = await downloadPromise;
    const savedPath = await dl.path();
    expect(savedPath).not.toBeNull();

    // Switch away to Quantum Lab, then reopen the saved .eplab and confirm Board Lab + 4 parts restore
    await page.getByRole('button', { name: 'Quantum Lab', exact: true }).click();
    const fileChooserPromise = page.waitForEvent('filechooser');
    await page.getByRole('button', { name: 'Open', exact: true }).click();
    const chooser = await fileChooserPromise;
    await chooser.setFiles(savedPath!);

    await expect(page.getByTestId('wp101-board-studio')).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId('wp101-netlist-sync')).toContainText('4 parts');
    await expect(page.getByTestId('wp101-netlist-sync')).toContainText(`Netlist: ${fp}`);

    expect(externalRequests).toEqual([]);
    expect(errors).toEqual([]);
  });
});
