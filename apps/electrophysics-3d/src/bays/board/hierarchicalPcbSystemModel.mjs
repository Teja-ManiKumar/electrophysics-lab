/**
 * Wave 8B (#180 / audit Sec. 6) — Full Hierarchical Multi-Sheet Schematic,
 * Custom Symbol/Footprint, Arbitrary Polygon/N-Layer Stackup, Diff-Pair Meander &
 * Multi-Board System Assembly Preset Library and Fail-Closed Validators.
 */

export const HIERARCHICAL_PCB_PRESETS = Object.freeze({
  usb_6layer_l_board: {
    id: 'usb_6layer_l_board',
    title: '6-Layer L-Shaped USB-HS Board + Hierarchical Power Sheet',
    description: '2-sheet schematic with custom symbol/footprint, L-polygon with mounting hole, 6-layer stackup, 90-ohm USB diff-pair meander, and 2-board enclosure.',
    request: {
      rootSheetId: 'top',
      sheets: [
        {
          id: 'top',
          title: 'Top Compute Board',
          ports: [],
          components: [
            {
              refdes: 'J1',
              symbolId: 'usb_conn',
              footprintId: 'fp_usbc',
              value: 'USB-C_RECEPTACLE',
              pinNets: { '1': 'GND', '2': 'USB_DP', '3': 'USB_DM', '4': 'VBUS_5V' },
            },
            {
              refdes: 'U1',
              symbolId: 'mcu_hs',
              footprintId: 'fp_qfn16',
              value: 'EP-MCU32',
              pinNets: { '1': '3V3', '2': 'GND', '3': 'USB_DP', '4': 'USB_DM' },
            },
          ],
          subsheets: [
            {
              instanceName: 'U_PWR',
              sheetId: 'pwr_ldo',
              portMap: { VIN: 'VBUS_5V', VOUT: '3V3' },
            },
          ],
        },
        {
          id: 'pwr_ldo',
          title: '3.3V Low-Noise LDO Sub-Sheet',
          ports: ['VIN', 'VOUT'],
          components: [
            {
              refdes: 'U_REG',
              symbolId: 'ldo3',
              footprintId: 'fp_sot23',
              value: 'AP2112K-3.3',
              pinNets: { '1': 'VIN', '2': 'GND', '3': 'VOUT' },
            },
            {
              refdes: 'C_OUT',
              symbolId: 'cap2',
              footprintId: 'fp_0603',
              value: '10uF',
              pinNets: { '1': 'VOUT', '2': 'GND' },
            },
          ],
          subsheets: [],
        },
      ],
      symbols: [
        {
          id: 'ldo3',
          name: 'LDO_3PIN',
          pins: [
            { number: '1', name: 'VIN', direction: 'power', xMm: 0, yMm: 0 },
            { number: '2', name: 'GND', direction: 'power', xMm: 0, yMm: 5 },
            { number: '3', name: 'VOUT', direction: 'power', xMm: 10, yMm: 0 },
          ],
        },
        {
          id: 'cap2',
          name: 'CAP_NP',
          pins: [
            { number: '1', name: 'P1', direction: 'passive', xMm: 0, yMm: 0 },
            { number: '2', name: 'P2', direction: 'passive', xMm: 0, yMm: 5 },
          ],
        },
      ],
      footprints: [
        {
          id: 'fp_usbc',
          name: 'USB_C_CUSTOM_6L',
          courtyardWMm: 9.2,
          courtyardHMm: 7.6,
          pads: [
            { number: '1', xMm: -1.5, yMm: 0.0, wMm: 0.45, hMm: 1.2, drillMm: 0.0, layer: 'F.Cu' },
            { number: '2', xMm: -0.5, yMm: 0.0, wMm: 0.45, hMm: 1.2, drillMm: 0.0, layer: 'F.Cu' },
            { number: '3', xMm: 0.5, yMm: 0.0, wMm: 0.45, hMm: 1.2, drillMm: 0.0, layer: 'F.Cu' },
            { number: '4', xMm: 1.5, yMm: 0.0, wMm: 0.45, hMm: 1.2, drillMm: 0.0, layer: 'F.Cu' },
          ],
        },
        {
          id: 'fp_sot23',
          name: 'SOT23_3_CUSTOM',
          courtyardWMm: 3.4,
          courtyardHMm: 3.0,
          pads: [
            { number: '1', xMm: -0.95, yMm: -1.1, wMm: 0.6, hMm: 0.7, drillMm: 0.0, layer: 'F.Cu' },
            { number: '2', xMm: 0.95, yMm: -1.1, wMm: 0.6, hMm: 0.7, drillMm: 0.0, layer: 'F.Cu' },
            { number: '3', xMm: 0.0, yMm: 1.1, wMm: 0.6, hMm: 0.7, drillMm: 0.0, layer: 'F.Cu' },
          ],
        },
      ],
      outline: {
        verticesMm: [[0, 0], [65, 0], [65, 25], [35, 25], [35, 45], [0, 45]],
        cutoutCircles: [[5, 5, 1.6], [60, 5, 1.6]],
      },
      stackup: [
        { name: 'F.Cu', kind: 'copper', thicknessUm: 35.0, er: 1.0, tanDelta: 0.0 },
        { name: 'PP1', kind: 'dielectric', thicknessUm: 110.0, er: 4.1, tanDelta: 0.015 },
        { name: 'In1.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
        { name: 'Core1', kind: 'dielectric', thicknessUm: 480.0, er: 4.3, tanDelta: 0.018 },
        { name: 'In2.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
        { name: 'PP2', kind: 'dielectric', thicknessUm: 200.0, er: 4.1, tanDelta: 0.015 },
        { name: 'In3.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
        { name: 'Core2', kind: 'dielectric', thicknessUm: 480.0, er: 4.3, tanDelta: 0.018 },
        { name: 'In4.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
        { name: 'PP3', kind: 'dielectric', thicknessUm: 110.0, er: 4.1, tanDelta: 0.015 },
        { name: 'B.Cu', kind: 'copper', thicknessUm: 35.0, er: 1.0, tanDelta: 0.0 },
      ],
      diffPairRoutes: [
        {
          id: 'USB_HS_PAIR',
          netP: 'USB_DP',
          netN: 'USB_DM',
          layerName: 'F.Cu',
          startMm: [6.0, 12.0],
          endMm: [46.0, 12.0],
          traceWidthMm: 0.16,
          gapMm: 0.16,
          targetLengthMm: 48.0,
          maxSkewMm: 0.15,
        },
      ],
      systemAssembly: {
        enclosureInnerMm: [120.0, 80.0, 30.0],
        boards: [
          { boardId: 'main_pcb', offsetMm: [4.0, 4.0, 2.0], sizeMm: [65.0, 45.0, 1.6], powerW: 4.2 },
          { boardId: 'io_daughter', offsetMm: [74.0, 4.0, 2.0], sizeMm: [40.0, 40.0, 1.6], powerW: 1.8 },
        ],
        interconnects: [
          { id: 'HARNESS_5V', fromBoard: 'main_pcb', toBoard: 'io_daughter', lengthMm: 90.0, awg: 22, currentA: 1.6 },
        ],
      },
    },
  },
  dual_channel_8layer_backplane: {
    id: 'dual_channel_8layer_backplane',
    title: '8-Layer Dual-Channel Sensor Array + Replicated Sub-Sheets',
    description: 'Reuses one AFE sub-sheet twice (CH_A, CH_B) across an 8-layer stackup with dual length-matched LVDS pairs.',
    request: {
      rootSheetId: 'backplane',
      sheets: [
        {
          id: 'backplane',
          title: 'Backplane Top',
          ports: [],
          components: [],
          subsheets: [
            { instanceName: 'CH_A', sheetId: 'afe_ch', portMap: { OUT_P: 'LVDS0_P', OUT_N: 'LVDS0_N' } },
            { instanceName: 'CH_B', sheetId: 'afe_ch', portMap: { OUT_P: 'LVDS1_P', OUT_N: 'LVDS1_N' } },
          ],
        },
        {
          id: 'afe_ch',
          title: 'Differential AFE Channel',
          ports: ['OUT_P', 'OUT_N'],
          components: [
            {
              refdes: 'R_TERM',
              symbolId: 'res2',
              footprintId: 'fp_0402',
              value: '100R',
              pinNets: { '1': 'OUT_P', '2': 'OUT_N' },
            },
            {
              refdes: 'C_BYP',
              symbolId: 'res2',
              footprintId: 'fp_0402',
              value: '100nF',
              pinNets: { '1': '3V3', '2': 'GND' },
            },
          ],
          subsheets: [],
        },
      ],
      symbols: [
        {
          id: 'res2',
          name: 'TWO_PIN',
          pins: [
            { number: '1', name: 'A', direction: 'passive', xMm: 0, yMm: 0 },
            { number: '2', name: 'B', direction: 'passive', xMm: 5, yMm: 0 },
          ],
        },
      ],
      footprints: [
        {
          id: 'fp_0402',
          name: 'R_0402_CUSTOM',
          courtyardWMm: 1.8,
          courtyardHMm: 1.0,
          pads: [
            { number: '1', xMm: -0.5, yMm: 0, wMm: 0.55, hMm: 0.6, drillMm: 0.0, layer: 'F.Cu' },
            { number: '2', xMm: 0.5, yMm: 0, wMm: 0.55, hMm: 0.6, drillMm: 0.0, layer: 'F.Cu' },
          ],
        },
      ],
      outline: {
        verticesMm: [[0, 0], [80, 0], [80, 50], [0, 50]],
        cutoutCircles: [[4, 4, 1.5], [76, 4, 1.5], [76, 46, 1.5], [4, 46, 1.5]],
      },
      stackup: [
        { name: 'F.Cu', kind: 'copper', thicknessUm: 35.0, er: 1.0, tanDelta: 0.0 },
        { name: 'D1', kind: 'dielectric', thicknessUm: 100.0, er: 3.8, tanDelta: 0.012 },
        { name: 'In1.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
        { name: 'D2', kind: 'dielectric', thicknessUm: 200.0, er: 3.9, tanDelta: 0.012 },
        { name: 'In2.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
        { name: 'D3', kind: 'dielectric', thicknessUm: 200.0, er: 3.9, tanDelta: 0.012 },
        { name: 'In3.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
        { name: 'D4', kind: 'dielectric', thicknessUm: 300.0, er: 4.0, tanDelta: 0.014 },
        { name: 'In4.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
        { name: 'D5', kind: 'dielectric', thicknessUm: 200.0, er: 3.9, tanDelta: 0.012 },
        { name: 'In5.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
        { name: 'D6', kind: 'dielectric', thicknessUm: 200.0, er: 3.9, tanDelta: 0.012 },
        { name: 'In6.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
        { name: 'D7', kind: 'dielectric', thicknessUm: 100.0, er: 3.8, tanDelta: 0.012 },
        { name: 'B.Cu', kind: 'copper', thicknessUm: 35.0, er: 1.0, tanDelta: 0.0 },
      ],
      diffPairRoutes: [
        {
          id: 'LVDS_CH0',
          netP: 'LVDS0_P',
          netN: 'LVDS0_N',
          layerName: 'F.Cu',
          startMm: [10.0, 15.0],
          endMm: [60.0, 15.0],
          traceWidthMm: 0.14,
          gapMm: 0.16,
          targetLengthMm: 58.0,
          maxSkewMm: 0.15,
        },
        {
          id: 'LVDS_CH1',
          netP: 'LVDS1_P',
          netN: 'LVDS1_N',
          layerName: 'F.Cu',
          startMm: [10.0, 35.0],
          endMm: [60.0, 35.0],
          traceWidthMm: 0.14,
          gapMm: 0.16,
          targetLengthMm: 58.0,
          maxSkewMm: 0.15,
        },
      ],
      systemAssembly: {
        enclosureInnerMm: [100.0, 70.0, 40.0],
        boards: [
          { boardId: 'backplane_8l', offsetMm: [10.0, 10.0, 4.0], sizeMm: [80.0, 50.0, 1.6], powerW: 6.0 },
          { boardId: 'psu_module', offsetMm: [10.0, 10.0, 18.0], sizeMm: [40.0, 30.0, 10.0], powerW: 2.5 },
        ],
        interconnects: [
          { id: 'BUS_12V', fromBoard: 'psu_module', toBoard: 'backplane_8l', lengthMm: 45.0, awg: 18, currentA: 3.0 },
        ],
      },
    },
  },
});

export function validateHierarchicalPcbDraft(req) {
  const errors = [];
  if (!req || typeof req !== 'object') {
    return { valid: false, errors: ['Missing hierarchical PCB system request'] };
  }
  if (!req.rootSheetId || !String(req.rootSheetId).trim()) {
    errors.push('rootSheetId must be non-empty');
  }
  if (!Array.isArray(req.sheets) || req.sheets.length === 0) {
    errors.push('At least one hierarchical sheet is required');
  } else {
    const ids = new Set(req.sheets.map((s) => s.id));
    if (!ids.has(req.rootSheetId)) {
      errors.push(`rootSheetId '${req.rootSheetId}' not found in sheets`);
    }
  }
  if (!req.outline || !Array.isArray(req.outline.verticesMm) || req.outline.verticesMm.length < 3) {
    errors.push('Board outline requires at least 3 polygon vertices');
  }
  const copperCount = (req.stackup || []).filter((l) => String(l.kind || '').toLowerCase() === 'copper').length;
  if (copperCount < 2 || copperCount > 16 || copperCount % 2 !== 0) {
    errors.push(`Stackup must have an even copper layer count in 2..16 (got ${copperCount})`);
  }
  return { valid: errors.length === 0, errors };
}