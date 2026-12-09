export interface SchematicPoint {
  x: number;
  y: number;
}

export interface SchematicNetComp {
  id: string;
  kind: string;
  label: string;
  valueOhm?: number;
  pinA?: string;
  pinB?: string;
  netA: string;
  netB: string;
}

export interface OrthogonalNetWire {
  id: string;
  net: string;
  path: string;
  color: string;
}

export declare const SCHEMATIC_GRID: number;
export declare function snapSchematic(val: number, grid?: number): number;
export declare function defaultSchematicPosition(idx: number): SchematicPoint;
export declare function buildOrthogonalWirePath(x1: number, y1: number, x2: number, y2: number): string;
export declare function computeSchematicNetWires(
  components: readonly SchematicNetComp[],
  positions: Record<string, SchematicPoint>
): OrthogonalNetWire[];
export declare function buildSchematicErcPayload(
  components: readonly SchematicNetComp[],
  supplyV: number
): {
  kind: 'schematicErc';
  supplyV: number;
  components: Array<{
    id: string;
    kind: string;
    label: string;
    valueOhm?: number;
    netA: string;
    netB: string;
  }>;
};