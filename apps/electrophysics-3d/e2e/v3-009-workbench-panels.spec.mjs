import { test, expect } from '@playwright/test';

test.describe('TODO V3-009 — Live V2/V3 Studio Workbench Panels', () => {
  test('Logic RTL V3 panel compiles custom Verilog live and surfaces refusal on empty input', async ({ page }) => {
    await page.goto('/?workspace=logic');
    await page.waitForLoadState('networkidle');
    const rtlTab = page.getByRole('button', { name: 'RTL V3' });
    await expect(rtlTab).toBeVisible({ timeout: 15000 });
    await rtlTab.click();
    await expect(page.getByTestId('v3-rtl-compiler-panel')).toBeVisible();
    await page.getByTestId('v3-rtl-compile-btn').click();
    await expect(page.getByTestId('v3-rtl-result')).toContainText('module=custom_alu4', { timeout: 15000 });

    // Negative control: empty Verilog surfaces verbatim refusal
    await page.getByTestId('v3-rtl-verilog-editor').fill('   ');
    await page.getByTestId('v3-rtl-compile-btn').click();
    await expect(page.getByTestId('v3-rtl-refusal')).toContainText('REFUSED (rtlCompile)', { timeout: 10000 });
  });

  test('Quantum V3 Comp/QEC/FT panel runs custom OpenQASM & DEM decode live', async ({ page }) => {
    await page.goto('/?workspace=quantum');
    await page.waitForLoadState('networkidle');
    await page.getByTestId('quantum-tab-v3-stack').click();
    await expect(page.getByTestId('v3-quantum-engines-panel')).toBeVisible();
    await page.getByTestId('v3-transpile-btn').click();
    await expect(page.getByTestId('v3-quantum-circuit-result')).toContainText('custom_quantum_transpile', { timeout: 15000 });
    await page.getByTestId('v3-dem-decode-btn').click();
    await expect(page.getByTestId('v3-dem-result')).toContainText('observableMask=1', { timeout: 15000 });
  });
});