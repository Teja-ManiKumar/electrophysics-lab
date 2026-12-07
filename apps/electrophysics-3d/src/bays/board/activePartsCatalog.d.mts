export type ActivePartKind =
  | 'diode'
  | 'zener'
  | 'bjt_npn'
  | 'bjt_pnp'
  | 'opamp'
  | 'timer555'
  | 'shift_74hc595'
  | 'reg_7805'
  | 'display_7seg'
  | 'display_oled';

export interface ActivePartSpec {
  readonly id: ActivePartKind;
  readonly category: 'semiconductor' | 'ic' | 'display';
  readonly name: string;
  readonly spec: string;
  readonly package: string;
  readonly pins: readonly string[];
  readonly spiceKind: string;
  readonly kernelModel: string;
  readonly tags: string;
}

export declare const ACTIVE_PARTS_CATALOG: readonly ActivePartSpec[];
export declare function findActivePart(id: string): ActivePartSpec | null;