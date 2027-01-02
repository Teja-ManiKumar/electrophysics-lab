import { createPortal } from 'react-dom';
import React, { useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { store, flashToast } from '../../state/store.js';
import { publishLiveTelemetry } from '../../engine/liveTelemetry.js';
import { boardToolBridge, type BoardInteractionState } from '../../bays/board/boardToolBridge.js';
import { kernelClient } from '../../desktop/kernelClient.js';
import type { McuRunReportData, SensorEvalResultData, YieldReportData } from '../../desktop/contracts.js';
import { EnvironmentControls, type EnvStimulusState } from './EnvironmentControls.js';
import { BoardComponentGallery, type BoardPartKind } from './BoardComponentGallery.js';
import { BoardArduinoPanel } from './BoardArduinoPanel.js';
import { PcbEditorPanel } from './PcbEditorPanel.js';
import { SchematicCapturePanel } from './SchematicCapturePanel.js';
import { SpiceAnalogPanel } from './SpiceAnalogPanel.js';
import { MixedSignalCosimPanel } from './MixedSignalCosimPanel.js';
import { Wave6McuInstrumentsPanel } from './Wave6McuInstrumentsPanel.js';
import { HierarchicalPcbSystemPanel } from './HierarchicalPcbSystemPanel.js';
import { V3PcbEnginesPanel } from './V3PcbEnginesPanel.js';
import { PhysicsTransparencyCard } from '../cad/PhysicsTransparencyCard.js';
import { getPhysicsTransparencySpec } from '../cad/physicsTransparencyModel.mjs';
import {
  attachLogicStream,
  publishLogicEvents,
  readLogicEvents,
} from '../cad/logicStream.mjs';
import {
  JUMPER_COLORS,
  buildCanonicalBoardNetlist,
  commitBoardEdit,
  deriveBranchTelemetry,
  redoBoardEdit,
  tieStripForHole,
  undoBoardEdit,
} from '../../bays/board/schematicSync.js';

const getStore = () => store.get();
const subscribeStore = (fn: () => void) => store.subscribe(fn);

interface Props {
  onClose: () => void;
}

export function BoardStudio({ onClose }: Props): React.ReactElement {
  const state = useSyncExternalStore(subscribeStore, getStore);
  const board = state.board;

  const [boardTab, setBoardTab] = useState<'parts' | 'code' | 'cosim' | 'sensors' | 'netlist' | 'system'>('parts');
  const [selectedCompId, setSelectedCompId] = useState<string | null>(null);
  const [partKind, setPartKind] = useState<BoardPartKind>('resistor');
  const [partOhm, setPartOhm] = useState<string>('2200');
  const [pinA, setPinA] = useState<string>('E14');
  const [pinB, setPinB] = useState<string>('top-');
  const [jumpFrom, setJumpFrom] = useState<string>('D10');
  const [jumpTo, setJumpTo] = useState<string>('D14');
  const [jumpColor, setJumpColor] = useState<string>(JUMPER_COLORS[3].hex);
  const [nodeVoltages, setNodeVoltages] = useState<Record<string, number>>({ gnd: 0, vdd: board.supplyV });
  const [backend, setBackend] = useState<string>('wasm');
  const [solveError, setSolveError] = useState<string | null>(null);
  const [firmware, setFirmware] = useState<string>(
    [
      'GPIO_DIR 0x0001',
      'GPIO_OUT 0x0001',
      'ADC_READ 0',
      'PWM_SET 0 1000 500',
      'TIMER_TRIG',
      'OW_CMD 0xBE',
      'I2C_READ 0x48 0x00',
      'SPI_XFER 0 0x9F',
      'UART_PRINT "EP_MCU_READY"',
    ].join('\n'),
  );
  const [gpio4Voltage, setGpio4Voltage] = useState<string>('3.3');
  const [mcuRunning, setMcuRunning] = useState<boolean>(false);
  const [mcuReport, setMcuReport] = useState<McuRunReportData | null>(null);
  const [mcuError, setMcuError] = useState<string | null>(null);
  const [mcuTraceCount, setMcuTraceCount] = useState<number>(0);
  const [autoScenario, setAutoScenario] = useState<'ntc_fan_relay' | 'ultrasonic_alarm' | 'ldr_rgb_dimmer'>('ntc_fan_relay');
  const [autoTempC, setAutoTempC] = useState<number>(68);
  const [autoRunning, setAutoRunning] = useState<boolean>(false);
  const [autoResult, setAutoResult] = useState<{
    scenarioLabel: string;
    sensorReadout: string;
    mcuSerial: string;
    actuatorReadout: string;
    buildSuccessPct: number;
    wilsonLowerPct: number;
    wilsonUpperPct: number;
    totalTrials: number;
    logicTriggered: boolean;
  } | null>(null);

  const netlist = useMemo(() => buildCanonicalBoardNetlist(board), [board]);
  const branches = useMemo(
    () => deriveBranchTelemetry(netlist, nodeVoltages) as Record<string, { label: string; currentMa: number; lit?: boolean; [k: string]: any }>,
    [netlist, nodeVoltages],
  );
  const [interact3d, setInteract3d] = useState<BoardInteractionState>(() => boardToolBridge.get());

  // Publish live Board Lab VDD, total rail current, and fault status to the bottom status bar.
  useEffect(() => {
    if (state.workspace !== 'board') return;
    const branchList = Array.isArray(branches)
      ? branches
      : Object.values((branches ?? {}) as Record<string, { currentMa?: number }>);
    const totalMa = branchList.reduce((acc, b) => acc + Math.abs(Number(b?.currentMa ?? 0)), 0);
    const estTempC = 25 + Math.min(95, totalMa * 0.18);
    publishLiveTelemetry({
      source: 'BOARD',
      vddV: board.supplyV,
      iRailMa: totalMa,
      tempC: estTempC,
      fault: Boolean(netlist.powerRailShort || solveError),
      probeNet: board.probeNet ?? board.selectedProbeNet,
      probeV: Number(nodeVoltages[board.probeNet ?? board.selectedProbeNet] ?? 0),
    });
  }, [state.workspace, board.supplyV, branches, netlist.powerRailShort, solveError]);

  useEffect(() => boardToolBridge.subscribe(setInteract3d), []);
  useEffect(() => {
    boardToolBridge.setActiveColor(jumpColor);
  }, [jumpColor]);

  // Live standalone Rust/WASM ep-kernel circuitDc solve whenever canonical netlist changes.
  useEffect(() => {
    let cancelled = false;
    if (netlist.powerRailShort || !netlist.mnaPayload) {
      setNodeVoltages({ gnd: 0, vdd: 0 });
      setSolveError(netlist.fault);
      return;
    }
    setSolveError(null);
    void (async () => {
      try {
        await kernelClient.init();
        const resp = await kernelClient.dispatch('board', netlist.mnaPayload as never);
        if (cancelled) return;
        setBackend(resp.backend);
        if (!resp.admitted || !resp.data) {
          setSolveError(resp.reason ?? 'Board circuit solve refused by kernel admission');
          return;
        }
        const nodes = (resp.data as { nodes?: Record<string, number> }).nodes ?? {};
        const mergedVoltages = { gnd: 0, ...nodes };
        setNodeVoltages(mergedVoltages);
        const curB = store.get().board;
        store.set({ board: { ...curB, simulatedNetVoltages: mergedVoltages } });
      } catch (err) {
        if (!cancelled) setSolveError(err instanceof Error ? err.message : String(err));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [netlist]);

  const setBoard = (patch: Record<string, unknown>, recordUndo = true) => {
    const cur = store.get().board;
    store.set({ board: recordUndo ? commitBoardEdit(cur, patch) : { ...cur, ...patch } });
  };

  const handlePlaceComponent = () => {
    const prefix = partKind === 'resistor' ? 'r' : partKind === 'led' ? 'led' : partKind === 'capacitor' ? 'c' : 'sw';
    const upperPrefix = prefix.toUpperCase();
    const re = new RegExp(`^${upperPrefix}(\\d+)$`);
    let maxNum = 0;
    for (const c of board.components) {
      const m = re.exec(c.label);
      if (m) maxNum = Math.max(maxNum, Number.parseInt(m[1], 10));
    }
    const idx = maxNum + 1;
    const id = `${prefix}${idx}_${Date.now().toString(36)}`;
    const label = `${upperPrefix}${idx}`;
    const nextComp =
      partKind === 'resistor'
        ? {
            id,
            kind: 'resistor' as const,
            label,
            valueOhm: Math.max(10, Number(partOhm) || 1000),
            pinA: pinA.trim(),
            pinB: pinB.trim(),
            rotationDeg: 0,
          }
        : partKind === 'led'
          ? {
              id,
              kind: 'led' as const,
              label,
              forwardV: 1.8,
              seriesOhm: 120,
              color: '#38bdf8',
              pinA: pinA.trim(),
              pinB: pinB.trim(),
              rotationDeg: 0,
            }
          : {
              id,
              kind: partKind,
              label,
              pinA: pinA.trim(),
              pinB: pinB.trim(),
              rotationDeg: 0,
            };
    setBoard({ components: [...board.components, nextComp] });
    flashToast(`Placed ${label} (${pinA.trim()} → ${pinB.trim()})`);
  };

  const handleRotateComponent = (id: string) => {
    setBoard({
      components: board.components.map((c) =>
        c.id === id ? { ...c, rotationDeg: ((c.rotationDeg ?? 0) + 90) % 360 } : c,
      ),
    });
  };

  const handleRemoveComponent = (id: string) => {
    setBoard({ components: board.components.filter((c) => c.id !== id) });
  };

  const handleAddJumper = () => {
    const id = `j${board.jumpers.length + 1}_${Date.now() % 1000}`;
    setBoard({
      jumpers: [...board.jumpers, { id, from: jumpFrom.trim(), to: jumpTo.trim(), color: jumpColor }],
    });
    flashToast(`Routed jumper ${jumpFrom.trim()} ↔ ${jumpTo.trim()}`);
  };

  useEffect(() => {
    boardToolBridge.registerCallbacks({
      onPlaceTwoHoles: (a, b) => {
        setPinA(a);
        setPinB(b);
        const idx = board.components.length + 1;
        const prefix = partKind === 'resistor' ? 'R' : partKind === 'led' ? 'LED' : partKind === 'capacitor' ? 'C' : 'SW';
        const label = `${prefix}${idx}`;
        const id = `${prefix.toLowerCase()}${idx}_${Date.now() % 1000}`;
        const nextComp =
          partKind === 'resistor'
            ? { id, kind: 'resistor', label, valueOhm: Math.max(10, Number(partOhm) || 1000), pinA: a, pinB: b, rotationDeg: 0 }
            : partKind === 'led'
              ? { id, kind: 'led', label, forwardV: 1.8, seriesOhm: 120, color: '#38bdf8', pinA: a, pinB: b, rotationDeg: 0 }
              : { id, kind: partKind, label, pinA: a, pinB: b, rotationDeg: 0 };
        setBoard({ components: [...board.components, nextComp] });
        flashToast(`Placed ${label} (${a} → ${b}) via 3D snap`);
      },
      onWireTwoHoles: (fromHole, toHole) => {
        setJumpFrom(fromHole);
        setJumpTo(toHole);
        const id = `j${board.jumpers.length + 1}_${Date.now() % 1000}`;
        setBoard({ jumpers: [...board.jumpers, { id, from: fromHole, to: toHole, color: jumpColor }] });
        flashToast(`Routed jumper ${fromHole} ↔ ${toHole} via 3D snap`);
      },
      onProbeHole: (holeId) => {
        const strip = tieStripForHole(holeId);
        if (!strip) return;
        const targetNet = strip === 'rail_top+' || strip === 'rail_bot+' ? 'vdd' : strip === 'rail_top-' || strip === 'rail_bot-' ? 'gnd' : strip;
        setBoard({ selectedProbeNet: targetNet }, false);
        const v = nodeVoltages[targetNet];
        flashToast(`Probed ${holeId} (${targetNet}): ${typeof v === 'number' ? v.toFixed(3) + ' V' : 'floating'}`);
      },
    });
    return () => boardToolBridge.registerCallbacks(null);
  }, [board, partKind, partOhm, jumpColor, nodeVoltages]);

  const handleUndo = () => {
    const prev = undoBoardEdit(store.get().board);
    if (prev) {
      store.set({ board: prev });
      flashToast('Board undo');
    }
  };

  const handleRedo = () => {
    const next = redoBoardEdit(store.get().board);
    if (next) {
      store.set({ board: next });
      flashToast('Board redo');
    }
  };

  const probeNet = netlist.nets.includes(board.selectedProbeNet) ? board.selectedProbeNet : netlist.nets[0] ?? 'gnd';
  const probedV = nodeVoltages[probeNet] ?? 0;

  const handleRunEndToEndAutomation = async () => {
    setAutoRunning(true);
    setMcuError(null);
    try {
      await kernelClient.init();
      const cfg =
        autoScenario === 'ntc_fan_relay'
          ? {
              label: 'Thermal Fan Relay (NTC -> ADC0 -> Relay)',
              sensorId: 'ntc_thermistor',
              actuatorId: 'relay_module',
              env: { vccV: 3.3, ambientTempC: autoTempC, relayLoadV: 24, relayIsolated: true },
              logicCheck: (s: SensorEvalResultData) => (s.analogV ?? 3.3) < 1.35,
            }
          : autoScenario === 'ultrasonic_alarm'
            ? {
                label: 'Ultrasonic Proximity Alarm (HC-SR04 -> Echo Timer -> Buzzer)',
                sensorId: 'hcsr04_ultrasonic',
                actuatorId: 'active_buzzer',
                env: { vccV: 3.3, ambientTempC: autoTempC, obstacleCm: 18 },
                logicCheck: (s: SensorEvalResultData) => (s.echoUs ?? 9999) < 1500,
              }
            : {
                label: 'Ambient Light Dimmer (LDR -> ADC0 -> RGB PWM)',
                sensorId: 'ldr_light',
                actuatorId: 'rgb_led_pwm',
                env: { vccV: 3.3, ambientTempC: autoTempC, lightLux: 45 },
                logicCheck: (s: SensorEvalResultData) => (s.analogV ?? 3.3) < 1.8,
              };

      // Stage 1: Evaluate input sensor physics
      const sResp = await kernelClient.dispatch('board', {
        kind: 'sensorEval',
        moduleId: cfg.sensorId,
        environment: cfg.env,
      });
      if (!sResp.admitted || !sResp.data) {
        setMcuError(sResp.reason ?? 'Sensor stage refused');
        return;
      }
      const sensorRes = (sResp.data as { result: SensorEvalResultData }).result;
      const triggered = cfg.logicCheck(sensorRes);

      // Stage 2: Execute real RV32IM firmware program logic on standalone MCU bus
      const fwLines = [
        'GPIO_DIR 0x0001',
        `GPIO_OUT ${triggered ? '0x0001' : '0x0000'}`,
        'ADC_READ 0',
        `PWM_SET 0 1000 ${triggered ? 800 : 150}`,
        'TIMER_TRIG',
        'OW_CMD 0xBE',
        'I2C_READ 0x48 0x00',
        'SPI_XFER 0 0x9F',
        `UART_PRINT "AUTO=${autoScenario}:ACT=${triggered ? 'ON' : 'OFF'}"`,
      ].join('\n');
      setFirmware(fwLines);

      const mcuResp = await kernelClient.dispatch('board', {
        kind: 'mcuRun',
        firmware: fwLines,
        vRefV: 3.3,
        adcVoltagesV: [Math.max(0, sensorRes.analogV ?? 1.65)],
        echoUs: sensorRes.echoUs ?? 580,
        maxSteps: 20_000,
      });
      if (!mcuResp.admitted || !mcuResp.data) {
        setMcuError(mcuResp.reason ?? 'MCU logic stage refused');
        return;
      }
      const mcuData = mcuResp.data as unknown as McuRunReportData;
      setMcuReport(mcuData);

      // Stage 3: Evaluate output actuator driven by MCU GPIO/PWM state
      const outResp = await kernelClient.dispatch('board', {
        kind: 'sensorEval',
        moduleId: cfg.actuatorId,
        environment: {
          ...cfg.env,
          actuatorOn: triggered,
          rgbPwm: triggered ? [0.85, 0.25, 0.1] : [0.15, 0.15, 0.15],
        },
      });
      if (!outResp.admitted || !outResp.data) {
        setMcuError(outResp.reason ?? 'Actuator output stage refused');
        return;
      }
      const actuatorRes = (outResp.data as { result: SensorEvalResultData }).result;

      // Stage 4: Phase 09 Build-Success % Monte Carlo stress sweep across supply/temp drift
      const yResp = await kernelClient.dispatch('board', {
        kind: 'yieldReport',
        deviceFamily: 'sky130a',
        trials: 80,
        seed: 5000,
        cornerMode: 'ALL',
        nominalTempC: autoTempC,
        tempSigmaC: 10,
        nominalVddV: 1.8,
        supplyRipple: 'pct_10',
        resistorTol: 'pct_5',
        capacitorTol: 'pct_10',
        maxDelayPs: 120,
        radix: 2,
        minNoiseMarginV: 0.25,
      });
      if (!yResp.admitted || !yResp.data) {
        setMcuError(yResp.reason ?? 'Build-Success % stress sweep refused');
        return;
      }
      const yData = yResp.data as unknown as YieldReportData;
      const csy = yData.conditionalSimulatedYield;

      setAutoResult({
        scenarioLabel: cfg.label,
        sensorReadout: sensorRes.readoutSummary,
        mcuSerial: mcuData.serialMonitor.trim(),
        actuatorReadout: actuatorRes.readoutSummary,
        buildSuccessPct: csy.buildSuccessPct ?? 0,
        wilsonLowerPct: csy.wilson95LowerPct ?? 0,
        wilsonUpperPct: csy.wilson95UpperPct ?? 0,
        totalTrials: csy.totalTrials,
        logicTriggered: triggered,
      });
      flashToast(
        `E2E automation complete — Build-Success ${(csy.buildSuccessPct ?? 0).toFixed(1)}% (${csy.totalTrials} trials)`,
      );
    } catch (err) {
      setMcuError(err instanceof Error ? err.message : String(err));
    } finally {
      setAutoRunning(false);
    }
  };

  const handleCoupleSensorToMcu = (sensor: SensorEvalResultData, env: EnvStimulusState) => {
    const fwLines = [
      'GPIO_DIR 0x0001',
      `GPIO_OUT ${sensor.digitalHigh || env.actuatorOn ? '0x0001' : '0x0000'}`,
      'ADC_READ 0',
      `PWM_SET 0 1000 ${Math.round((env.rgbPwm[0] ?? 0.5) * 1000)}`,
      'TIMER_TRIG',
      'OW_CMD 0xBE',
      'I2C_READ 0x48 0x00',
      'SPI_XFER 0 0x9F',
      `UART_PRINT "SENSOR=${sensor.id}:${sensor.readoutSummary.slice(0, 32)}"`,
    ].join('\n');
    setFirmware(fwLines);
    void handleRunMcuFirmware({
      firmwareOverride: fwLines,
      adc0V: sensor.analogV ?? probedV,
      echoUsOverride: sensor.echoUs ?? 580,
    });
  };

  const handleRunMcuFirmware = async (opts?: {
    firmwareOverride?: string;
    adc0V?: number;
    echoUsOverride?: number;
  }) => {
    setMcuRunning(true);
    setMcuError(null);
    try {
      await kernelClient.init();
      const gpio4V = Number(gpio4Voltage);
      const resp = await kernelClient.dispatch('board', {
        kind: 'mcuRun',
        firmware: opts?.firmwareOverride ?? firmware,
        vRefV: 3.3,
        adcVoltagesV: [Math.max(0, opts?.adc0V ?? probedV)],
        gpioInputsV: Number.isFinite(gpio4V) ? { '4': gpio4V } : {},
        echoUs: opts?.echoUsOverride ?? 580,
        maxSteps: 20_000,
      });
      if (!resp.admitted || !resp.data) {
        setMcuReport(null);
        setMcuError(resp.reason ?? 'MCU firmware execution refused');
        return;
      }
      const data = resp.data as unknown as McuRunReportData;
      setMcuReport(data);
      const channels = Array.from(new Set(data.traceEvents.map((ev) => ev.channel))).slice(0, 32);
      if (channels.length > 0) {
        const prevTail = readLogicEvents(1);
        const baseT = prevTail.length > 0 ? prevTail[0].t + 1e-6 : 0;
        attachLogicStream({
          name: 'ep-chip-mcu-bus',
          channels,
          badge: 'SIMULATED_ARCHITECTURAL_MODEL',
        });
        const mapped = data.traceEvents.slice(0, 256).map((ev) => ({
          t: baseT + ev.t,
          channel: ev.channel,
          value: ev.value,
          edge: ev.edge === 'rise' ? 'rising' : ev.edge === 'fall' ? 'falling' : undefined,
        }));
        const pub = publishLogicEvents(mapped);
        setMcuTraceCount(pub.accepted);
      } else {
        setMcuTraceCount(0);
      }
      flashToast(
        data.faults.length > 0
          ? `MCU ran with ${data.faults.length} electrical pin fault(s)`
          : `MCU firmware executed (${data.stepsExecuted} RV32 steps)`,
      );
    } catch (err) {
      setMcuReport(null);
      setMcuError(err instanceof Error ? err.message : String(err));
    } finally {
      setMcuRunning(false);
    }
  };
  const [stageLayout, setStageLayout] = useState<'split' | 'full' | '3d'>('split');
  const activeViewMeta = netlist.views[board.viewMode];
  const centerStageVisible = (board.viewMode === 'pcb' || board.viewMode === 'schematic') && stageLayout !== '3d';

  useEffect(() => {
    window.dispatchEvent(
      new CustomEvent('ep:board-stage-layout', {
        detail: { visible: centerStageVisible, layout: stageLayout },
      }),
    );
  }, [centerStageVisible, stageLayout]);

  useEffect(() => {
    return () => {
      window.dispatchEvent(
        new CustomEvent('ep:board-stage-layout', {
          detail: { visible: false, layout: 'split' },
        }),
      );
    };
  }, []);

  return (
    <div
      data-testid="wp101-board-studio"
      className="ep-scroll"
      style={{
        position: 'absolute',
        top: 0,
        right: 0,
        bottom: 0,
        width: 348,
        overflowY: 'auto',
        overflowX: 'hidden',
        boxSizing: 'border-box',
        background: 'var(--ep-bg-panel)',
        borderLeft: '1px solid var(--ep-border-hairline)',
        borderRadius: 0,
        padding: '12px 12px 16px',
        color: 'var(--ep-text-primary)',
        fontSize: 12,
        zIndex: 90,
        boxShadow: 'var(--ep-shadow-panel)',
      }}
    >
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 10, paddingBottom: 8, borderBottom: '1px solid var(--ep-border-hairline)' }}>
        <div style={{ fontWeight: 600, fontSize: 13.5, color: 'var(--ep-text-primary)', display: 'flex', alignItems: 'center', gap: 6 }}>
          Embedded &amp; Board Lab
        </div>
        <div style={{ display: 'flex', gap: 4 }}>
          <button
            data-testid="wp101-undo-btn"
            disabled={(board.undoStack?.length ?? 0) === 0}
            onClick={handleUndo}
            style={{ ...miniBtn, opacity: (board.undoStack?.length ?? 0) === 0 ? 0.45 : 1 }}
          >
            Undo
          </button>
          <button
            data-testid="wp101-redo-btn"
            disabled={(board.redoStack?.length ?? 0) === 0}
            onClick={handleRedo}
            style={{ ...miniBtn, opacity: (board.redoStack?.length ?? 0) === 0 ? 0.45 : 1 }}
          >
            Redo
          </button>
          <button onClick={onClose} style={miniBtn} title="Return to Quantum Lab">✕</button>
        </div>
      </div>

      {/* Synchronized 3-View Selector */}
      <div
        data-testid="board-view-switcher"
        style={{
          display: 'grid',
          gridTemplateColumns: 'repeat(3, 1fr)',
          gap: 3,
          padding: 3,
          marginBottom: 8,
          background: 'var(--ep-bg-void)',
          border: '1px solid var(--ep-border-hairline)',
          borderRadius: 6,
        }}
      >
        {([
          ['breadboard', '3D Breadboard'],
          ['schematic', '2D Schematic'],
          ['pcb', '3D PCB'],
        ] as const).map(([mode, label]) => (
          <button
            key={mode}
            data-testid={`wp101-view-${mode}`}
            onClick={() => setBoard({ viewMode: mode }, false)}
            style={{
              padding: '5px 4px',
              borderRadius: 4,
              border: board.viewMode === mode ? '1px solid var(--ep-accent-border)' : '1px solid transparent',
              background: board.viewMode === mode ? 'var(--ep-accent-soft)' : 'transparent',
              color: board.viewMode === mode ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
              fontWeight: board.viewMode === mode ? 600 : 500,
              cursor: 'pointer',
              fontSize: 11,
            }}
          >
            {label}
          </button>
        ))}
      </div>

      <div
        data-testid="wp101-netlist-sync"
        className="ep-mono-num"
        style={{
          background: 'var(--ep-bg-elevated)',
          border: '1px solid var(--ep-border-hairline)',
          borderRadius: 6,
          padding: '5px 8px',
          fontSize: 10.5,
          color: 'var(--ep-accent-text)',
          marginBottom: 8,
        }}
      >
        View: <b>{board.viewMode.toUpperCase()}</b> · Netlist: <b>{activeViewMeta.netlistFingerprint}</b> ·{' '}
        {activeViewMeta.netCount} nets · {activeViewMeta.componentCount} parts · ep-kernel/{backend}
      </div>

      <PhysicsTransparencyCard
        labId="board"
        telemetry={{
          pcbC: state.physics?.pcbC,
          traceC: state.physics?.traceC,
          supplyV: board.supplyV,
        }}
      />

      {solveError && (
        <div
          data-testid="wp101-fault-banner"
          style={{
            background: 'rgba(239,68,68,0.18)',
            border: '1px solid rgba(239,68,68,0.6)',
            color: '#fca5a5',
            borderRadius: 6,
            padding: '6px 8px',
            fontFamily: 'monospace',
            fontSize: 11,
            marginBottom: 8,
          }}
        >
          {solveError}
        </div>
      )}

      {(board.viewMode === 'pcb' || board.viewMode === 'schematic') && stageLayout === '3d' && (() => {
        const reopenBtn = (
          <div
            style={{
              position: 'absolute',
              top: 52,
              left: 14,
              pointerEvents: 'auto',
              zIndex: 89,
              display: 'flex',
              gap: 4,
            }}
          >
            <button
              data-testid="board-stage-reopen-split"
              onClick={() => setStageLayout('split')}
              style={{
                background: 'var(--ep-bg-glass)',
                backdropFilter: 'blur(12px)',
                color: 'var(--ep-text-primary)',
                border: '1px solid var(--ep-border-strong)',
                borderRadius: 6,
                padding: '4px 10px',
                fontSize: 11,
                fontWeight: 600,
                cursor: 'pointer',
              }}
            >
              Show 2D {board.viewMode === 'pcb' ? 'PCB' : 'Schematic'} (Split)
            </button>
          </div>
        );
        const host = typeof document !== 'undefined' ? document.getElementById('ep-center-stage-host') : null;
        return host ? createPortal(reopenBtn, host) : reopenBtn;
      })()}

      {(board.viewMode === 'pcb' || board.viewMode === 'schematic') && stageLayout !== '3d' && (() => {
        const stageContent = (
          <div
            data-testid="board-center-stage"
            className="ep-center-stage-editor"
            style={{
              position: 'absolute',
              top: 0,
              bottom: 0,
              left: 0,
              right: stageLayout === 'split' ? 'calc(348px + 34%)' : 348,
              background: 'var(--ep-bg-panel)',
              borderRight: '1px solid var(--ep-border-strong)',
              display: 'flex',
              flexDirection: 'column',
              pointerEvents: 'auto',
              zIndex: 88,
              boxShadow: stageLayout === 'split' ? '12px 0 32px rgba(0,0,0,0.45)' : 'none',
            }}
          >
            <div
              style={{
                height: 32,
                flexShrink: 0,
                background: 'var(--ep-bg-elevated)',
                borderBottom: '1px solid var(--ep-border-hairline)',
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                padding: '0 10px',
                gap: 8,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 11.5 }}>
                <span style={{ color: 'var(--ep-text-primary)', fontWeight: 600 }}>
                  {board.viewMode === 'pcb' ? '2D PCB Layout Editor' : '2D Schematic Capture'}
                </span>
                <span className="ep-mono-num" style={{ color: 'var(--ep-text-muted)', fontSize: 10.5 }}>
                  {activeViewMeta.netCount} nets / {activeViewMeta.componentCount} parts
                </span>
              </div>
              <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                <div style={{ display: 'inline-flex', background: 'var(--ep-bg-void)', border: '1px solid var(--ep-border-hairline)', borderRadius: 4, padding: 2, gap: 2 }}>
                  <button
                    data-testid="board-stage-split"
                    onClick={() => setStageLayout('split')}
                    style={{
                      background: stageLayout === 'split' ? 'var(--ep-accent-soft)' : 'transparent',
                      color: stageLayout === 'split' ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
                      border: stageLayout === 'split' ? '1px solid var(--ep-accent-border)' : '1px solid transparent',
                      borderRadius: 3,
                      padding: '2px 8px',
                      fontSize: 10.5,
                      fontWeight: stageLayout === 'split' ? 600 : 500,
                      cursor: 'pointer',
                    }}
                  >
                    Split 2D + 3D
                  </button>
                  <button
                    data-testid="board-stage-full"
                    onClick={() => setStageLayout('full')}
                    style={{
                      background: stageLayout === 'full' ? 'var(--ep-accent-soft)' : 'transparent',
                      color: stageLayout === 'full' ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
                      border: stageLayout === 'full' ? '1px solid var(--ep-accent-border)' : '1px solid transparent',
                      borderRadius: 3,
                      padding: '2px 8px',
                      fontSize: 10.5,
                      fontWeight: stageLayout === 'full' ? 600 : 500,
                      cursor: 'pointer',
                    }}
                  >
                    Full 2D Canvas
                  </button>
                </div>
                <button
                  data-testid="board-stage-3d-only"
                  onClick={() => setStageLayout('3d')}
                  title={`Maximize 3D ${board.viewMode === 'pcb' ? 'PCB' : 'View'} (hide 2D editor)`}
                  style={{
                    background: 'var(--ep-bg-elevated)',
                    color: 'var(--ep-text-primary)',
                    border: '1px solid var(--ep-border-strong)',
                    borderRadius: 4,
                    padding: '2px 7px',
                    fontSize: 10.5,
                    cursor: 'pointer',
                  }}
                >
                  3D Only
                </button>
              </div>
            </div>
            <div style={{ flex: '1 1 0', minHeight: 0, overflowY: 'auto', padding: '10px 12px' }}>
      {/* v9.0 Track 1: Interactive 2D/3D PCB Studio (wired to WASM ep-pcb) */}
      {board.viewMode === 'pcb' && <PcbEditorPanel schematicNetlist={netlist} />}

      {/* v10.0 Track 3: Interactive 2D Schematic Capture + Live WASM ERC */}
      {board.viewMode === 'schematic' && (
        <SchematicCapturePanel
          supplyV={board.supplyV}
          components={netlist.components}
          branches={branches}
          selectedCompId={selectedCompId}
          onSelectComponent={(nextId, c) => {
            setSelectedCompId(nextId);
            if (nextId && c.netA && c.netA !== 'nc') setBoard({ probeNet: c.netA }, false);
            window.dispatchEvent(new CustomEvent('ep:board-cross-probe', { detail: { componentId: nextId } }));
            if (nextId) flashToast(`Cross-probed ${c.label} (${c.netA} -> ${c.netB})`);
          }}
          onAddPart={(kind) => {
            const idx = board.components.length + 1;
            const col = 10 + ((idx * 2) % 16);
            const prefix = kind === 'led' ? 'D' : kind === 'capacitor' ? 'C' : 'R';
            const nextComp = {
              id: `${prefix.toLowerCase()}${idx}_${Date.now() % 1000}`,
              kind,
              label: `${prefix}${idx}`,
              valueOhm: kind === 'resistor' ? 1000 : undefined,
              pinA: 'top+',
              pinB: `E${col}`,
              rotationDeg: 0,
            };
            setBoard({ components: [...board.components, nextComp] });
            flashToast(`Placed ${nextComp.label} on schematic`);
          }}
          onWireHoles={(fromHole, toHole) => {
            const id = `sw${board.jumpers.length + 1}_${Date.now() % 1000}`;
            setBoard({ jumpers: [...board.jumpers, { id, from: fromHole, to: toHole, color: '#38bdf8' }] });
          }}
        />
      )}
            </div>
          </div>
        );
        const host = typeof document !== 'undefined' ? document.getElementById('ep-center-stage-host') : null;
        return host ? createPortal(stageContent, host) : stageContent;
      })()}
      {/* 3x2 Unclipped Sidebar Navigation */}
      <div
        data-testid="board-sidebar-tabs"
        style={{
          display: 'grid',
          gridTemplateColumns: 'repeat(3, 1fr)',
          gap: 4,
          marginBottom: 10,
          borderBottom: '1px solid rgba(148,163,184,0.16)',
          paddingBottom: 8,
        }}
      >
        {([
          ['parts', 'Parts'],
          ['code', 'Code & MCU'],
          ['cosim', 'Co-Sim'],
          ['sensors', 'Sensors'],
          ['netlist', 'SPICE / Net'],
          ['system', 'System / N-L'],
        ] as const).map(([tid, label]) => (
          <button
            key={tid}
            data-testid={`board-tab-${tid}`}
            onClick={() => setBoardTab(tid)}
            style={{
              padding: '5px 4px',
              borderRadius: 5,
              border: boardTab === tid ? '1px solid var(--ep-accent-border)' : '1px solid var(--ep-border-hairline)',
              background: boardTab === tid ? 'var(--ep-accent-soft)' : 'var(--ep-bg-elevated)',
              color: boardTab === tid ? 'var(--ep-accent-text)' : 'var(--ep-text-secondary)',
              fontWeight: boardTab === tid ? 600 : 500,
              fontSize: 11,
              cursor: 'pointer',
              whiteSpace: 'nowrap',
            }}
          >
            {label}
          </button>
        ))}
      </div>

      {/* PARTS TAB: Visual Gallery + Quick Uno Bridge */}
      {boardTab === 'parts' && (
        <BoardComponentGallery
          partKind={partKind}
          partOhm={partOhm}
          activeTool={state.activeTool}
          jumpColor={jumpColor}
          onPickPart={(kind) => {
            setPartKind(kind);
            boardToolBridge.setPending(null);
            store.set({ activeTool: 'place' });
            flashToast(`Selected ${kind} — click Pin A then Pin B in 3D`);
          }}
          onChangeOhm={setPartOhm}
          onArmWire={(hex) => {
            setJumpColor(hex);
            boardToolBridge.setPending(null);
            store.set({ activeTool: 'wire' });
          }}
          onQuickBridge={(fromHole, toHole, colorHex, desc) => {
            const id = `j${board.jumpers.length + 1}_${Date.now() % 1000}`;
            setBoard({ jumpers: [...board.jumpers, { id, from: fromHole, to: toHole, color: colorHex }] });
            flashToast(`Bridged ${desc}`);
          }}
        />
      )}

      {/* Virtual Multimeter & Oscilloscope Hook */}
      <div style={boxStyle}>
        <div style={hdrStyle}>VIRTUAL MULTIMETER &amp; LIVE PROBE</div>
        <div style={{ display: 'flex', gap: 6, alignItems: 'center', marginBottom: 6 }}>
          <label style={{ fontSize: 11, color: '#94a3b8' }}>VDD (V)</label>
          <input
            data-testid="wp101-vdd-input"
            type="number"
            step="0.5"
            min="1"
            max="12"
            value={board.supplyV}
            onChange={(e) => {
              const v = Number(e.target.value);
              if (Number.isFinite(v) && v >= 0.5 && v <= 12) setBoard({ supplyV: v });
            }}
            style={{ ...inputStyle, width: 54 }}
          />
          <label style={{ fontSize: 11, color: '#94a3b8' }}>Probe Net</label>
          <select
            data-testid="wp101-probe-select"
            value={probeNet}
            onChange={(e) => setBoard({ selectedProbeNet: e.target.value }, false)}
            style={{ ...inputStyle, flex: 1 }}
          >
            {netlist.nets.map((n) => (
              <option key={n} value={n}>{n}</option>
            ))}
          </select>
        </div>
        <div
          data-testid="wp101-multimeter-readout"
          className="ep-mono-num"
          style={{ fontSize: 12, color: 'var(--ep-ok)', marginBottom: 4 }}
        >
          V({probeNet}) = <b>{probedV.toFixed(3)} V</b>
        </div>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <span className="ep-mono-num" style={{ fontSize: 10.5, color: 'var(--ep-text-secondary)' }}>
            {Object.values(branches)
              .slice(0, 3)
              .map((b) => `${b.label}:${b.currentMa.toFixed(2)}mA`)
              .join(' · ')}
          </span>
          <button
            data-testid="wp101-open-scope-btn"
            onClick={() => store.set({ dockOpen: true, dockTab: 'scope' })}
            style={miniBtn}
          >
            Oscilloscope
          </button>
        </div>
      </div>

      {/* Place Component */}
      {boardTab === 'parts' && (
        <>
          {/* Direct 3D Click-to-Place / Click-to-Wire / Click-to-Probe Bar */}
      <div data-testid="board-3d-interact-bar" style={{ ...boxStyle, borderColor: '#2e6ea6' }}>
        <div style={{ ...hdrStyle, display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <span>3D VIEWPORT SNAP TOOLS</span>
          <span className="ep-mono-num" style={{ color: 'var(--ep-accent)', fontSize: 10.5 }}>
            {interact3d.pending
              ? `Pin A: ${interact3d.pending.holeId} → click Pin B (Esc cancel)`
              : interact3d.hovered
                ? `Socket: ${interact3d.hovered.holeId}`
                : 'Hover any breadboard socket'}
          </span>
        </div>
        <div style={{ display: 'flex', gap: 4 }}>
          {([
            ['place', '3D Place (C)'],
            ['wire', '3D Wire (W)'],
            ['probe', '3D Probe (P)'],
            ['select', 'Orbit (V)'],
          ] as const).map(([toolId, label]) => (
            <button
              key={toolId}
              data-testid={`board-3d-tool-${toolId}`}
              onClick={() => {
                boardToolBridge.setPending(null);
                store.set({ activeTool: toolId });
              }}
              style={{
                ...miniBtn,
                flex: 1,
                background: state.activeTool === toolId ? '#2e6ea6' : '#161d27',
                borderColor: state.activeTool === toolId ? '#60a5fa' : '#334155',
                color: '#eceff4',
              }}
            >
              {label}
            </button>
          ))}
        </div>
      </div>

      {/* Route Color-Coded Jumper */}

          <details style={{ marginBottom: 8 }}>
            <summary style={{ cursor: 'pointer', fontSize: 10.5, color: '#94a3b8', padding: '4px 2px', userSelect: 'none' }}>
              Manual Hole Coordinates (Advanced)
            </summary>
            <div style={{ marginTop: 6 }}>
              <div style={boxStyle}>
        <div style={hdrStyle}>PLACE COMPONENT (FREE SANDBOX)</div>
        <div style={{ display: 'flex', gap: 4, marginBottom: 5 }}>
          <select
            data-testid="wp101-part-kind"
            value={partKind}
            onChange={(e) => setPartKind(e.target.value as BoardPartKind)}
            style={{ ...inputStyle, flex: 1 }}
          >
            <option value="resistor">Resistor (Ω)</option>
            <option value="led">LED (1.8 V)</option>
            <option value="capacitor">Capacitor</option>
            <option value="button">Push Button</option>
            <option value="diode">1N4148 Diode</option>
            <option value="zener">1N4733A Zener (5.1V)</option>
            <option value="bjt_npn">2N2222 NPN BJT</option>
            <option value="bjt_pnp">2N2907 PNP BJT</option>
            <option value="opamp">LM358 Op-Amp (DIP-8)</option>
            <option value="timer555">NE555 Timer (DIP-8)</option>
            <option value="reg_7805">LM7805 Regulator (TO-220)</option>
            <option value="potentiometer">Potentiometer 10k</option>
            <option value="seven_seg">7-Segment LED</option>
            <option value="oled_i2c">SSD1306 I2C OLED</option>
          </select>
          {partKind === 'resistor' && (
            <input
              data-testid="wp101-part-ohm"
              type="number"
              value={partOhm}
              onChange={(e) => setPartOhm(e.target.value)}
              style={{ ...inputStyle, width: 68 }}
              title="Resistance (Ohm)"
            />
          )}
        </div>
        <div style={{ display: 'flex', gap: 4, alignItems: 'center' }}>
          <input
            data-testid="wp101-pin-a"
            value={pinA}
            onChange={(e) => setPinA(e.target.value)}
            placeholder="Pin A (e.g. E14)"
            style={{ ...inputStyle, width: 72 }}
          />
          <span style={{ color: '#64748b' }}>→</span>
          <input
            data-testid="wp101-pin-b"
            value={pinB}
            onChange={(e) => setPinB(e.target.value)}
            placeholder="Pin B (e.g. top-)"
            style={{ ...inputStyle, width: 72 }}
          />
          <button data-testid="wp101-place-btn" onClick={handlePlaceComponent} style={{ ...miniBtn, flex: 1, borderColor: '#38bdf8', color: '#bae6fd' }}>
            Place Part
          </button>
        </div>
      </div>
              <div style={boxStyle}>
        <div style={hdrStyle}>ROUTE COLOR-CODED JUMPER</div>
        <div style={{ display: 'flex', gap: 4, alignItems: 'center' }}>
          <input
            data-testid="wp101-jump-from"
            value={jumpFrom}
            onChange={(e) => setJumpFrom(e.target.value)}
            style={{ ...inputStyle, width: 64 }}
          />
          <span style={{ color: '#64748b' }}>↔</span>
          <input
            data-testid="wp101-jump-to"
            value={jumpTo}
            onChange={(e) => setJumpTo(e.target.value)}
            style={{ ...inputStyle, width: 64 }}
          />
          <select
            data-testid="wp101-jump-color"
            value={jumpColor}
            onChange={(e) => setJumpColor(e.target.value)}
            style={{ ...inputStyle, width: 82 }}
          >
            {JUMPER_COLORS.map((c) => (
              <option key={c.id} value={c.hex}>{c.label}</option>
            ))}
          </select>
          <button data-testid="wp101-wire-btn" onClick={handleAddJumper} style={{ ...miniBtn, borderColor: '#22c55e', color: '#bbf7d0' }}>
            Wire
          </button>
        </div>
      </div>
            </div>
          </details>
        </>
      )}

      {/* Sealed 38-Module Sensors & Live 3D Environment Controls (WP-10.3) */}
      {boardTab === 'sensors' && <EnvironmentControls onCoupleToMcu={handleCoupleSensorToMcu} />}

      {/* Standalone RV32IM MCU Peripheral Bus (WP-10.2) */}
      {boardTab === 'code' && (
        <>
          <BoardArduinoPanel supplyV={board.supplyV} />
          <div data-testid="wp102-mcu-panel" style={boxStyle}>
        <div style={hdrStyle}>MCU FIRMWARE &amp; PERIPHERAL BUS (RV32IM)</div>
        <textarea
          data-testid="wp102-firmware-input"
          rows={5}
          value={firmware}
          onChange={(e) => setFirmware(e.target.value)}
          style={{
            ...inputStyle,
            width: '100%',
            boxSizing: 'border-box',
            resize: 'vertical',
            marginBottom: 5,
            fontSize: 10.5,
          }}
        />
        <div style={{ display: 'flex', gap: 5, alignItems: 'center', marginBottom: 6 }}>
          <label style={{ fontSize: 10.5, color: '#94a3b8' }}>GPIO4 In (V)</label>
          <input
            data-testid="wp102-gpio4-v-input"
            type="number"
            step="0.1"
            value={gpio4Voltage}
            onChange={(e) => setGpio4Voltage(e.target.value)}
            style={{ ...inputStyle, width: 52 }}
          />
          <button
            data-testid="wp102-run-mcu-btn"
            disabled={mcuRunning}
            onClick={() => void handleRunMcuFirmware()}
            style={{ ...miniBtn, flex: 1, background: 'var(--ep-accent)', borderColor: 'var(--ep-accent)', color: '#081018', fontWeight: 700, fontFamily: 'var(--ep-font-sans)' }}
          >
            {mcuRunning ? 'Running RV32IM…' : 'Upload & Run Firmware'}
          </button>
          <button
            data-testid="wp102-open-la-btn"
            onClick={() => window.dispatchEvent(new CustomEvent('ep:open-logic-analyzer'))}
            style={miniBtn}
          >
            Logic Analyzer
          </button>
        </div>
        {mcuError && (
          <div data-testid="wp102-mcu-error" className="ep-mono-num" style={{ color: 'var(--ep-err)', fontSize: 10.5, marginBottom: 5 }}>
            {mcuError}
          </div>
        )}
        {mcuReport && mcuReport.faults.length > 0 && (
          <div
            data-testid="wp102-ov-fault"
            className="ep-mono-num"
            style={{
              background: 'var(--ep-err-soft)',
              border: '1px solid var(--ep-err-border)',
              color: 'var(--ep-err)',
              borderRadius: 5,
              padding: '5px 7px',
              fontSize: 10.5,
              marginBottom: 5,
            }}
          >
            {mcuReport.faults.map((f) => f.message).join(' | ')}
          </div>
        )}
        {mcuReport && (
          <div className="ep-mono-num" style={{ fontSize: 10.5 }}>
            <div data-testid="wp102-mcu-telemetry" style={{ color: '#93c5fd', marginBottom: 4 }}>
              ADC0={mcuReport.adcCodes[0]} · PWM0={(mcuReport.pwmChannels[0].dutyRatio * 100).toFixed(0)}% ·
              Echo={mcuReport.timerEchoUs}µs · 1W=0x{mcuReport.onewireLastRx.toString(16).padStart(2, '0')} ·
              I2C=0x{mcuReport.i2cLastRx.toString(16).padStart(2, '0')} ·
              SPI=0x{mcuReport.spiLastRx.toString(16).padStart(2, '0')} ·
              LA={mcuTraceCount} ev
            </div>
            <pre
              data-testid="wp102-serial-monitor"
              style={{
                margin: 0,
                padding: '5px 7px',
                background: '#070c14',
                border: '1px solid #1e293b',
                borderRadius: 4,
                color: '#86efac',
                maxHeight: 68,
                overflowY: 'auto',
                whiteSpace: 'pre-wrap',
              }}
            >
              {mcuReport.serialMonitor || '(serial monitor empty)'}
            </pre>
          </div>
        )}
      </div>
        </>
      )}

      {/* Track 4A: Mixed-Signal Co-Simulation Bridge (AVR / Verilog-2005 RTL -> Analog + Thermal) */}
      {boardTab === 'cosim' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          <MixedSignalCosimPanel supplyV={board.supplyV} />
          <Wave6McuInstrumentsPanel supplyV={board.supplyV} />
        </div>
      )}

      {/* Sensor -> MCU -> Program Logic -> Output + Build-Success % Stress Sweep (WP-10.4) */}
      {boardTab === 'sensors' && (
        <div data-testid="wp104-automation-panel" style={boxStyle}>
        <div style={hdrStyle}>AUTOMATION &amp; BUILD-SUCCESS %</div>
        <div style={{ display: 'flex', gap: 5, marginBottom: 5 }}>
          <select
            data-testid="wp104-scenario-select"
            value={autoScenario}
            onChange={(e) => setAutoScenario(e.target.value as 'ntc_fan_relay' | 'ultrasonic_alarm' | 'ldr_rgb_dimmer')}
            style={{ ...inputStyle, flex: 1 }}
          >
            <option value="ntc_fan_relay">NTC -&gt; MCU ADC -&gt; Cooling Relay</option>
            <option value="ultrasonic_alarm">HC-SR04 -&gt; Echo Timer -&gt; Buzzer</option>
            <option value="ldr_rgb_dimmer">LDR -&gt; MCU ADC -&gt; RGB PWM</option>
          </select>
          <input
            data-testid="wp104-temp-input"
            type="number"
            value={autoTempC}
            onChange={(e) => setAutoTempC(Number(e.target.value) || 25)}
            style={{ ...inputStyle, width: 48 }}
            title="Ambient stress temperature (C)"
          />
        </div>
        <button
          data-testid="wp104-run-automation-btn"
          disabled={autoRunning}
          onClick={() => void handleRunEndToEndAutomation()}
          style={{ ...miniBtn, width: '100%', background: 'var(--ep-ok-soft)', borderColor: 'var(--ep-ok-border)', color: 'var(--ep-ok)', fontWeight: 600, fontFamily: 'var(--ep-font-sans)', marginBottom: 5 }}
        >
          {autoRunning ? 'Running E2E + Monte Carlo Sweep…' : 'Run Sensor -> MCU -> Output + Build-Success %'}
        </button>
        {autoResult && (
          <div data-testid="wp104-automation-result" className="ep-mono-num" style={{ fontSize: 10.5, lineHeight: 1.45 }}>
            <div style={{ color: '#bae6fd' }}>1. Sensor: {autoResult.sensorReadout}</div>
            <div style={{ color: '#86efac' }}>2. MCU Logic: {autoResult.mcuSerial}</div>
            <div style={{ color: '#fde68a' }}>3. Output: {autoResult.actuatorReadout}</div>
            <div data-testid="wp104-build-success" style={{ color: '#5eead4', fontWeight: 700, marginTop: 2 }}>
              <div data-testid="build-success-epistemic-bundle">
                4. Build-Success: {autoResult.buildSuccessPct.toFixed(1)}% [Wilson 95% CI {autoResult.wilsonLowerPct.toFixed(1)}%–{autoResult.wilsonUpperPct.toFixed(1)}%, n={autoResult.totalTrials}] · MODEL_PREDICTED_PRE_HARDWARE · {getPhysicsTransparencySpec('board').unmodeledRisks.length} unmodeled risk(s)
              </div>
            </div>
          </div>
        )}
      </div>
      )}

      {/* Placed Components List */}
      {boardTab === 'system' && (<><HierarchicalPcbSystemPanel /><V3PcbEnginesPanel /></>)}

      {boardTab === 'netlist' && (
        <>
          <SpiceAnalogPanel boardNetlist={netlist} supplyV={board.supplyV} />
<div style={boxStyle}>
        <div style={hdrStyle}>PLACED COMPONENTS ({board.components.length}) &amp; JUMPERS ({board.jumpers.length})</div>
        {board.components.map((c) => {
          const br = branches[c.id];
          return (
            <div
              key={c.id}
              data-testid={`wp101-part-${c.id}`}
              style={{
                display: 'flex',
                justifyContent: 'space-between',
                alignItems: 'center',
                borderTop: '1px solid var(--ep-border-hairline)',
                padding: '3px 0',
                fontFamily: 'var(--ep-font-mono)',
                fontVariantNumeric: 'tabular-nums',
                fontSize: 10.5,
              }}
            >
              <span>
                <b>{c.label}</b> [{c.pinA}→{c.pinB}] · {(br?.currentMa ?? 0).toFixed(2)} mA
              </span>
              <span style={{ display: 'flex', gap: 3 }}>
                <button onClick={() => handleRotateComponent(c.id)} style={tinyBtn} title="Rotate 90°">↻</button>
                <button onClick={() => handleRemoveComponent(c.id)} style={tinyBtn} title="Remove">✕</button>
              </span>
            </div>
          );
        })}
      </div>
        </>
      )}
    </div>
  );
}

const boxStyle: React.CSSProperties = {
  background: 'var(--ep-bg-elevated)',
  border: '1px solid var(--ep-border-hairline)',
  borderRadius: 6,
  padding: '8px 10px',
  marginBottom: 8,
};
const hdrStyle: React.CSSProperties = {
  fontSize: 10,
  fontWeight: 600,
  color: 'var(--ep-text-secondary)',
  letterSpacing: '0.05em',
  marginBottom: 6,
};
const inputStyle: React.CSSProperties = {
  background: 'var(--ep-bg-input)',
  color: 'var(--ep-text-primary)',
  border: '1px solid var(--ep-border-strong)',
  borderRadius: 4,
  padding: '3px 6px',
  fontSize: 11,
  fontFamily: 'var(--ep-font-mono)',
  fontVariantNumeric: 'tabular-nums',
};
const miniBtn: React.CSSProperties = {
  background: 'var(--ep-bg-elevated)',
  color: 'var(--ep-text-primary)',
  border: '1px solid var(--ep-border-strong)',
  borderRadius: 4,
  padding: '3px 7px',
  fontSize: 11,
  cursor: 'pointer',
};
const tinyBtn: React.CSSProperties = {
  background: 'transparent',
  color: 'var(--ep-text-secondary)',
  border: '1px solid var(--ep-border-hairline)',
  borderRadius: 4,
  padding: '0 5px',
  fontSize: 10,
  cursor: 'pointer',
};
