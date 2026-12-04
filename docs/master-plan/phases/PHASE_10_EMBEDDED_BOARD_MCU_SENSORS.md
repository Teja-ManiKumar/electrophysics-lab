# PHASE 10 — Standalone 3D Board, MCU and 38-Sensor Lab

Start after Phase 08 (`WP-8.2`, `WP-8.5`) and finish release packaging
after Phase 09 (`WP-9.4`). Every package obeys [Law 7](../01_BUILDER_RULES.md#law-7--end-to-end-desktop-visibility)
and [Law 8](../01_BUILDER_RULES.md#law-8--standalone-runtime-and-open-invention-freedom):
users get full open-sandbox freedom to wire breadboards, PCBs, custom
microcontrollers and all 38 real-world sensor/actuator modules completely
offline inside our standalone Rust kernel.

## WP-10.1 — Linked 3D breadboard, PCB and schematic studio

**Objective**

Add the 6th toolbar workspace (`board` — Embedded & Board Lab) providing
synchronized 3D Breadboard, 2D Schematic and 3D PCB views where users can
freely place, rotate, wire, probe and inspect custom electronic boards.

**Exact files**

`apps/electrophysics-3d/src/bays/bayBoard.ts`,
`apps/electrophysics-3d/src/bays/board/breadboardGeometry.ts`,
`apps/electrophysics-3d/src/bays/board/schematicSync.ts`,
`apps/electrophysics-3d/src/ui/board/BoardStudio.tsx`,
`apps/electrophysics-3d/src/App.tsx`,
`apps/electrophysics-3d/src/world.ts`,
`apps/electrophysics-3d/src/state/store.ts`,
`apps/electrophysics-3d/src/state/project.ts`,
`docs/master-plan/schemas/eplab-project.schema.json`,
`tests/wp101-board-studio.test.mjs`,
`apps/electrophysics-3d/e2e/wp101-board-studio.spec.ts`.

**Interface contracts**

All three views (3D Breadboard, Schematic, 3D PCB) read and mutate one
canonical netlist synced with WP-1.4 command undo/redo and WP-1.3 sealed
`.eplab` persistence. Procedural PBR geometry obeys Law 3 (zero binary
meshes) and WP-7.2 Graphics Quality Presets.

- [x] Build parametric 3D breadboard (internal tie-strip connectivity),
  2-layer PCB view and linked 2D schematic view over one shared netlist.
- [x] Support free component placement, color-coded jumper routing, live
  node voltage/current probing, and virtual multimeter/oscilloscope hooks.
- [x] Migrate `.eplab` schema cleanly while preserving backward-compatible
  sealed verification of existing v4/v5 projects.

**Failure modes**

Refuse netlist divergence between Breadboard, Schematic and PCB views,
shorted power rails without explicit fault reporting, or lost undo history.

**Hard acceptance gates**

Playwright places parts on the 3D breadboard, wires a divider/LED circuit,
switches to Schematic and PCB views confirming identical connectivity, runs
live voltage/current probing, saves and reopens the `.eplab` file, and
passes native WebView2 smoke.

## WP-10.2 — Standalone MCU peripheral bus in Rust

**Objective**

Extend `ep-chip` with a deterministic, standalone microcontroller peripheral
bus (GPIO with mechanical contact bounce, multi-channel ADC, PWM, pulse
timers, 1-Wire, I2C, SPI, UART) coupled directly to `ep-circuit` analog
nodes and `ep-logic` digital pins—requiring zero external MCU emulators.

**Exact files**

`crates/ep-kernel/ep-chip/src/peripherals.rs`,
`crates/ep-kernel/ep-chip/src/lib.rs`,
`crates/ep-kernel/ep-chip/tests/peripherals_oracle.rs`,
`crates/ep-kernel/src/live.rs`,
`tests/wp102-mcu-peripherals.test.mjs`,
`apps/electrophysics-3d/e2e/wp102-mcu-peripherals.spec.ts`.

**Interface contracts**

Expose memory-mapped peripheral registers to our RV32IM / custom-ISA CPU
cores with cycle-accurate timing, electrical pin voltage-level checking
(3.3 V vs 5 V over-voltage fault detection), and live serial monitor output.

- [ ] Implement GPIO (input/output/pull-up/debounce), 12-bit ADC coupled to
  `ep-circuit` node voltages, hardware PWM, and microsecond echo timers.
- [ ] Implement deterministic 1-Wire, I2C, SPI and UART transaction engines
  with serial console capture and protocol logic-analyzer event emission.
- [ ] Flag unsafe electrical hookups (e.g., 5 V sensor echo wired directly
  into a 3.3 V GPIO without a divider/level-shifter).

**Failure modes**

Refuse unmapped bus transactions, non-deterministic timing, silent
over-voltage clamping, or external binary dependencies.

**Hard acceptance gates**

Rust oracles verify exact ADC conversion, PWM duty cycle, 1-Wire/I2C/SPI/
UART framing and 5 V→3.3 V over-voltage warnings. Playwright uploads and
runs firmware in the Board studio, verifies live serial monitor and Logic
Analyzer bus traces, and passes native WebView2 smoke.

## WP-10.3 — Sealed 38-module sensor and actuator library

**Objective**

Ship a SHA-256-sealed offline catalog and physics/protocol models for all
38 common embedded sensors, inputs, outputs and communication modules with
interactive environment controls so users can invent complete embedded and
IoT hardware systems.

**Exact files**

`data/reference-library/09_embedded_sensors_actuators.json`,
`data/reference-library/MANIFEST.json`,
`crates/ep-kernel/ep-chip/src/sensors.rs`,
`crates/ep-kernel/ep-chip/tests/sensors_oracle.rs`,
`apps/electrophysics-3d/src/bays/board/sensorGeometry.ts`,
`apps/electrophysics-3d/src/ui/board/EnvironmentControls.tsx`,
`tests/wp103-sensors-library.test.mjs`,
`apps/electrophysics-3d/e2e/wp103-sensors.spec.ts`.

**Interface contracts**

Every one of the 38 modules defines its exact pinout, electrical interface
(analog, digital, 1-Wire, I2C, SPI, UART, or relay/actuator load), transfer
function, operating limits and provenance citation inside the sealed vault.

- [ ] Implement **Analog & Environmental modules**: Joystick (2-axis pot +
  switch), NTC Thermistor (Steinhart-Hart), LDR Light Sensor, MQ-2 Gas/Smoke,
  Flame Sensor, Linear Hall Effect, High-Sensitivity Sound, Heartbeat/Pulse,
  Soil Moisture, Rain Sensor, HX711 Load Cell (Wheatstone bridge + 24-bit
  ADC), Flex Sensor.
- [ ] Implement **Digital, Timing & Motion modules**: Push Button (with
  debounce), HC-SR04 Ultrasonic Distance (trig/echo timing), IR Receiver,
  IR Transmitter, Laser Transmitter, Optical Light Barrier, Obstacle
  Avoidance, Line Tracking, Reed Switch, PIR Motion, Digital Hall Effect,
  Vibration Sensor, Tilt Switch, Rotary Encoder (quadrature A/B + push),
  Capacitive Touch, Knock Sensor, Microwave Radar (RCWL-0516).
- [ ] Implement **Bus & Output modules**: DS18B20 (1-Wire temp), DHT11
  (temp/humidity), TCS3200/I2C Color Sensor, RC522 RFID (SPI), Fingerprint
  Sensor (UART), Active Buzzer, Passive Buzzer (frequency tone), RGB LED
  (3-channel PWM), Relay Module (coil + COM/NO/NC isolation safety check).
- [ ] Mount interactive 3D environment controls (ambient temperature, light
  lux, obstacle distance, magnet proximity, gas ppm, force, sound, motion)
  driving live sensor physics.

**Failure modes**

Reject unsealed sensor parameters, non-physical transfer functions, missing
mains-isolation warnings on relay load circuits, or fake UI readouts
disconnected from the kernel.

**Hard acceptance gates**

Rust oracles verify transfer functions and pin protocols for all 38 modules.
Playwright wires representative analog (NTC/LDR), timing (HC-SR04/encoder),
bus (DS18B20/RFID) and output (RGB LED/relay) circuits, manipulates live
environment sliders, verifies live firmware/output response, and passes
native WebView2 smoke.

## WP-10.4 — Sensor-to-firmware studio and v5.0.0 release

**Objective**

Complete end-to-end `Sensor → MCU → Program Logic → Output` validation
coupled with Phase 09 Build-Success % sweeps, sweep all 6 workspaces across
Graphics Quality Presets, and ship the standalone reproducible **v5.0.0**
Windows installer.

**Exact files**

`apps/electrophysics-3d/package.json`,
`apps/electrophysics-3d/src-tauri/Cargo.toml`,
`apps/electrophysics-3d/src-tauri/tauri.conf.json`,
`scripts/v4-release/build-desktop-release.ps1`,
`scripts/v4-release/verify-desktop-release.mjs`,
`docs/planning/DESKTOP_BUILD.md`,
`tests/wp104-v5-release.test.mjs`,
`apps/electrophysics-3d/e2e/wp104-v5-release.spec.ts`.

**Interface contracts**

Preserve the reproducible Phase 39 source ZIP build, SHA-256 artifact
receipt, Law 8 zero-external-runtime guarantee, and all Phase 0 physical
honesty boundaries across all six workspaces.

- [ ] Run end-to-end `Sensor → MCU → Program Logic → Output` automation
  scenarios with live Build-Success % stress sweeps across supply/temp drift.
- [ ] Sweep all 6 workspaces (`quantum`, `silicon`, `logic`, `soc`,
  `board`, `library`) across Graphics Quality Presets (`Ultra` through
  `Low`), verifying >=55 median FPS and <=2 GB peak RAM on the reference
  iGPU plus smooth Low-tier fallback.
- [ ] Build standalone Windows version `5.0.0` twice from the exact Phase
  39 source ZIP, verify SHA-256 receipt and native WebView2 boot with zero
  external tools on PATH, and stage verified artifacts to `C:/ep-release/`.

**Failure modes**

Block release on any runtime external-engine dependency, FPS/RAM budget
regression, broken workspace smoke, unexplained rebuild divergence, or
weakened Level-1/Level-2 physical honesty gate.

**Hard acceptance gates**

Playwright and native WebView2 smoke pass across all 6 workspaces with zero
console/page errors, verified standalone offline execution, verified
Build-Success % evidence, and full Rust + `npm test` + Phase 30/39 green
audits.
