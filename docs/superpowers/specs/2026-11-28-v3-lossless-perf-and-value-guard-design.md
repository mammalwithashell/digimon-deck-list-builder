# `standard_v3` Lossless Performance Optimizations & Value/Holdout Guards

**Date:** 2026-11-28  
**Branch:** `mlp_lstm_model_distillation` (PR #818)  
**Scope:** Strictly lossless compute/memory optimizations for `EntityAttentionRecurrentPolicy` CPU distillation and Rust `standard_v3` MCTS self-play, plus two non-malicious quality guards surfaced during codebase integrity audit.

---

## 1. Goals & Invariants

Every optimization in this spec must satisfy **zero model-quality sacrifice**:

1. **Mathematical equivalence:** Training losses, gradients, ONNX exports, and MCTS evaluation inputs/outputs must remain mathematically equivalent to the dense reference paths (`max_abs_diff <= 1e-4` on forward logits/values and KL loss, bit-identical `standard_v3` tensor floats).
2. **Contract preservation:** `ACTION_SPACE_SIZE = 2192` (schema v2), `standard_v3` (`5,890` floats, hash `sha256:605585e672149a748e818a42808786cad3d12dbe79de01e3b3b08d695a95ef2a`), `standard_lite_v2` (`9,434` floats), and single-graph ONNX opset-17 export remain unchanged.
3. **Checkpoint compatibility:** Existing `v3_gen0.{zip,onnx}` and frozen `v2` `.onnx` models load and continue training with zero re-initialization.

---

## 2. Optimizations & Quality Guards

### OPT-1: Precomputed Sparse Frozen KL-Anchor Distribution Cache (`azero_lstm_distill.py`)

- **Bottleneck:** In Phase 1 and Phase 2 fine-tuning (`kl_anchor_coef = 0.03`, `epochs = 4`), `distill_lstm` currently runs the full frozen `anchor_policy` Transformer forward pass over all non-extra sequences on every epoch — executing identical read-only forward passes 4 times over ~`450k` replay rows.
- **Change:** Before the epoch loop, run `anchor_policy` **once** (`torch.no_grad()`, length-bucketed batches with `seq_mask`) over all non-extra `fit_seqs`. For each sequence `s`, gather the anchor logits strictly at the step's legal CSR indices `s.actions` (avg ~8 actions/row), compute `anchor_logp` (`log_softmax`) and `anchor_p` (`softmax`) over each legal subset, and store compact 1D float32 arrays `(anchor_p, anchor_logp)` (len `== len(s.actions)`, ~`32 B/row` ≈ `15 MB` for `450k` rows) keyed by sequence identity. Immediately drop `anchor_policy` to reclaim RAM.
- **Training step:** Collate the sparse `(anchor_p, anchor_logp)` onto `(T, B, A)` (only on legal entries where `kl_mask` holds) and compute exact masked forward KL `(anchor_p * (anchor_logp - logp)).sum(dim=-1)[kl_mask].mean()`.
- **Expected gain:** Eliminates 75% of anchor forward compute (**~25%–30% faster** Phase 1/2 distillation) + frees anchor model RAM.

### OPT-2: Sparse Occupied-Token QKV/Out/FFN + Fused SDPA in Attention Blocks (`entity_encoder.py`)

- **Bottleneck:** `PreLNAttentionBlock` currently runs `norm1`, `qkv (128 → 384)`, `out_proj (128 → 128)`, `norm2`, and `ffn (128 → 256 → 128)` across all `68` core tokens (`1` global + `30` permanents + `30` hand + `7` zones), even though only ~`14–18` tokens are occupied on typical boards and empty slots are immediately zeroed by `* valid_mask.unsqueeze(-1)`.
- **Change:** During batched PyTorch training (`not torch.onnx.is_in_onnx_export() and bsz > 4`):
  1. Compute `qkv` only on occupied tokens (`valid_mask > 0.5`) via `index_select` / `index_copy`, keeping empty key/value slots masked out by `key_bias`.
  2. Dispatch attention through `F.scaled_dot_product_attention(q, k, v, attn_mask=key_bias)` in both `PreLNAttentionBlock` and `CrossAttentionBlock` to leverage fused CPU oneDNN/AVX2 kernels.
  3. Apply `out_proj` and `ffn(norm2(.))` only to occupied tokens.
  4. Keep the static opset-17 manual `matmul + softmax` path intact whenever `torch.onnx.is_in_onnx_export()` or `bsz <= 4`.
- **Expected gain:** **~1.8×–2.5× faster** `EntityAttentionTrunk` forward + backward during CPU distillation.

### OPT-3: Zero-Allocation `write_own_original_decklist` in Rust (`tensor_v3.rs`)

- **Bottleneck:** Executed on every MCTS leaf (~`50,000×/game`). Currently allocates 3 `HashMap<&str, u32>`, clones `player.original_deck` (allocating up to 55 heap `String`s), and clones `row.card_id` inside `sort_by_key` to re-sort an immutable decklist on every leaf.
- **Change:** Populate a stack-allocated fixed array `[(&str, u16, u8, u32, u32, u32); 55]` directly from `&player.original_deck` (zero `String` clones, zero `Vec`/`HashMap` heap allocations), sort the small active slice (`n <= 25` typically) in place by `(card_idx, card_id)`, and increment `(visible, in_hand, in_trash)` counters via a tight stack slice scan over `<= 25` `&str` entries.
- **Expected gain:** Eliminates 3 `HashMap` allocs + up to 110 `String` clones per MCTS leaf; produces **bit-identical** float output.

### OPT-4: Rust ORT Session Hygiene & Reusable Scratch Buffers (`lstm_evaluator.rs`, `lstm.rs`)

- **Bottleneck:** `BatchedLstmPolicyValueEvaluator` and `OnnxLstmPolicy` set `.with_intra_threads(1)` but leave `inter_threads` and `parallel_execution` at defaults, and `run_chunk` allocates `flat_obs`, `flat_h_pi`, `flat_c_pi`, `flat_h_vf`, `flat_c_vf` on every leaf (including unused `vf` buffers when `critic_session.is_none()`, which is true for all `standard_v3` inline-value models).
- **Change:**
  1. Explicitly configure `.with_optimization_level(GraphOptimizationLevel::Level3)`, `.with_intra_threads(1)`, `.with_inter_threads(1)`, and `.with_parallel_execution(false)` on all inference sessions.
  2. Reuse pre-allocated scratch buffers (`scratch_obs`, `scratch_h_pi`, `scratch_c_pi`, `scratch_h_vf`, `scratch_c_vf`) with zero-copy `ort::value::TensorRef::from_array_view` across leaf batches.
  3. Skip allocating/copying `flat_h_vf`/`flat_c_vf` when `critic_session.is_none()`.

### QUALITY-1: Clamp Unbounded MCTS Value Outputs to `[-1.0, 1.0]` (`lstm_evaluator.rs`)

- **Issue:** `EntityAttentionRecurrentPolicy.entity_value_head` ends in bare `nn.Linear(d_model, 1)`, and `lstm_evaluator.rs` currently passes `values[i]` directly into PUCT without clamping. An out-of-distribution state outputting `|v| > 1.0` skews PUCT `Q + U` exploration balance.
- **Change:** Clamp `let value = values[i].clamp(-1.0, 1.0);` in `BatchedLstmPolicyValueEvaluator::run_chunk`. Fully backward-compatible with all existing `v3` and `v2` ONNX checkpoints.

### QUALITY-2: Keep Held-Out Validation Strictly on Primary Self-Play Games (`azero_lstm_distill.py`)

- **Issue:** `rebased_extra` (teaching puzzles, all with `z = +1.0`) was concatenated into `ds.sequences` prior to `split_games(holdout_fraction)`, leaking ~20% of puzzle trajectories into `heldout_seqs` and skewing held-out `value_mse` and best-epoch selection.
- **Change:** Perform `split_games` strictly over `primary_ds` sequences (`not s.is_extra`). All `rebased_extra` sequences go exclusively into `fit_seqs`, while `heldout_seqs` measures pure unseen game generalization.

---

## 3. Verification Plan

1. **Numerical equivalence tests (`code/tests/rl/test_v3_entity_and_campaign.py`):**
   - `PreLNAttentionBlock` + `EntityAttentionTrunk` sparse+SDPA path matches dense manual path (`max_abs_diff < 1e-4` logits/values and gradients).
   - Cached CSR KL-anchor loss matches live `anchor_policy` KL loss (`max_abs_diff < 1e-5`) across multi-epoch fine-tuning.
   - `heldout_seqs` contains zero `is_extra` puzzle sequences when `extra_shards` are supplied.
2. **Rust unit & parity tests:**
   - `cargo test -p digimon-engine --test mask_and_tensor --test onnx_parity --test selfplay` (all pass; bit-identical `standard_v3` decklist section; clamped value guard verified).
3. **Throughput benchmark:**
   - Measure CPU forward+backward speedup on mixed `EntityAttentionRecurrentPolicy` batch before vs after OPT-1 + OPT-2.
