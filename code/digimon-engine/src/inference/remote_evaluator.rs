//! Remote TCP batched LSTM policy+value evaluator for shared GPU inference.
//!
//! Opt-in via `DIGIMON_EVAL_SERVER=127.0.0.1:PORT`. Multiple Rust self-play
//! worker processes connect to a single Python CUDA-Graph batching server
//! (`code/tools/gpu_eval_server.py`), amortizing GPU kernel launches across
//! workers while preserving exact Rust-side `masked_softmax`, value clamping,
//! and per-player recurrent hidden-state threading.
//!
//! Binary wire protocol (little-endian, `TCP_NODELAY`):
//! - Handshake request:
//!   `op=0 (u8) | profile_obs_size (u32) | path_len (u32) | path_utf8 ([u8; path_len])`
//! - Handshake response (14 bytes):
//!   `status (u8: 0=ok, 1=unsupported/fallback, 2=error) | model_slot (u32) | hidden_size (u32) | action_size (u32) | terminal_value (u8)`
//! - Eval request:
//!   `op=1 (u8) | model_slot (u32) | batch (u32) | obs (f32[batch*obs_size]) | h_in (f32[batch*H]) | c_in (f32[batch*H])`
//! - Eval response:
//!   `status (u8: 0=ok) | logits (f32[batch*action_size]) | values (f32[batch]) | h_out (f32[batch*H]) | c_out (f32[batch*H])`

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;

use crate::enums::PlayerId;
use crate::observation::{observation_layout, ObservationProfileId};
use crate::search::RecurrentState;

use super::evaluator::{masked_softmax, EvalResult};
use super::InferenceError;

const OP_HANDSHAKE: u8 = 0;
const OP_EVAL: u8 = 1;

const STATUS_OK: u8 = 0;
const STATUS_UNSUPPORTED: u8 = 1;

pub struct RemoteLstmPolicyValueEvaluator {
    stream: TcpStream,
    model_slot: u32,
    obs_size: usize,
    hidden_size: usize,
    action_size: usize,
    terminal_value: bool,
    root_states: [Option<RecurrentState>; 2],
    scratch_tx: Vec<u8>,
    scratch_rx: Vec<u8>,
    scratch_logits: Vec<f32>,
    scratch_values: Vec<f32>,
    scratch_h_out: Vec<f32>,
    scratch_c_out: Vec<f32>,
}

