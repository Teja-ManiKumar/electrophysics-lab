//! TODO V3-005 — Streaming Binary Telemetry (`EPWC` chunked `EPWF`), Cooperative Cancellation
//! (`CancelToken`), and SHA-256-Sealed Deterministic Checkpoints (`ep-kernel/checkpoint/1`).
//!
//! Layout of `EpwfChunkHeader` (72 bytes, all little-endian):
//! - bytes  0..4:  magic = 0x4550_5743 ("EPWC")
//! - bytes  4..8:  version = 2 (u32)
//! - bytes  8..16: job_id (u64)
//! - bytes 16..20: seq (u32)
//! - bytes 20..24: progress_0_1 (f32)
//! - bytes 24..32: residual_norm (f64)
//! - bytes 32..36: flags (u32: bit0=FINAL, bit1=CANCELED, bit2=CHECKPOINT)
//! - bytes 36..40: payload_len (u32)
//! - bytes 40..72: payload_sha256 ([u8; 32])
//! - bytes 72..72+payload_len: payload bytes (typically an `EPWF` waveform frame)

#![forbid(unsafe_code)]

use crate::binary_frame::encode_epwf;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const EPWF_CHUNK_MAGIC: u32 = 0x4550_5743; // "EPWC"
pub const EPWF_CHUNK_VERSION: u32 = 2;
pub const EPWF_CHUNK_HEADER_BYTES: usize = 72;

pub const EPWF_FLAG_FINAL: u32 = 0x01;
pub const EPWF_FLAG_CANCELED: u32 = 0x02;
pub const EPWF_FLAG_CHECKPOINT: u32 = 0x04;

pub const CHECKPOINT_PROTOCOL_VERSION: &str = "ep-kernel/checkpoint/1";

/// Cooperative cancellation handle shared safely across solver loops and worker threads.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    canceled: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self {
            canceled: Arc::new(AtomicBool::new(false)),
        }
    }

    #[inline]
    pub fn cancel(&self) {
        self.canceled.store(true, Ordering::SeqCst);
    }

    #[inline]
    pub fn is_canceled(&self) -> bool {
        self.canceled.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Running,
    Completed,
    Canceled,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EpwfChunkHeader {
    pub job_id: u64,
    pub seq: u32,
    pub progress_0_1: f32,
    pub residual_norm: f64,
    pub flags: u32,
    pub payload_sha256: [u8; 32],
}

#[derive(Debug, Clone, PartialEq)]
pub struct EpwfChunk {
    pub header: EpwfChunkHeader,
    pub payload: Vec<u8>,
}

/// Encode a streaming telemetry chunk with SHA-256 payload integrity digest.
pub fn encode_epwf_chunk(
    job_id: u64,
    seq: u32,
    progress_0_1: f32,
    residual_norm: f64,
    flags: u32,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    if !progress_0_1.is_finite() || !(0.0..=1.0).contains(&progress_0_1) {
        return Err(format!(
            "EPWC progress_0_1 must be finite in [0.0, 1.0], got {progress_0_1}"
        ));
    }
    if !residual_norm.is_finite() || residual_norm < 0.0 {
        return Err(format!(
            "EPWC residual_norm must be finite and >= 0.0, got {residual_norm}"
        ));
    }
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| "EPWC payload length exceeds u32::MAX".to_string())?;
    let digest: [u8; 32] = Sha256::digest(payload).into();

    let total = EPWF_CHUNK_HEADER_BYTES
        .checked_add(payload.len())
        .ok_or_else(|| "EPWC chunk byte size overflow".to_string())?;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&EPWF_CHUNK_MAGIC.to_le_bytes());
    out.extend_from_slice(&EPWF_CHUNK_VERSION.to_le_bytes());
    out.extend_from_slice(&job_id.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    let norm_prog = if progress_0_1 == 0.0 {
        0.0_f32
    } else {
        progress_0_1
    };
    let norm_res = if residual_norm == 0.0 {
        0.0_f64
    } else {
        residual_norm
    };
    out.extend_from_slice(&norm_prog.to_le_bytes());
    out.extend_from_slice(&norm_res.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&payload_len.to_le_bytes());
    out.extend_from_slice(&digest);
    out.extend_from_slice(payload);
    Ok(out)
}

