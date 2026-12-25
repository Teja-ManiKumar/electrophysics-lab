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
export const EPWF_CHUNK_MAGIC = 0x45505743; // "EPWC"
export const EPWF_CHUNK_VERSION = 2;
export const EPWF_CHUNK_HEADER_BYTES = 72;
export const EPWF_FLAG_FINAL = 0x01;
export const EPWF_FLAG_CANCELED = 0x02;
export const EPWF_FLAG_CHECKPOINT = 0x04;

export interface EpwfChunkHeader {
  version: number;
  jobId: bigint;
  seq: number;
  progress01: number;
  residualNorm: number;
  flags: number;
  payloadLen: number;
  payloadSha256Hex: string;
}

export interface EpwfChunkDecoded {
  header: EpwfChunkHeader;
  payload: Uint8Array;
  waveform: EpwfDecoded | null;
}

export function decodeEpwfChunk(buffer: ArrayBuffer): EpwfChunkDecoded {
  if (buffer.byteLength < EPWF_CHUNK_HEADER_BYTES) {
    throw new Error(`EPWC chunk too short (${buffer.byteLength} bytes)`);
  }
  const view = new DataView(buffer);
  const magic = view.getUint32(0, true);
  if (magic !== EPWF_CHUNK_MAGIC) {
    throw new Error(`Invalid EPWC magic 0x${magic.toString(16)}`);
  }
  const version = view.getUint32(4, true);
  if (version !== EPWF_CHUNK_VERSION) {
    throw new Error(`Unsupported EPWC version ${version}`);
  }
  const jobId = view.getBigUint64(8, true);
  const seq = view.getUint32(16, true);
  const progress01 = view.getFloat32(20, true);
  const residualNorm = view.getFloat64(24, true);
  const flags = view.getUint32(32, true);
  const payloadLen = view.getUint32(36, true);

  if (buffer.byteLength !== EPWF_CHUNK_HEADER_BYTES + payloadLen) {
    throw new Error(
      `EPWC chunk length mismatch: got ${buffer.byteLength}, expected ${EPWF_CHUNK_HEADER_BYTES + payloadLen}`,
    );
  }
  const hashBytes = new Uint8Array(buffer, 40, 32);
  let payloadSha256Hex = '';
  for (let i = 0; i < 32; i += 1) {
    payloadSha256Hex += hashBytes[i].toString(16).padStart(2, '0');
  }
  const payload = new Uint8Array(buffer, EPWF_CHUNK_HEADER_BYTES, payloadLen);
  let waveform: EpwfDecoded | null = null;
  if (payloadLen >= EPWF_HEADER_BYTES && new DataView(buffer, EPWF_CHUNK_HEADER_BYTES, 4).getUint32(0, true) === EPWF_MAGIC) {
    waveform = decodeEpwf(buffer.slice(EPWF_CHUNK_HEADER_BYTES));
  }
  return {
    header: {
      version,
      jobId,
      seq,
      progress01,
      residualNorm,
      flags,
      payloadLen,
      payloadSha256Hex,
    },
    payload,
    waveform,
  };
}