impl RemoteLstmPolicyValueEvaluator {
    /// Attempt to bind `model_path` on a remote GPU eval server at `addr`.
    ///
    /// Returns:
    /// - `Ok(Some(eval))` when the server accepts the model.
    /// - `Ok(None)` when the server responds `STATUS_UNSUPPORTED` (e.g., an
    ///   `.onnx`-only legacy opponent without a `.zip` checkpoint), allowing
    ///   the caller to fall back cleanly to local CPU ONNX.
    /// - `Err(_)` on network/protocol errors or mismatched contract.
    pub fn try_connect_for_profile(
        addr: &str,
        model_path: &Path,
        profile: ObservationProfileId,
    ) -> Result<Option<Self>, InferenceError> {
        let layout = observation_layout(profile);
        let mut stream = TcpStream::connect(addr).map_err(|e| {
            InferenceError::LoadFailed(format!("failed to connect to DIGIMON_EVAL_SERVER={addr}: {e}"))
        })?;
        stream.set_nodelay(true).map_err(|e| {
            InferenceError::LoadFailed(format!("failed to set TCP_NODELAY on {addr}: {e}"))
        })?;

        let canonical = std::fs::canonicalize(model_path).unwrap_or_else(|_| model_path.to_path_buf());
        let path_str = canonical.to_string_lossy();
        let path_bytes = path_str.as_bytes();

        let mut req = Vec::with_capacity(1 + 4 + 4 + path_bytes.len());
        req.push(OP_HANDSHAKE);
        req.extend_from_slice(&(layout.tensor_size as u32).to_le_bytes());
        req.extend_from_slice(&(path_bytes.len() as u32).to_le_bytes());
        req.extend_from_slice(path_bytes);

        stream.write_all(&req).map_err(|e| {
            InferenceError::LoadFailed(format!("eval server handshake write failed: {e}"))
        })?;

        let mut resp = [0u8; 14];
        stream.read_exact(&mut resp).map_err(|e| {
            InferenceError::LoadFailed(format!("eval server handshake read failed: {e}"))
        })?;

        let status = resp[0];
        if status == STATUS_UNSUPPORTED {
            return Ok(None);
        }
        if status != STATUS_OK {
            return Err(InferenceError::LoadFailed(format!(
                "eval server rejected {} with status {status}",
                model_path.display()
            )));
        }

        let model_slot = u32::from_le_bytes([resp[1], resp[2], resp[3], resp[4]]);
        let hidden_size = u32::from_le_bytes([resp[5], resp[6], resp[7], resp[8]]) as usize;
        let action_size = u32::from_le_bytes([resp[9], resp[10], resp[11], resp[12]]) as usize;
        let terminal_value = resp[13] != 0;

        if hidden_size == 0 || action_size == 0 {
            return Err(InferenceError::ShapeMismatch(format!(
                "eval server returned invalid dims hidden={hidden_size} action={action_size}"
            )));
        }

        Ok(Some(Self {
            stream,
            model_slot,
            obs_size: layout.tensor_size,
            hidden_size,
            action_size,
            terminal_value,
            root_states: [None, None],
            scratch_tx: Vec::new(),
            scratch_rx: Vec::new(),
            scratch_logits: Vec::new(),
            scratch_values: Vec::new(),
            scratch_h_out: Vec::new(),
            scratch_c_out: Vec::new(),
        }))
    }

    pub fn require_terminal_value(&self) -> Result<(), InferenceError> {
        if self.terminal_value {
            Ok(())
        } else {
            Err(InferenceError::LoadFailed(
                "search self-play requires terminal_outcome value calibration; remote model is not marked terminal_outcome"
                    .into(),
            ))
        }
    }

    pub fn root_state(&self, player: PlayerId) -> Option<RecurrentState> {
        self.root_states.get(player as usize).and_then(|s| s.clone())
    }

    pub fn reset_episode(&mut self) {
        self.root_states = [None, None];
    }

    pub fn observe_committed_step(
        &mut self,
        player: PlayerId,
        obs: &[f32],
        mask: &[f32],
    ) -> Result<(), InferenceError> {
        let idx = player as usize;
        if idx >= 2 {
            return Ok(());
        }
        let prev = self.root_states[idx].clone();
        let (_, mut outs) = self.evaluate_batch_recurrent(&[obs], &[mask], &[prev])?;
        self.root_states[idx] = outs.pop().flatten();
        Ok(())
    }

