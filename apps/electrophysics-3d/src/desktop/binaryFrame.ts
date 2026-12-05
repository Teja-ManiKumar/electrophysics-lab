/**
 * Phase 3B — Zero-copy little-endian `EPWF` binary waveform decoder.
 * Matches `crates/ep-kernel/src/binary_frame.rs` byte-for-byte.
 */

export const EPWF_MAGIC = 0x45505746; // "EPWF"
export const EPWF_VERSION = 1;
export const EPWF_HEADER_BYTES = 16;

export interface EpwfDecoded {
  version: number;
  numChannels: number;
  numSamples: number;
  timestampsPs: Float64Array;
  channels: Float32Array[];
}

export function decodeEpwf(buffer: ArrayBuffer): EpwfDecoded {
  if (buffer.byteLength < EPWF_HEADER_BYTES) {
    throw new Error(`EPWF buffer too short (${buffer.byteLength} bytes)`);
  }
  const view = new DataView(buffer);
  const magic = view.getUint32(0, true);
  if (magic !== EPWF_MAGIC) {
    throw new Error(`Invalid EPWF magic 0x${magic.toString(16)}`);
  }
  const version = view.getUint32(4, true);
  if (version !== EPWF_VERSION) {
    throw new Error(`Unsupported EPWF version ${version}`);
  }
  const numChannels = view.getUint32(8, true);
  const numSamples = view.getUint32(12, true);
  const expectedBytes = EPWF_HEADER_BYTES + numSamples * 8 + numChannels * numSamples * 4;
  if (buffer.byteLength !== expectedBytes) {
    throw new Error(`EPWF byte length mismatch: got ${buffer.byteLength}, expected ${expectedBytes}`);
  }

  let offset = EPWF_HEADER_BYTES;
  const timestampsPs = new Float64Array(buffer, offset, numSamples);
  offset += numSamples * 8;

  const channels: Float32Array[] = [];
  for (let c = 0; c < numChannels; c += 1) {
    channels.push(new Float32Array(buffer, offset, numSamples));
    offset += numSamples * 4;
  }

  return { version, numChannels, numSamples, timestampsPs, channels };
}