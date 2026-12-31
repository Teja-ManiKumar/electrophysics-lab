import { test, expect } from '@playwright/test';

test.describe('WP-10.2 Standalone MCU peripheral bus in Rust', () => {
  test('uploads and runs RV32IM firmware in Board Lab, verifies live serial monitor, Logic Analyzer bus traces, and 5 V -> 3.3 V over-voltage fault', async ({ page }) => {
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

    // 1. Open Board Lab and upload custom RV32IM peripheral firmware
    await page.getByRole('button', { name: 'Board Lab', exact: true }).click();
    await expect(page.getByTestId('wp102-mcu-panel')).toBeVisible({ timeout: 15_000 });

    await page.getByTestId('wp102-firmware-input').fill([
      'GPIO_DIR 0x0001',
      'GPIO_OUT 0x0001',
      'ADC_READ 0',
      'PWM_SET 0 1000 500',
      'TIMER_TRIG',
      'OW_CMD 0xBE',
      'I2C_READ 0x48 0x00',
      'SPI_XFER 0 0x9F',
      'UART_PRINT "MCU_BUS_VERIFIED"',
    ].join('\n'));
    await page.getByTestId('wp102-run-mcu-btn').click();

    // 2. Verify live serial monitor and peripheral telemetry
    await expect(page.getByTestId('wp102-serial-monitor')).toContainText('MCU_BUS_VERIFIED', { timeout: 20_000 });
    await expect(page.getByTestId('wp102-mcu-telemetry')).toContainText('PWM0=50%');
    await expect(page.getByTestId('wp102-mcu-telemetry')).toContainText('1W=0x90');
    await expect(page.getByTestId('wp102-mcu-telemetry')).toContainText('I2C=0x19');
    await expect(page.getByTestId('wp102-mcu-telemetry')).toContainText('SPI=0xa5');

    // 3. Open Logic Analyzer and verify real protocol bus traces are published
    await page.getByTestId('wp102-open-la-btn').click();
    await expect(page.getByTestId('wp16-logic-events')).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId('wp16-logic-events')).toContainText('UART_TX');

    // 4. Inject 5.0 V into 3.3 V GPIO4 and verify explicit over-voltage fault
    await page.getByTestId('wp102-gpio4-v-input').fill('5.0');
    await page.getByTestId('wp102-run-mcu-btn').click();
    await expect(page.getByTestId('wp102-ov-fault')).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId('wp102-ov-fault')).toContainText('OVER_VOLTAGE_FAULT');
    await expect(page.getByTestId('wp102-ov-fault')).toContainText('GPIO4');

    expect(externalRequests).toEqual([]);
    expect(errors).toEqual([]);
  });
});
