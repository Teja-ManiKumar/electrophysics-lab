import * as THREE from 'three';
import { MAT } from '../materials.js';

export interface ActiveSensorVisual {
  id: string;
  category: string;
  interface: string;
  pins: string[];
  digitalHigh: boolean | null;
  analogV: number | null;
  rgbPwm?: [number, number, number];
  actuatorOn?: boolean;
  hasWarning?: boolean;
}

/**
 * Parametric 3D sensor/actuator breakout module mounted alongside the breadboard/PCB.
 * Obeys Law 3 (zero external binary meshes) and reflects live kernel output state.
 */
export function buildSensorModuleMesh(sensor: ActiveSensorVisual): THREE.Group {
  const g = new THREE.Group();
  g.name = `board-sensor-${sensor.id}`;

  // Carrier PCB breakout color by category
  const pcbColor =
    sensor.id === 'rc522_rfid' || sensor.id === 'hcsr04_ultrasonic' || sensor.id === 'relay_module'
      ? 0x1d4ed8
      : sensor.category === 'analog_environmental'
        ? 0x0f766e
        : sensor.category === 'bus_output'
          ? 0x4338ca
          : 0x1e293b;

  const pcbMat = new THREE.MeshStandardMaterial({
    color: pcbColor,
    roughness: 0.45,
    metalness: 0.15,
  });

  const width = Math.max(1.2, Math.min(2.1, 0.32 * sensor.pins.length));
  const board = new THREE.Mesh(new THREE.BoxGeometry(width, 0.08, 1.15), pcbMat);
  board.position.set(0, 1.12, -2.85);
  board.castShadow = true;
  board.receiveShadow = true;
  g.add(board);

  // Header pins along front edge facing breadboard
  const pinSpacing = width / (sensor.pins.length + 1);
  for (let i = 0; i < sensor.pins.length; i++) {
    const x = -width / 2 + (i + 1) * pinSpacing;
    const pin = new THREE.Mesh(new THREE.CylinderGeometry(0.024, 0.024, 0.28, 8), MAT.enigGold);
    pin.position.set(x, 1.04, -2.35);
    g.add(pin);
  }

  // Status / warning LED indicator
  const statusHex = sensor.hasWarning
    ? 0xef4444
    : sensor.digitalHigh || sensor.actuatorOn
      ? 0x22c55e
      : 0x38bdf8;
  const statusLed = new THREE.Mesh(
    new THREE.SphereGeometry(0.065, 12, 10),
    new THREE.MeshStandardMaterial({
      color: statusHex,
      emissive: statusHex,
      emissiveIntensity: sensor.hasWarning ? 2.8 : sensor.digitalHigh || sensor.actuatorOn ? 2.0 : 0.4,
      roughness: 0.2,
    }),
  );
  statusLed.position.set(width / 2 - 0.16, 1.2, -3.22);
  g.add(statusLed);

  // Signature parametric transducer geometry per module family
  if (sensor.id === 'hcsr04_ultrasonic') {
    for (const dx of [-0.42, 0.42]) {
      const barrel = new THREE.Mesh(new THREE.CylinderGeometry(0.28, 0.28, 0.34, 20), MAT.matteSteel);
      barrel.rotation.x = Math.PI / 2;
      barrel.position.set(dx, 1.44, -2.72);
      g.add(barrel);
      const meshCap = new THREE.Mesh(
        new THREE.CylinderGeometry(0.22, 0.22, 0.36, 16),
        new THREE.MeshStandardMaterial({ color: 0x334155, roughness: 0.7, metalness: 0.6 }),
      );
      meshCap.rotation.x = Math.PI / 2;
      meshCap.position.set(dx, 1.44, -2.71);
      g.add(meshCap);
    }
  } else if (sensor.id === 'relay_module') {
    const cube = new THREE.Mesh(
      new THREE.BoxGeometry(0.78, 0.56, 0.58),
      new THREE.MeshStandardMaterial({ color: 0x2563eb, roughness: 0.35 }),
    );
    cube.position.set(-0.22, 1.44, -2.88);
    g.add(cube);
    // 3-way screw terminal block (COM/NO/NC)
    const term = new THREE.Mesh(
      new THREE.BoxGeometry(0.55, 0.32, 0.34),
      new THREE.MeshStandardMaterial({ color: 0x15803d, roughness: 0.5 }),
    );
    term.position.set(0.46, 1.32, -2.88);
    g.add(term);
  } else if (sensor.id === 'rgb_led_pwm') {
    const [r, gr, b] = sensor.rgbPwm ?? [0.8, 0.3, 0.1];
    const rgbCol = new THREE.Color(r, gr, b);
    const dome = new THREE.Mesh(
      new THREE.SphereGeometry(0.24, 18, 14),
      new THREE.MeshStandardMaterial({
        color: rgbCol,
        emissive: rgbCol,
        emissiveIntensity: 2.2,
        roughness: 0.15,
      }),
    );
    dome.position.set(0, 1.38, -2.85);
    g.add(dome);
  } else if (sensor.id === 'rc522_rfid') {
    const coil = new THREE.Mesh(
      new THREE.TorusGeometry(0.36, 0.035, 8, 24),
      MAT.copper,
    );
    coil.rotation.x = Math.PI / 2;
    coil.position.set(0, 1.19, -2.85);
    g.add(coil);
  } else if (sensor.id === 'rotary_encoder' || sensor.id === 'joystick_2axis') {
    const base = new THREE.Mesh(new THREE.BoxGeometry(0.46, 0.24, 0.46), MAT.matteSteel);
    base.position.set(0, 1.28, -2.85);
    g.add(base);
    const shaft = new THREE.Mesh(new THREE.CylinderGeometry(0.11, 0.11, 0.44, 16), MAT.matteSteel);
    shaft.position.set(0, 1.56, -2.85);
    g.add(shaft);
  } else if (sensor.id === 'ds18b20_temp' || sensor.id === 'ntc_thermistor') {
    const pkg = new THREE.Mesh(
      new THREE.CylinderGeometry(0.14, 0.14, 0.26, 12, 1, false, 0, Math.PI * 1.4),
      MAT.pcbBlack,
    );
    pkg.position.set(0, 1.34, -2.85);
    g.add(pkg);
  } else if (sensor.id === 'ldr_light') {
    const disc = new THREE.Mesh(
      new THREE.CylinderGeometry(0.22, 0.22, 0.08, 18),
      new THREE.MeshStandardMaterial({ color: 0xb45309, roughness: 0.4 }),
    );
    disc.position.set(0, 1.28, -2.85);
    g.add(disc);
  } else {
    // Generic IC/transducer package
    const pkg = new THREE.Mesh(new THREE.BoxGeometry(0.54, 0.22, 0.44), MAT.pcbBlack);
    pkg.position.set(0, 1.27, -2.85);
    g.add(pkg);
  }

  return g;
}
