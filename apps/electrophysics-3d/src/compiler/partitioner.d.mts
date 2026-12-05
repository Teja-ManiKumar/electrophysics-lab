export type SolverDomain = 'analog' | 'digital' | 'mcu' | 'coupled' | 'unknown';

export interface GraphPortSpec {
  name: string;
  direction?: 'input' | 'output' | 'bidir';
}

export interface GraphComponent {
  id: string;
  kind: string;
  ports: Array<string | GraphPortSpec>;
  params?: Record<string, unknown>;
}

export interface GraphWire {
  fromComponent: string;
  fromPort: string;
  toComponent: string;
  toPort: string;
}

export interface MultiDomainGraph {
  components: GraphComponent[];
  wires: GraphWire[];
}

export interface PartitionNet {
  id: string;
  pins: string[];
  domains: SolverDomain[];
}

export interface InjectedBridge {
  kind: 'dac' | 'adc';
  componentId: string;
  port: string;
  analogNet: string;
  vddNet: string;
  vssNet: string;
  radix: string;
  rOnOhm: number;
  cPinF: number;
}

export interface PartitionDiagnostic {
  severity: 'error' | 'warning';
  code: string;
  message: string;
}

export interface PartitionResult {
  ok: boolean;
  islands: {
    analog: string[];
    digital: string[];
    mcu: string[];
    coupled: string[];
  };
  nets: PartitionNet[];
  bridges: InjectedBridge[];
  diagnostics: PartitionDiagnostic[];
  provenanceSha256: string;
}

export function classifyDomain(kind: string): SolverDomain;
export function partitionMultiDomainNetlist(graph: MultiDomainGraph): PartitionResult;