/// Decode and SHA-256 verify a streaming `EPWC` telemetry chunk fail-closed.
pub fn decode_epwf_chunk(bytes: &[u8]) -> Result<EpwfChunk, String> {
    if bytes.len() < EPWF_CHUNK_HEADER_BYTES {
        return Err(format!(
            "EPWC chunk shorter than {EPWF_CHUNK_HEADER_BYTES}-byte header (got {})",
            bytes.len()
        ));
    }
    let magic = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
    if magic != EPWF_CHUNK_MAGIC {
        return Err(format!("invalid EPWC magic 0x{magic:08X}"));
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if version != EPWF_CHUNK_VERSION {
        return Err(format!("unsupported EPWC version {version}"));
    }
    let job_id = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    let seq = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    let progress_0_1 = f32::from_le_bytes(bytes[20..24].try_into().unwrap());
    let residual_norm = f64::from_le_bytes(bytes[24..32].try_into().unwrap());
    let flags = u32::from_le_bytes(bytes[32..36].try_into().unwrap());
    let payload_len = u32::from_le_bytes(bytes[36..40].try_into().unwrap()) as usize;
    let mut expected_sha = [0u8; 32];
    expected_sha.copy_from_slice(&bytes[40..72]);

    if !progress_0_1.is_finite() || !(0.0..=1.0).contains(&progress_0_1) {
        return Err(format!("invalid EPWC progress_0_1={progress_0_1}"));
    }
    if !residual_norm.is_finite() || residual_norm < 0.0 {
        return Err(format!("invalid EPWC residual_norm={residual_norm}"));
    }

    let expected_total = EPWF_CHUNK_HEADER_BYTES
        .checked_add(payload_len)
        .ok_or_else(|| "EPWC chunk size overflow".to_string())?;
    if bytes.len() != expected_total {
        return Err(format!(
            "EPWC chunk length mismatch: got {} bytes, expected {expected_total}",
            bytes.len()
        ));
    }
    let payload = &bytes[EPWF_CHUNK_HEADER_BYTES..];
    let actual_sha: [u8; 32] = Sha256::digest(payload).into();
    if actual_sha != expected_sha {
        return Err("EPWC chunk payload SHA-256 mismatch (corrupted or tampered frame)".into());
    }
    Ok(EpwfChunk {
        header: EpwfChunkHeader {
            job_id,
            seq,
            progress_0_1,
            residual_norm,
            flags,
            payload_sha256: expected_sha,
        },
        payload: payload.to_vec(),
    })
}

// ---------------------------------------------------------------------------
// Deterministic Cryptographically Sealed Checkpoint (`ep-kernel/checkpoint/1`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobCheckpoint {
    pub version: String,
    pub job_id: u64,
    pub domain: String,
    pub step_index: u64,
    pub total_steps: u64,
    pub sim_time_s: f64,
    pub prng_state: u64,
    pub state_vector: Vec<f64>,
    #[serde(default)]
    pub metadata: Value,
    pub checkpoint_sha256: String,
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

impl JobCheckpoint {
    /// Compute canonical deterministic SHA-256 over all checkpoint state fields (using exact IEEE-754 bits).
    pub fn compute_digest(&self) -> Result<String, String> {
        if self.version != CHECKPOINT_PROTOCOL_VERSION {
            return Err(format!(
                "unsupported checkpoint version '{}' (expected '{CHECKPOINT_PROTOCOL_VERSION}')",
                self.version
            ));
        }
        if !self.sim_time_s.is_finite() {
            return Err("checkpoint sim_time_s must be finite".into());
        }
        for (idx, &v) in self.state_vector.iter().enumerate() {
            if !v.is_finite() {
                return Err(format!(
                    "checkpoint state_vector[{idx}] is non-finite ({v})"
                ));
            }
        }
        let mut h = Sha256::new();
        h.update(self.version.as_bytes());
        h.update(b"\0");
        h.update(self.job_id.to_le_bytes());
        h.update(self.domain.as_bytes());
        h.update(b"\0");
        h.update(self.step_index.to_le_bytes());
        h.update(self.total_steps.to_le_bytes());
        h.update(self.sim_time_s.to_bits().to_le_bytes());
        h.update(self.prng_state.to_le_bytes());
        h.update((self.state_vector.len() as u64).to_le_bytes());
        for &v in &self.state_vector {
            h.update(v.to_bits().to_le_bytes());
        }
        let meta_str = serde_json::to_string(&self.metadata)
            .map_err(|e| format!("checkpoint metadata serialize error: {e}"))?;
        h.update((meta_str.len() as u64).to_le_bytes());
        h.update(meta_str.as_bytes());
        Ok(sha256_hex_bytes(&h.finalize()))
    }

    /// Build and cryptographically seal a new checkpoint.
    #[allow(clippy::too_many_arguments)]
    pub fn new_sealed(
        job_id: u64,
        domain: impl Into<String>,
        step_index: u64,
        total_steps: u64,
        sim_time_s: f64,
        prng_state: u64,
        state_vector: Vec<f64>,
        metadata: Value,
    ) -> Result<Self, String> {
        let mut cp = Self {
            version: CHECKPOINT_PROTOCOL_VERSION.into(),
            job_id,
            domain: domain.into(),
            step_index,
            total_steps,
            sim_time_s,
            prng_state,
            state_vector,
            metadata,
            checkpoint_sha256: String::new(),
        };
        cp.checkpoint_sha256 = cp.compute_digest()?;
        Ok(cp)
    }

    /// Fail-closed integrity check before resuming any job from disk or IPC.
    pub fn verify(&self) -> Result<(), String> {
        if self.version != CHECKPOINT_PROTOCOL_VERSION {
            return Err(format!(
                "checkpoint version mismatch: expected '{CHECKPOINT_PROTOCOL_VERSION}', got '{}'",
                self.version
            ));
        }
        if self.step_index > self.total_steps {
            return Err(format!(
                "checkpoint stepIndex {} exceeds totalSteps {}",
                self.step_index, self.total_steps
            ));
        }
        let expected = self.compute_digest()?;
        if self.checkpoint_sha256 != expected {
            return Err(format!(
                "checkpoint SHA-256 mismatch: expected {expected}, found {}",
                self.checkpoint_sha256
            ));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Streamed Cancelable & Resumable Reference Job Runners
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamedJobSummary {
    pub job_id: u64,
    pub domain: String,
    pub status: JobStatus,
    pub completed_steps: u64,
    pub total_steps: u64,
    pub sim_time_s: f64,
    pub final_residual_norm: f64,
    pub chunks_emitted: usize,
    pub final_state_vector: Vec<f64>,
    pub checkpoint: JobCheckpoint,
}

/// Deterministic SplitMix64 step used for checkpoint-resumable Monte Carlo sweeps.
#[inline]
fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[inline]
fn splitmix64_unit_f64(state: &mut u64) -> f64 {
    let bits = splitmix64_next(state) >> 11;
    (bits as f64) * (1.0 / ((1u64 << 53) as f64))
}

/// Run a cancelable, chunk-streamed, checkpoint-resumable transient RC ladder integration
/// (`dv/dt = -(v - v_drive) / (R*C)` using exact Backward-Euler steps).
/// Resuming from any intermediate `JobCheckpoint` produces bit-identical `final_state_vector`.
#[allow(clippy::too_many_arguments)]
pub fn run_streamed_transient_job<F>(
    job_id: u64,
    r_ohm: f64,
    c_f: f64,
    v_drive: f64,
    dt_s: f64,
    total_steps: u64,
    chunk_stride: u64,
    resume_from: Option<&JobCheckpoint>,
    cancel: &CancelToken,
    mut on_chunk: F,
) -> Result<StreamedJobSummary, String>
where
    F: FnMut(Vec<u8>),
{
    if !r_ohm.is_finite() || r_ohm <= 0.0 || !c_f.is_finite() || c_f <= 0.0 {
        return Err("transient job requires finite R > 0 and C > 0".into());
    }
    if !dt_s.is_finite() || dt_s <= 0.0 || !v_drive.is_finite() {
        return Err("transient job requires finite dt_s > 0 and finite v_drive".into());
    }
    if total_steps == 0 || chunk_stride == 0 {
        return Err("transient job requires total_steps >= 1 and chunk_stride >= 1".into());
    }

    let (mut step, mut t_s, mut v_cap) = if let Some(cp) = resume_from {
        cp.verify()?;
        if cp.domain != "transient_mna" {
            return Err(format!(
                "checkpoint domain '{}' does not match 'transient_mna'",
                cp.domain
            ));
        }
        if cp.state_vector.len() != 1 {
            return Err("transient_mna checkpoint requires 1-element state_vector".into());
        }
        (cp.step_index, cp.sim_time_s, cp.state_vector[0])
    } else {
        (0u64, 0.0_f64, 0.0_f64)
    };

    let tau = r_ohm * c_f;
    let alpha = dt_s / tau;
    let denom = 1.0 + alpha;

    let mut seq = 0u32;
    let mut chunks_emitted = 0usize;
    let mut last_res = 0.0_f64;
    let mut status = JobStatus::Running;
    let mut chunk_ts = Vec::new();
    let mut chunk_v = Vec::new();

    while step < total_steps {
        if cancel.is_canceled() {
            status = JobStatus::Canceled;
            break;
        }
        let v_next = (v_cap + alpha * v_drive) / denom;
        let residual = ((v_next - v_cap) / dt_s + (v_next - v_drive) / tau).abs();
        v_cap = v_next;
        step += 1;
        t_s = (step as f64) * dt_s;
        last_res = residual;
        chunk_ts.push(t_s * 1e12);
        chunk_v.push(v_cap as f32);

        if (step % chunk_stride == 0) || step == total_steps {
            let is_final = step == total_steps;
            let flags = if is_final {
                EPWF_FLAG_FINAL | EPWF_FLAG_CHECKPOINT
            } else {
                EPWF_FLAG_CHECKPOINT
            };
            let epwf = encode_epwf(&chunk_ts, &[chunk_v.clone()])?;
            let prog = (step as f64 / total_steps as f64) as f32;
            let raw_chunk = encode_epwf_chunk(job_id, seq, prog, last_res, flags, &epwf)?;
            on_chunk(raw_chunk);
            seq += 1;
            chunks_emitted += 1;
            chunk_ts.clear();
            chunk_v.clear();
        }
    }

    if status == JobStatus::Running {
        status = JobStatus::Completed;
    } else {
        let epwf = encode_epwf(&chunk_ts, &[chunk_v])?;
        let prog = (step as f64 / total_steps as f64) as f32;
        let raw_chunk = encode_epwf_chunk(
            job_id,
            seq,
            prog,
            last_res,
            EPWF_FLAG_FINAL | EPWF_FLAG_CANCELED | EPWF_FLAG_CHECKPOINT,
            &epwf,
        )?;
        on_chunk(raw_chunk);
        chunks_emitted += 1;
    }

    let checkpoint = JobCheckpoint::new_sealed(
        job_id,
        "transient_mna",
        step,
        total_steps,
        t_s,
        0,
        vec![v_cap],
        json!({
            "rOhm": r_ohm,
            "cF": c_f,
            "vDrive": v_drive,
            "dtS": dt_s,
            "status": status,
        }),
    )?;

    Ok(StreamedJobSummary {
        job_id,
        domain: "transient_mna".into(),
        status,
        completed_steps: step,
        total_steps,
        sim_time_s: t_s,
        final_residual_norm: last_res,
        chunks_emitted,
        final_state_vector: vec![v_cap],
        checkpoint,
    })
}

/// Run a cancelable, checkpoint-resumable seeded Monte Carlo survival sweep.
/// Resuming from an intermediate `JobCheckpoint` produces bit-identical pass count & mean output.
#[allow(clippy::too_many_arguments)]
pub fn run_streamed_monte_carlo_job<F>(
    job_id: u64,
    nominal_vth: f64,
    sigma_vth: f64,
    max_vth_spec: f64,
    seed: u64,
    total_trials: u64,
    chunk_stride: u64,
    resume_from: Option<&JobCheckpoint>,
    cancel: &CancelToken,
    mut on_chunk: F,
) -> Result<StreamedJobSummary, String>
where
    F: FnMut(Vec<u8>),
{
    if !nominal_vth.is_finite()
        || !sigma_vth.is_finite()
        || sigma_vth < 0.0
        || !max_vth_spec.is_finite()
    {
        return Err("Monte Carlo job parameters must be finite with sigma >= 0".into());
    }
    if total_trials == 0 || chunk_stride == 0 {
        return Err("Monte Carlo job requires total_trials >= 1 and chunk_stride >= 1".into());
    }

    let (mut trial, mut prng_state, mut passed_f64, mut sum_vth) = if let Some(cp) = resume_from {
        cp.verify()?;
        if cp.domain != "monte_carlo_yield" {
            return Err(format!(
                "checkpoint domain '{}' does not match 'monte_carlo_yield'",
                cp.domain
            ));
        }
        if cp.state_vector.len() != 2 {
            return Err("monte_carlo_yield checkpoint requires 2-element state_vector".into());
        }
        (
            cp.step_index,
            cp.prng_state,
            cp.state_vector[0],
            cp.state_vector[1],
        )
    } else {
        (0u64, seed, 0.0_f64, 0.0_f64)
    };

    let mut seq = 0u32;
    let mut chunks_emitted = 0usize;
    let mut status = JobStatus::Running;
    let mut chunk_idx = Vec::new();
    let mut chunk_vals = Vec::new();

    while trial < total_trials {
        if cancel.is_canceled() {
            status = JobStatus::Canceled;
            break;
        }
        // Box-Muller deterministic Gaussian variate
        let u1 = splitmix64_unit_f64(&mut prng_state).max(1e-15);
        let u2 = splitmix64_unit_f64(&mut prng_state);
        let z = (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
        let vth = nominal_vth + sigma_vth * z;
        if vth <= max_vth_spec {
            passed_f64 += 1.0;
        }
        sum_vth += vth;
        trial += 1;
        chunk_idx.push(trial as f64);
        chunk_vals.push(vth as f32);

        if (trial % chunk_stride == 0) || trial == total_trials {
            let is_final = trial == total_trials;
            let flags = if is_final {
                EPWF_FLAG_FINAL | EPWF_FLAG_CHECKPOINT
            } else {
                EPWF_FLAG_CHECKPOINT
            };
            let epwf = encode_epwf(&chunk_idx, &[chunk_vals.clone()])?;
            let prog = (trial as f64 / total_trials as f64) as f32;
            let survival_rate = passed_f64 / (trial as f64);
            let raw_chunk = encode_epwf_chunk(
                job_id,
                seq,
                prog,
                (1.0 - survival_rate).max(0.0),
                flags,
                &epwf,
            )?;
            on_chunk(raw_chunk);
            seq += 1;
            chunks_emitted += 1;
            chunk_idx.clear();
            chunk_vals.clear();
        }
    }

    if status == JobStatus::Running {
        status = JobStatus::Completed;
    } else {
        let epwf = encode_epwf(&chunk_idx, &[chunk_vals])?;
        let prog = (trial as f64 / total_trials as f64) as f32;
        let fail_frac = if trial > 0 {
            (1.0 - passed_f64 / (trial as f64)).max(0.0)
        } else {
            0.0
        };
        let raw_chunk = encode_epwf_chunk(
            job_id,
            seq,
            prog,
            fail_frac,
            EPWF_FLAG_FINAL | EPWF_FLAG_CANCELED | EPWF_FLAG_CHECKPOINT,
            &epwf,
        )?;
        on_chunk(raw_chunk);
        chunks_emitted += 1;
    }

    let mean_vth = if trial > 0 {
        sum_vth / (trial as f64)
    } else {
        nominal_vth
    };
    let fail_frac = if trial > 0 {
        (1.0 - passed_f64 / (trial as f64)).max(0.0)
    } else {
        0.0
    };
    let checkpoint = JobCheckpoint::new_sealed(
        job_id,
        "monte_carlo_yield",
        trial,
        total_trials,
        0.0,
        prng_state,
        vec![passed_f64, sum_vth],
        json!({
            "nominalVth": nominal_vth,
            "sigmaVth": sigma_vth,
            "maxVthSpec": max_vth_spec,
            "meanVth": mean_vth,
            "status": status,
        }),
    )?;

    Ok(StreamedJobSummary {
        job_id,
        domain: "monte_carlo_yield".into(),
        status,
        completed_steps: trial,
        total_steps: total_trials,
        sim_time_s: 0.0,
        final_residual_norm: fail_frac,
        chunks_emitted,
        final_state_vector: vec![passed_f64, sum_vth],
        checkpoint,
    })
}
