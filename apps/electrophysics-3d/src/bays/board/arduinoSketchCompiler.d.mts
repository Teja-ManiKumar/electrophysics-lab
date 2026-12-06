export interface BuiltinArduinoCompileResult {
  ok: boolean;
  toolchain: string;
  intelHex: string | null;
  wordCount: number;
  statementsCompiled: number;
  diagnostics: string[];
}

export const DEFAULT_ARDUINO_SKETCH: string;
export function compileArduinoSketchToHex(source: string): BuiltinArduinoCompileResult;