import { test, expect } from '@playwright/test';

test.describe('WP-10.3 Sealed 38-module sensor and actuator library', () => {
  test('exercises analog (NTC/LDR), timing (HC-SR04/encoder), bus (DS18B20/RFID), and output (RGB/relay) modules with live sliders, MCU coupling, and mains-isolation safety warning', async ({ page }) => {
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

    // Open Board Lab and confirm all 38 sealed modules are loaded
    await page.getByRole('button', { name: 'Board Lab', exact: true }).click();
    await expect(page.getByTestId('wp103-sensor-env-panel')).toBeVisible({ timeout: 15_000 });
    const optCount = await page.getByTestId('wp103-sensor-select').locator('option').count();
    expect(optCount).toBe(38);

    // 1. Analog: NTC Thermistor responds to ambient temperature slider
    await page.getByTestId('wp103-sensor-select').selectOption('ntc_thermistor');
    await expect(page.getByTestId('wp103-sensor-readout')).toContainText('T=25.0C');
    await page.getByTestId('wp103-slider-temp').fill('65');
    await expect(page.getByTestId('wp103-sensor-readout')).toContainText('T=65.0C');

    // 2. Analog: LDR Light Sensor responds to lux slider
    await page.getByTestId('wp103-sensor-select').selectOption('ldr_light');
    await page.getByTestId('wp103-slider-lux').fill('1000');
    await expect(page.getByTestId('wp103-sensor-readout')).toContainText('1000 lux');

    // 3. Timing: HC-SR04 Ultrasonic responds to distance slider & couples to MCU firmware
    await page.getByTestId('wp103-sensor-select').selectOption('hcsr04_ultrasonic');
    await page.getByTestId('wp103-slider-dist').fill('100');
    await expect(page.getByTestId('wp103-sensor-readout')).toContainText('d=100.0cm');
    await page.getByTestId('wp103-couple-mcu-btn').click();
    await expect(page.getByTestId('wp102-serial-monitor')).toContainText('SENSOR=hcsr04_ultrasonic', { timeout: 15_000 });

    // 4. Timing: Rotary Encoder quadrature phase changes with step slider
    await page.getByTestId('wp103-sensor-select').selectOption('rotary_encoder');
    await page.getByTestId('wp103-slider-encoder').fill('2');
    await expect(page.getByTestId('wp103-sensor-readout')).toContainText('A=1 B=1');

    // 5. Bus: DS18B20 (1-Wire) & RC522 RFID (SPI)
    await page.getByTestId('wp103-sensor-select').selectOption('ds18b20_temp');
    await expect(page.getByTestId('wp103-sensor-readout')).toContainText('1-Wire T=65.00C');
    await page.getByTestId('wp103-sensor-select').selectOption('rc522_rfid');
    await expect(page.getByTestId('wp103-sensor-readout')).toContainText('SPI UID=DE:AD:BE:EF');

    // 6. Output: RGB LED & Relay Module with explicit MAINS_ISOLATION_WARNING at 230 V unisolated
    await page.getByTestId('wp103-sensor-select').selectOption('rgb_led_pwm');
    await expect(page.getByTestId('wp103-sensor-readout')).toContainText('RGB PWM R=80%');
    await page.getByTestId('wp103-sensor-select').selectOption('relay_module');
    await page.getByTestId('wp103-actuator-toggle').check();
    await page.getByTestId('wp103-relay-v-input').fill('230');
    await page.getByTestId('wp103-relay-iso-toggle').uncheck();
    await expect(page.getByTestId('wp103-safety-warning')).toContainText('MAINS_ISOLATION_WARNING');

    expect(externalRequests).toEqual([]);
    expect(errors).toEqual([]);
  });
});
