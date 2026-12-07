import { test, expect } from '@playwright/test';

test('v9.0.1 studios smoke: Board PCB/Arduino/SPICE, Silicon Tape-Out, Logic HDL/STA/VCD & Quantum Quench UI', async ({ page }) => {
  await page.goto('/');
  await expect(page.getByText('KERNEL: WASM')).toBeVisible({ timeout: 15000 });

  // 1. Quantum Lab quench readout updates immediately above 12 mW
  await expect(page.getByTestId('cryo-mxc-readout')).toContainText('QUENCH');

  // 2. Silicon CAD mounts SKY130A Silicon Tape-Out & wrapped Passive tol row
  await page.getByRole('button', { name: 'Silicon CAD' }).click();
  await expect(page.getByTestId('v9-silicon-tapeout-panel')).toBeVisible();
  await expect(page.getByTestId('tapeout-gds-layout-svg')).toBeVisible();
  await expect(page.getByTestId('wp91-seed-input')).toBeVisible();

  // 3. Logic & ICs mounts HDL / STA / VCD studio with live waveform SVG
  await page.getByRole('button', { name: 'Logic & ICs' }).click();
  await page.getByTestId('logic-tab-hdl').click();
  await expect(page.getByTestId('v9-logic-hdl-panel')).toBeVisible();
  await expect(page.getByTestId('logic-vcd-waveform-svg')).toBeVisible();

  // 4. Board Lab exposes 3D PCB, Real-Time Arduino IDE & SPICE Analog Lab
  await page.getByRole('button', { name: 'Board Lab' }).click();
  await page.getByTestId('wp101-view-pcb').click();
  await expect(page.getByTestId('v9-pcb-editor-panel')).toBeVisible();
  await page.getByTestId('wp101-view-breadboard').click();
  await page.getByTestId('board-tab-code').click();
  await expect(page.getByTestId('v9-arduino-ide-panel')).toBeVisible();
  await page.getByTestId('board-tab-netlist').click();
  await expect(page.getByTestId('v9-spice-analog-panel')).toBeVisible();
});