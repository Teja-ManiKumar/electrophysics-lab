export interface ArduinoCompileOptions {
  continuousLoop?: boolean;
  files?: Record<string, string>;
  mainFile?: string;
}

export interface ArduinoProjectResolveResult {
  ok: boolean;
  flattenedSource: string;
  resolvedFiles: string[];
  systemIncludes: string[];
  diagnostics: string[];
}

export interface ArduinoCompileResult {
  ok: boolean;
  toolchain: string;
  intelHex: string | null;
  wordCount: number;
  statementsCompiled: number;
  continuousLoop?: boolean;
  loopEntryPc?: number;
  resolvedFiles?: string[];
  systemIncludes?: string[];
  flattenedSource?: string;
  diagnostics: string[];
}

export interface ArduinoLocalBridge {
  compileArduinoSketch?: (
    source: string,
    opts?: { files?: Record<string, string> }
  ) => Promise<{
    available?: boolean;
    ok?: boolean;
    toolchain?: string;
    intelHex?: string | null;
    wordCount?: number;
    statementsCompiled?: number;
    diagnostics?: string[];
    error?: string;
  }>;
}

export interface ArduinoBridgeCompileOptions extends ArduinoCompileOptions {
  bridge?: ArduinoLocalBridge | null;
  preferLocalAvrGcc?: boolean;
  requireLocalAvrGcc?: boolean;
}

export declare const DEFAULT_ARDUINO_SKETCH: string;
export declare const SUPPORTED_ARDUINO_SYSTEM_INCLUDES: readonly string[];

export declare function resolveArduinoProjectSources(
  mainSource: string,
  projectFiles?: Record<string, string>,
  options?: { mainFile?: string }
): ArduinoProjectResolveResult;

export declare function compileArduinoSketchToHex(
  source: string,
  options?: ArduinoCompileOptions
): ArduinoCompileResult;

export declare function compileArduinoWithLocalBridge(
  source: string,
  options?: ArduinoBridgeCompileOptions
): Promise<ArduinoCompileResult>;