    pub fn evaluate_batch_recurrent(
        &mut self,
        obs: &[&[f32]],
        masks: &[&[f32]],
        states_in: &[Option<RecurrentState>],
    ) -> Result<(Vec<EvalResult>, Vec<Option<RecurrentState>>), InferenceError> {
        let _profile = crate::search::profiling::span("inference_total");
        if obs.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let batch = obs.len();
        if batch != masks.len() || batch != states_in.len() {
            return Err(InferenceError::ShapeMismatch(format!(
                "obs/masks/states batch mismatch: {}/{}/{}",
                batch,
                masks.len(),
                states_in.len()
            )));
        }

        let obs_size = self.obs_size;
        let h_dim = self.hidden_size;
        let action_size = self.action_size;

        let tx_bytes = 1 + 4 + 4 + (batch * (obs_size + 2 * h_dim)) * 4;
        self.scratch_tx.clear();
        self.scratch_tx.reserve(tx_bytes);
        self.scratch_tx.push(OP_EVAL);
        self.scratch_tx
            .extend_from_slice(&self.model_slot.to_le_bytes());
        self.scratch_tx
            .extend_from_slice(&(batch as u32).to_le_bytes());

        for row in obs {
            if row.len() != obs_size {
                return Err(InferenceError::ShapeMismatch(format!(
                    "obs width {} != expected {}",
                    row.len(),
                    obs_size
                )));
            }
            for &v in *row {
                self.scratch_tx.extend_from_slice(&v.to_le_bytes());
            }
        }

        // Pack h_in [batch, H]
        for st in states_in {
            if let Some(s) = st {
                if s.h_pi.len() != h_dim {
                    return Err(InferenceError::ShapeMismatch(format!(
                        "h_pi width {} != expected {h_dim}",
                        s.h_pi.len()
                    )));
                }
                for &v in &s.h_pi {
                    self.scratch_tx.extend_from_slice(&v.to_le_bytes());
                }
            } else {
                let start = self.scratch_tx.len();
                self.scratch_tx.resize(start + h_dim * 4, 0u8);
            }
        }

        // Pack c_in [batch, H]
        for st in states_in {
            if let Some(s) = st {
                if s.c_pi.len() != h_dim {
                    return Err(InferenceError::ShapeMismatch(format!(
                        "c_pi width {} != expected {h_dim}",
                        s.c_pi.len()
                    )));
                }
                for &v in &s.c_pi {
                    self.scratch_tx.extend_from_slice(&v.to_le_bytes());
                }
            } else {
                let start = self.scratch_tx.len();
                self.scratch_tx.resize(start + h_dim * 4, 0u8);
            }
        }

        let logits_elems = batch * action_size;
        let values_elems = batch;
        let h_elems = batch * h_dim;
        let rx_bytes = 1 + (logits_elems + values_elems + 2 * h_elems) * 4;
        self.scratch_rx.resize(rx_bytes, 0u8);

        {
            let _rpc_span = crate::search::profiling::span("onnx_run");
            self.stream.write_all(&self.scratch_tx).map_err(|e| {
                InferenceError::RuntimeFailed(format!("eval server write failed: {e}"))
            })?;
            self.stream.read_exact(&mut self.scratch_rx).map_err(|e| {
                InferenceError::RuntimeFailed(format!("eval server read failed: {e}"))
            })?;
        }

        if self.scratch_rx[0] != STATUS_OK {
            return Err(InferenceError::RuntimeFailed(format!(
                "eval server returned error status {}",
                self.scratch_rx[0]
            )));
        }

        let mut cursor = 1usize;
        decode_f32_slice(&self.scratch_rx, &mut cursor, logits_elems, &mut self.scratch_logits);
        decode_f32_slice(&self.scratch_rx, &mut cursor, values_elems, &mut self.scratch_values);
        decode_f32_slice(&self.scratch_rx, &mut cursor, h_elems, &mut self.scratch_h_out);
        decode_f32_slice(&self.scratch_rx, &mut cursor, h_elems, &mut self.scratch_c_out);

        let mut results = Vec::with_capacity(batch);
        let mut states_out = Vec::with_capacity(batch);
        for i in 0..batch {
            let row_logits = &self.scratch_logits[i * action_size..(i + 1) * action_size];
            let policy = masked_softmax(row_logits, masks[i])?;
            let raw_value = self.scratch_values[i];
            if !raw_value.is_finite() {
                return Err(InferenceError::RuntimeFailed(
                    "non-finite remote LSTM value output".into(),
                ));
            }
            let value = raw_value.clamp(-1.0, 1.0);
            results.push(EvalResult { policy, value });
            let off = i * h_dim;
            states_out.push(Some(RecurrentState {
                h_pi: self.scratch_h_out[off..off + h_dim].to_vec(),
                c_pi: self.scratch_c_out[off..off + h_dim].to_vec(),
                h_vf: Vec::new(),
                c_vf: Vec::new(),
            }));
        }

        Ok((results, states_out))
    }
}

fn decode_f32_slice(buf: &[u8], cursor: &mut usize, count: usize, dst: &mut Vec<f32>) {
    dst.clear();
    dst.reserve(count);
    let end = *cursor + count * 4;
    for chunk in buf[*cursor..end].chunks_exact(4) {
        dst.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    *cursor = end;
}
