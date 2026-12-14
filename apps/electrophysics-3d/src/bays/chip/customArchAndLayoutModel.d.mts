export interface CustomOpDraft {
  mnemonic: string;
  opcode: number;
  semantics: string;
  latencyCycles: number;
}

export interface DieBlockDraft {
  id: string;
  kind: string;
  xMm: number;
  yMm: number;
  wMm: number;
  hMm: number;
  powerMw: number;
}

export interface BlankChipFloorplanDraft {
  dieWMm: number;
  dieHMm: number;
  blocks: DieBlockDraft[];
}

export interface CustomArchDraft {
  isa: {
    name: string;
    wordBits: number;
    regCount: number;
    r0HardwiredZero: boolean;
    pipelineStages: number;
    forwarding: boolean;
    ramWords: number;
    vddV: number;
    clockHz: number;
    cEffFPerOp: number;
    instructions: CustomOpDraft[];
  };
  assembly: string;
  maxCycles: number;
  breakpoints: number[];
  floorplan: BlankChipFloorplanDraft | null;
}

export interface CustomArchPreset {
  id: string;
  title: string;
  description: string;
  request: CustomArchDraft;
}

export interface FreeformDeviceDraft {
  name: string;
  channel: 'NMOS' | 'PMOS';
  gate: string;
  src: string;
  drn: string;
  wNm: number;
  lNm: number;
}

export interface FreeformRectDraft {
  layer: string;
  rect: { x0: number; y0: number; x1: number; y1: number };
}

export interface FreeformLabelDraft {
  layer: string;
  xNm: number;
  yNm: number;
  text: string;
}

export interface FreeformLayoutDraft {
  cellName: string;
  ports: string[];
  devices: FreeformDeviceDraft[];
  extraRects: FreeformRectDraft[];
  extraLabels: FreeformLabelDraft[];
}

export interface FreeformLayoutPreset {
  id: string;
  title: string;
  description: string;
  request: FreeformLayoutDraft;
}

export const SUPPORTED_OP_SEMANTICS: readonly string[];
export const CUSTOM_ARCH_PRESETS: Readonly<Record<string, CustomArchPreset>>;
export const FREEFORM_LAYOUT_PRESETS: Readonly<Record<string, FreeformLayoutPreset>>;

export function validateCustomArchDraft(req: CustomArchDraft): {
  valid: boolean;
  errors: string[];
};

export function validateFreeformLayoutDraft(req: FreeformLayoutDraft): {
  valid: boolean;
  errors: string[];
};