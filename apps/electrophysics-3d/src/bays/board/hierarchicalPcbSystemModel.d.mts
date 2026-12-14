export interface HierarchicalPcbSystemDraft {
  rootSheetId: string;
  sheets: Array<{
    id: string;
    title: string;
    ports: string[];
    components: Array<{
      refdes: string;
      symbolId: string;
      footprintId?: string | null;
      value: string;
      pinNets: Record<string, string>;
    }>;
    subsheets: Array<{
      instanceName: string;
      sheetId: string;
      portMap: Record<string, string>;
    }>;
  }>;
  symbols: Array<{
    id: string;
    name: string;
    pins: Array<{
      number: string;
      name: string;
      direction: string;
      xMm: number;
      yMm: number;
    }>;
  }>;
  footprints: Array<{
    id: string;
    name: string;
    courtyardWMm: number;
    courtyardHMm: number;
    pads: Array<{
      number: string;
      xMm: number;
      yMm: number;
      wMm: number;
      hMm: number;
      drillMm: number;
      layer: string;
    }>;
  }>;
  outline: {
    verticesMm: Array<[number, number]>;
    cutoutCircles: Array<[number, number, number]>;
  };
  stackup: Array<{
    name: string;
    kind: string;
    thicknessUm: number;
    er: number;
    tanDelta: number;
  }>;
  diffPairRoutes: Array<{
    id: string;
    netP: string;
    netN: string;
    layerName: string;
    startMm: [number, number];
    endMm: [number, number];
    traceWidthMm: number;
    gapMm: number;
    targetLengthMm: number;
    maxSkewMm: number;
  }>;
  systemAssembly: {
    enclosureInnerMm: [number, number, number];
    boards: Array<{
      boardId: string;
      offsetMm: [number, number, number];
      sizeMm: [number, number, number];
      powerW: number;
    }>;
    interconnects: Array<{
      id: string;
      fromBoard: string;
      toBoard: string;
      lengthMm: number;
      awg: number;
      currentA: number;
    }>;
  } | null;
}

export interface HierarchicalPcbPreset {
  id: string;
  title: string;
  description: string;
  request: HierarchicalPcbSystemDraft;
}

export const HIERARCHICAL_PCB_PRESETS: Readonly<Record<string, HierarchicalPcbPreset>>;

export function validateHierarchicalPcbDraft(req: HierarchicalPcbSystemDraft): {
  valid: boolean;
  errors: string[];
};