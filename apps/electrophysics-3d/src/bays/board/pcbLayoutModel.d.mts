export type CopperLayerId = 'FCu' | 'In1Cu' | 'In2Cu' | 'BCu';

export interface LocalPad {
  pin: string;
  kind: 'Smd' | 'ThroughHole';
  shape: 'Circle' | 'Rect' | 'Oval';
  x_mm: number;
  y_mm: number;
  width_mm: number;
  height_mm: number;
  drill_mm: number;
}

export interface SilkLine {
  x1_mm: number;
  y1_mm: number;
  x2_mm: number;
  y2_mm: number;
}

export interface PlacedFootprint {
  uuid?: string;
  refdes: string;
  value: string;
  mpn: string;
  package: string;
  x_mm: number;
  y_mm: number;
  rotation_deg: number;
  bottom_side: boolean;
  courtyard_w_mm: number;
  courtyard_h_mm: number;
  local_pads: LocalPad[];
  local_silk: SilkLine[];
  pin_nets: Record<string, string>;
}

export interface AbsolutePad extends LocalPad {
  refdes: string;
  net: string;
  bottom_side: boolean;
}

export interface TraceSegment {
  uuid?: string;
  id: string;
  net: string;
  layer: CopperLayerId;
  x1_mm: number;
  y1_mm: number;
  x2_mm: number;
  y2_mm: number;
  width_mm: number;
  is_power_net: boolean;
  max_voltage_v: number;
}

export interface PcbVia {
  uuid?: string;
  id: string;
  net: string;
  x_mm: number;
  y_mm: number;
  drill_mm: number;
  pad_diameter_mm: number;
}

export interface CopperPour {
  uuid?: string;
  id: string;
  net: string;
  layer: CopperLayerId;
  x0_mm: number;
  y0_mm: number;
  x1_mm: number;
  y1_mm: number;
  clearance_mm: number;
  thermal_spoke_width_mm: number;
  thermal_gap_mm: number;
  solid_connect: boolean;
}

export interface PcbAssembly {
  board: {
    name: string;
    width_mm: number;
    height_mm: number;
    stackup: Record<string, unknown> & { layer_count: number; name: string };
    segments: TraceSegment[];
    vias: PcbVia[];
  };
  footprints: PlacedFootprint[];
  pours: CopperPour[];
}

export declare const PCB_NET_CLASSES: readonly {
  id: string;
  label: string;
  widthMm: number;
  clearanceMm: number;
  viaDiamMm: number;
  viaDrillMm: number;
  isPower: boolean;
}[];

export declare const PCB_PACKAGE_CATALOG: readonly {
  id: string;
  label: string;
  defaultVal: string;
  defaultMpn: string;
  prefix: string;
}[];

export declare function createPlacedFootprint(args: {
  uuid?: string;
  refdes: string;
  value: string;
  mpn: string;
  pkg: string;
  xMm: number;
  yMm: number;
  rotationDeg?: number;
  bottomSide?: boolean;
  pinNets?: Record<string, string>;
}): PlacedFootprint;

export declare function getAbsolutePads(fp: PlacedFootprint): AbsolutePad[];
export declare function makeStackup(layerCount?: number): Record<string, unknown> & { layer_count: number; name: string };
export declare function makeGroundPour(id: string, net: string, layer: CopperLayerId, widthMm: number, heightMm: number, insetMm?: number): CopperPour;
export declare function createUsbMcu4LayerPreset(): PcbAssembly;
export declare function buildPcbFromSchematicNetlist(netlist: unknown, boardName?: string): PcbAssembly;

export declare function canonicalPcbJson(value: unknown): string;
export declare function computePcbRevisionHash(assembly: PcbAssembly | Record<string, unknown> | null | undefined): string;
export declare function nextUniqueRefdes(footprints: ReadonlyArray<{ refdes: string }>, prefix: string): string;
export declare function deriveNetMaxVoltageV(netName: string, assembly?: PcbAssembly | null, supplyV?: number, simulatedNetVoltages?: Record<string, number> | null): number;

export declare const PCB_MAX_SUPPORTED_STANDARD_FR4_VOLTAGE_V: number;
export declare function createCadUuid(prefix?: string): string;
export declare function ensurePcbUuids(assembly: PcbAssembly): PcbAssembly;
export declare function renameFootprintRefdes(footprints: PlacedFootprint[], targetUuid: string, nextRefdes: string): PlacedFootprint[];
export declare function deriveNetVoltageEnvelope(
  netName: string,
  assembly?: PcbAssembly | null,
  supplyV?: number,
  simulatedNetVoltages?: Record<string, number> | null
): { maxVoltageV: number; source: string; unsupportedOvervoltage: boolean };
export declare function createPcbManufactureRevisionGuard(initialAssembly: PcbAssembly): {
  getCurrentRevision(): string;
  getCachedFab(): (Record<string, unknown> & { boardRevision: string }) | null;
  onBoardMutated(nextAssembly: PcbAssembly): string;
  beginRequest(targetAssembly: PcbAssembly): { reqId: number; targetRevision: string };
  commitResult(reqId: number, targetRevision: string, fabPayload: Record<string, unknown>): { accepted: boolean; reason: string | null };
  recordFailure(reqId: number, targetRevision: string): void;
  canExportZip(assembly: PcbAssembly): boolean;
};

export declare function customIcToPcbFootprint(
  pkg: Record<string, any>,
  opts?: { refdes?: string; xMm?: number; yMm?: number; rotationDeg?: number; pinNetOverrides?: Record<string, string> },
): PcbPlacedFootprint;

export declare function placeCustomIcOnPcb(
  assembly: PcbAssembly | null | undefined,
  pkg: Record<string, any>,
  opts?: { refdes?: string; xMm?: number; yMm?: number; rotationDeg?: number; pinNetOverrides?: Record<string, string> },
): PcbAssembly;