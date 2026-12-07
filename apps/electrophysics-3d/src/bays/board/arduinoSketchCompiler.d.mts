export interface ArduinoCompileOptions {
  continuousLoop?: boolean;
}

export interface ArduinoCompileResult {
  ok: boolean;
  toolchain: string;
  intelHex: string | null;
  wordCount: number;
  statementsCompiled: number;
  continuousLoop?: boolean;
  loopEntryPc?: number;
  diagnostics: string[];
}

export declare const DEFAULT_ARDUINO_SKETCH: string;
export declare function compileArduinoSketchToHex(
  source: string,
  options?: ArduinoCompileOptions
): ArduinoCompileResult;