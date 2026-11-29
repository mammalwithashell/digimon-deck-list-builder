# Entity-Attention `standard_v3` Architecture, Hybrid Distillation & Delayed Frozen-League Training Design

**Date:** 2026-11-28  
**Branch:** `mlp_lstm_model_distillation`  
**Base Prerequisites:** Rebase/merge `main` (incl. PR #816 engine parity fixes) + PR #817 (`bd7b4c2da`: 53 verified EX13 puzzles/exams, `--kl-anchor-coef`/`--kl-anchor-from` in `azero_lstm_distill.py`, `OnnxLstmPolicy` auto-hidden-size, `warm_start_revert_threshold = -0.075`, and `benchmark_specialist_recipes.py`)  
**Status:** Updated Specification (aligned with PR #817 `bd7b4c2da` empirical findings)

---

## 1. Motivation & Goals

Empirical findings from the `ex13-small3` hybrid campaign ([2026-11-26 report](../research/2026-11-26-ex13-small3-hybrid-search-lstm-ppo.md)) and the EX13 Specialist League Gen 1/2 run (PR #817) identified five structural bottlenecks in the current `standard_lite_v2` + flat `CardEmbeddingExtractor` specialist loop:

1. **Flat positional bottleneck & overfitting:** `CardEmbeddingExtractor` concatenates `8,830` scalars + `604 × 16` card embeddings (`18,494` floats) into a single unstructured `nn.Linear(18494, features_dim)` (`4.7M–9.5M` weights) with zero weight sharing across hand, battle, source, or pending-choice slots. Fine-tuning on 600 specialist search games routinely hits `Best Epoch = 0 / 4`.
2. **Single-frame observation blind spots:** `puzzle-lab fuzz-tensor` confirmed `l1_diff == 0.0` on `delay_armed_vs_placing_turn` and `modifier_active_vs_absent` in `standard_lite_v2`; permanent slots also encode `base_dp` rather than effective DP, and `DigimonAndTamer` compound source kinds encode as all-zeros.
3. **Missing on-policy RL hardening in specialist loops:** Search-only `azero_lstm_distill` without a fast KL-anchored `MaskableRecurrentPPO` pass leaves policy-vs-critic lag (`plasticity_probe`: critic `+0.44` vs `-0.01` while policy prior stayed at `5.7%`) and underperforms standalone `.onnx` policies needed for **Architect** (`DeckSimulator`).
4. **Under-extracted search signal & noisy compute-heavy gating:** Training value heads strictly on 1 noisy terminal outcome `z` discards root `Q` estimates from 320 imagined-world rollouts; fixed 40-game paired search gates consume `~28%` of wall-clock compute while retaining `±1–2` game noise.
5. **End-goal alignment (Architect):** ONNX exports run policy-only (no MCTS). Architect requires fast, swap-aware `.onnx` pilots whose deck rankings correlate strongly with Tier-2 MCTS verification.

This spec defines a clean-slate **`standard_v3` + Entity-Attention/Pointer LSTM + Hybrid Search/Distill/PPO + Delayed Frozen-League** pipeline designed to launch a fresh training run and benchmark directly against frozen legacy `v2` champions.

---

## 2. Frozen Core Invariants

1. **Action space unchanged:** `ACTION_SPACE_SIZE = 2192`, `SCHEMA_VERSION = 2`. No action-mask, action-decoder, frontend, or DCGO action-space break. Because `v2` and `v3` share the exact same action space, **`v3` learners and frozen legacy `v2` models can play directly against each other in the same game**.
2. **Legacy profiles preserved:** `standard_lite_v2` (`9434`) and `standard_lite_deck_v2` (`9874`) remain unchanged so all frozen historical `.onnx` checkpoints stay valid as league opponents and eval anchors.
3. **ONNX runtime compatibility:** New `v3` models export to standard ONNX opset 17 (`CPUExecutionProvider`) with the existing named tensor I/O (`obs`, `h_in`, `c_in` → `logits`, `h_out`, `c_out`, plus optional `value` output for single-graph MCTS evaluation). No custom `ort` operators.
4. **Zero-approximation legality:** The engine action mask remains the sole legality oracle. Observation features never override legality.
5. **Pre-training fuzzer gate:** `puzzle-lab fuzz-tensor --profile standard_v3 --fail-on-collision` must report **0 collisions** across all registered rule families before Gen 0 training starts.

---

## 3. Observation Contract: `standard_v3`

A new registered profile in `code/digimon-engine/src/tensor_profiles/standard/v3.rs` and `code/digimon-engine/src/observation/tensor_v3.rs`:

- `PROFILE_ID = "standard_v3"`
- `TENSOR_VERSION = 3`, `FEATURE_SCHEMA_VERSION = "standard_v3.0"`, `LAYOUT_HASH = "sha256:605585e672149a748e818a42808786cad3d12dbe79de01e3b3b08d695a95ef2a"`
- **Compact native layout (`TENSOR_SIZE = 5,890`, strictly unique across all profiles — 38–40% smaller than `standard_lite_v2` `9,434` / `standard_lite_deck_v2` `9,874`)** with `727` card-ID slots and `5,163` scalar slots, dropping redundant static card features (already baked into `SharedCardEncoder`), duplicated `decision_context`, opaque 4-limb `u64` internal IDs, `reserved` zeros, and `slot / 14.0` index leaks while adding active combat context, 19 player-level floodgates + lingering DP sum, `active_lingering_effects[8][8]` (`FloatingMassModifier` & `DynamicTriggeredGrant` with `source_card_id` — Ruin Mode, Ceresmon, Ice Wall!), non-Lv.3 permanent effect-suppression flags (Venusmon), and `<Succession>`-aware deduplicated OPT tracking on both players' permanents (Bacchusmon).

### 3.1 New / Upgraded Fields (Allocated Inside Existing Row Budgets)

| Section | Offsets | New `standard_v3` Fields | Fixes / Motivation |
| :--- | :--- | :--- | :--- |
| `global_features[64]` | `3..7` | `can_hatch`, `can_move_from_breeding`, `can_pass`, `legal_action_count / 64.0`, `is_turn_1` | Actor & critic see top-level turn/breeding affordances directly |
| `permanent_slots[2][15][99]` | `27..32` | `turn_played_delta` (`min(turn - turn_played, 5) / 5.0`), `placed_this_turn`, **`delay_armed`** (`has_delay && turn_played < turn && !breeding`), `summoning_sick`, **`effective_dp / DP_NORM`**, `effective_sa_delta / 5.0` | Fixes `delay_armed_vs_placing_turn` for **both** players (including triggered `<Delay>` and Breeding-phase decisions) and fixes combat math (`effective_dp` vs `base_dp`) |
| `permanent_slots[2][15][99]` | `34..37` | `can_activate_field_main`, `can_activate_delay_or_other`, `can_link_from_slot`, `can_promote_if_breeding` | Per-permanent legal affordances (own slots; 0 for opp) |
| `permanent_slots[2][15][99]` | `38..53` | **16 Active Modifier & Dynamic Keyword Bits:** `cannot_attack`, `cannot_block`, `cannot_unsuspend`, `cannot_be_deleted_battle`, `cannot_be_deleted_effect`, `immune_opp_effects`, `can_attack_unsuspended`, `blocker`, `rush`, `jamming`, `piercing`, `reboot`, `alliance`, `raid`, `collision`, `vortex_or_overclock` | Fixes `modifier_active_vs_absent` across all combat/lockdown modifiers |
| `permanent_slots[2][15][99]` | `54..55` | `has_facedown_source`, `dp_modifier_delta` (`(effective_dp - base_dp) / DP_NORM`) | Explicit face-down presence & aura delta |
| `own_hand[30][32]` | `23..26` | `effective_play_cost / 15.0`, `min_legal_digivolve_cost / 10.0`, `can_digivolve_breeding`, `can_digivolve_battle` | Cost-reduction visibility & evo-target affordance per hand card |
| `pending_choice_features[32][128]` | `34..38` | Multi-hot `source_kind` (`Digimon`, `Tamer`, `Option`, `Rule`, `DigiEgg`); **`DigimonAndTamer` sets both bits 0 and 1** | Fixes `DigimonAndTamer` encoding as all-zeros |
| `pending_choice_features[32][128]` | `5` | Exact `action_id` raw float (`*action_id as f32`) alongside normalized `t[base + 2]` | Clean integer scatter for the Pointer Action Head without rounding drift |
| `own_original_decklist[55][8]` | `5..7` | **`remaining_unseen_count / 4.0`** (`original - own_visible_copies`, keeping face-down security unseen for fair-info safety), `in_own_hand_count / 4.0`, `in_own_trash_count / 4.0` | Native deck-ratio & search-odds awareness for **Architect** swaps and mulligans |

> **Fuzzer Alignment:** After reviewing the interim fuzzer PR, any additional collision families discovered there will be folded into the remaining reserved slots (`perm 56..62`, `hand 27..31`, `global 43..63`, `reserved[256]`) before freezing `standard_v3.0`'s `LAYOUT_HASH`.

---

## 4. Neural Architecture: `EntityAttentionRecurrentPolicy`

Replaces `CardEmbeddingExtractor` + flat `action_net` with a shared entity-centric backbone + recurrent core + factorized pointer action head. Implemented as a drop-in SB3 `RecurrentActorCriticPolicy` subclass (`code/digimon_gym/agents/entity_policy/`), usable by both `MaskableRecurrentPPO` and `azero_lstm_distill.py`.

### 4.1 Card Representation (Zero-Shot Swap Ready)
- **`card_static_table` (`register_buffer`, shape `(REGISTRY_CAPACITY, D_static)`, `D_static ≈ 48`):**
  Baked into the PyTorch module (and exported as a constant ONNX initializer) from `data/cards.json`: card kind one-hot, level, play cost, DP, 7 colors, evo color/level/cost summary, and ~24 high-frequency keyword/mechanic tags (`Blocker`, `Rush`, `Delay`, `Training`, `DNA`, `ACE`, `Security`, `Trash`, `Draw`, `Memory`, `Delete`, `Suspend`, `Bounce`, `De-Digivolve`, `Link`, etc.).
- **Residual Card ID Embedding:** `nn.Embedding(REGISTRY_CAPACITY, 16, padding_idx=0)`.
- **Shared `CardEncoder`:** `Linear(D_static + 16, 64) → LayerNorm → GELU`.
  - Unseen or newly swapped cards in Architect immediately inherit accurate semantic priors via `card_static_table` even before seeing gradient updates on their ID embedding.

### 4.2 Shared Per-Entity Encoders (`d_model = 128` default, `192` wide variant)
Parses the `standard_v3` flat observation using exported section offsets from `get_observation_layout("standard_v3")`:

1. **Global Token (`1`):** `global_features[64] + player_summary[64] + decision_context[64]` → `MLP(192 → d_model)`.
2. **Permanent Tokens (`30` = `15` own + `15` opp):**
   - Top card: `CardEncoder(top_card_id)` (`64`).
   - Sources (`12` per permanent): `CardEncoder(src_id)` + `[opt_state, dp_contrib, pos_from_top]` → shared `Linear(67 → 64)` → masked **mean + max pool** (`128` → `Linear → 64`).
   - Concatenate `[perm_scalars, top_embed(64), source_pool(64)]` → shared `PermanentEncoder` → `d_model` (zeroed when `present == 0`).
3. **Own Hand Tokens (`30`):** `[hand_scalars, CardEncoder(card_id)]` → shared `HandEncoder` → `d_model` (zeroed when `present == 0`).
4. **Pooled Known-Zone & Decklist Tokens (`6`):**
   - `own_trash[45]`, `opp_trash[45]`, `own_faceup_sec[10]`, `opp_faceup_sec[10]`, `revealed[10]`, and `own_decklist[55]` (weighted by `remaining_unseen_count`) each pass through a shared `ZoneCardEncoder` and masked mean+max pool into **6 compact zone tokens** (`d_model` each).
   - Keeping zone summaries pooled avoids quadratic attention over 175 low-salience cards and keeps CPU ONNX latency low.
5. **Pending Choice Tokens (`32`):** `[choice_scalars, CardEncoder(source_card_id), CardEncoder(page_card_id)]` → shared `ChoiceEncoder` → `d_model` (computed only / masked via `present`).

### 4.3 Entity Self-Attention + Recurrent Core (Sized for L2/L3 Cache CPU Speed)
PR #817's Chronomon ONNX benchmark established concrete 1-thread CPU throughput baselines: flat `384`-LSTM (`29.6 MB`, memory-bandwidth bound) runs at **`407–435 dec/s`**, while `192`-LSTM (`13.7 MB`) runs at **`1,004–1,603 dec/s`** (`2.5–4.0×` faster, `4/4` exams passed) and `128`-LSTM lost Stay-in-Raising discipline (`0/4`).

To stay cache-resident (`~2–4 MB` total weights vs. `29.6 MB`) while beating `384`-LSTM's CPU throughput:
- **Core Attention Trunk:** Default **`1` Pre-LN Transformer encoder layer** (`d_model = 128`, `n_heads = 4`, `ffn_dim = 256`, `GELU`, `~10M` MACs over the `67` core tokens) — with `2` layers and/or `d_model = 192` exposed as config flags and benchmarked in Milestone 2 against a hard target of **`>= 600–1,000 dec/s` (1-thread CPU)** and faster batched MCTS throughput than `2× 384-LSTM`.
- **Recurrent Memory (`LSTM`, `H = 192` default, `256` wide):**
  - Input: `[global_out, mean(my_perms), mean(opp_perms), mean(hand)]` projected to `H`.
  - Runs `nn.LSTM(H, H)` → `lstm_out (B, H)`, `(h_out, c_out)`.
  - **Shared LSTM (`shared_lstm = True`, default for `v3`)** with separate actor/critic conditioning heads.
  - **History Conditioning:** `entity_ctx = LayerNorm(entity_out + Linear(lstm_out, d_model))` applied to permanents, hand, and pending choices (with choice tokens cross-attending onto the `67` core tokens).

### 4.4 Factorized / Pointer Action Head (Exact `2,192` Output)
Produces `logits` of shape `(B, 2192)` with full permutation equivariance across slots:

| Action Range (`space.rs`) | Semantics | Pointer / Factorized Formula |
| :--- | :--- | :--- |
| `0..30` | `PLAY_HAND` | `Linear(hand_ctx[0..30], 1)` |
| `30..60` | `HAND_EFFECT` / `SEL_REVEAL` / `SEL_SEC` | `Linear(hand_ctx[0..30], 1)` (+ choice scatter when pending) |
| `60..63`, `93..96`, `99` | `HATCH`, `MOVE_FROM_BREEDING`, `PASS`, `CONCEDE`, `PLAY_FIRST/SECOND`, `BREEDING_TARGET` | `Linear(lstm_out, 8)` placed at exact indices |
| `63..93` | `DNA_DIGIVOLVE` | `Linear(hand_ctx[0..30], 1)` |
| `100..400` (`20×15`) | `ATTACK` (`attacker 0..14 × target 0..15`) | Bilinear $Q_{\text{atk}}(\text{my\_perm}[0..14]) \cdot K_{\text{def}}([\text{opp\_perm}[0..14], \text{opp\_sec\_tok}]) / \sqrt{d_k}$ |
| `400..1000` (`40×15`) | `DIGIVOLVE` (`hand 0..30 × host 0..15`) | Bilinear $Q_{\text{evo}}(\text{hand}[0..30]) \cdot K_{\text{host}}(\text{my\_perm}[0..15]) / \sqrt{d_k}$ |
| `1000..1150` (`15×10`) | `FIELD_EFFECT` (`perm 0..15 × eff 0..10`) | `Linear(my_perm[0..15], 10)` |
| `1150..1195` (`45`) | `TRASH_EFFECT` (`own_trash 0..45`) | `Linear(own_trash_tok[0..45], 1)` |
| `2000..2192` (`192`) | `SOURCE_SELECT` & `BREEDING_SOURCE_SELECT` | `Linear(source_tok, 1)` + choice scatter |
| Any active `PendingSelection` | All prompt rows `0..32` | `score_k = Linear(choice_ctx[k], 1) * present[k]` added to `logits[action_id[k]]` via `scatter_add_` |

### 4.5 Single-Graph Combined ONNX Export (2× Faster Rust MCTS)
- Export `v3` LSTM actor+critic into a **single `.onnx` graph** (`obs, h_in, c_in → logits, value, h_out, c_out`) when `shared_lstm=True` (while preserving companion `.value.onnx` support for legacy `v2` models).
- `OnnxLstmPolicy` (policy-only / Architect / Desktop) fetches `["logits", "h_out", "c_out"]` by name and ignores `value`.
- `BatchedLstmPolicyValueEvaluator` checks whether the actor `.onnx` already exposes `"value"`; if so, it evaluates **both policy and value in a single forward pass**, avoiding running the Entity-Attention trunk twice per MCTS leaf.

---

## 5. Improved Losses, Shard Sidecars & Auxiliary Heads

### 5.1 Backward-Compatible `selfplay-shards-v1` Sidecars
Added as optional `.npy` arrays written by `code/digimon-engine/src/selfplay/driver.rs`:
- **`root_q.npy`** (`(N,) f32`): MCTS root mean Q-value from the mover's perspective on searched decisions (`NaN` or `0.0` with `policy_weight == 0` when unsearched).
- **`sec_margin.npy`** (`(N,) f32`): Terminal `(mover_sec - opp_sec) / 5.0` clamped to `[-1, 1]` (zero on truncated games).
- **`turns_remaining.npy`** (`(N,) f32`): `(final_turn - current_turn) / 20.0` clamped to `[0, 1]`.
- **`opp_archetype_id.npy`** (`(N,) i32`, optional): Ground-truth opponent deck archetype index backfilled at game end (`-1` if unknown) for training-only belief supervision.

### 5.2 Training Objectives (`azero_lstm_distill.py` & `EntityAttentionRecurrentPolicy`)
1. **Blended Value Target (KataGo-style):**
   $$v_{\text{target}} = (1 - \alpha_q)\, z_{\text{smooth}} + \alpha_q\, Q_{\text{root}}$$
   with $\alpha_q = 0.40$ on full-search rows (`policy_weight > 0`) and $\alpha_q = 0.0$ otherwise, plus `--consistency-coef 0.25` on `chain_anchor_idx >= 0`. Directly extracts low-variance value signal from imagined-world trees and suppresses value collapse.
2. **KL Anchor in `azero_lstm_distill.py` (Reusing PR #817 `--kl-anchor-coef` / `--kl-anchor-from`):**
   - PR #817 (`bd7b4c2da`) already ships `--kl-anchor-coef` and `--kl-anchor-from` with `is_extra` puzzle rows unanchored — proven on Chronomon to turn `Best Epoch = 0 / 4` into `3 / 4` monotonic convergence with the cleanest value curve (`+0.07 → +1.00`).
   - Keep `kl_anchor_coef = 0.0` in Gen 0 and `0.03` in Gen 1+ / specialist fine-tuning (`lr = 4e-5`, `seq_batch_size = 32`).
3. **Training-Only Auxiliary Heads (discarded at ONNX export):**
   - `aux_margin_head(lstm_out)` → MSE against `sec_margin` (`coef = 0.15`).
   - `aux_turns_head(lstm_out)` → MSE against `turns_remaining` (`coef = 0.05`).
   - `aux_belief_head(lstm_out)` → CE against `opp_archetype_id` (`coef = 0.10`), explicitly rewarding `(h, c)` for tracking opponent identity and partial observability.
4. **Optimizer Hygiene:** `AdamW` with linear warmup + cosine LR decay (`3e-4` in Gen 0 from scratch; `4e-5` when fine-tuning), `seq_batch_size = 32`, `weight_decay = 3e-4`.
5. **Critic Calibration Guard After PPO (PR #817 Empirical Lesson):**
   - PR #817's Chronomon benchmark showed that running `+120k` KL-PPO on top of an already-calibrated checkpoint inflated its value curve (`+0.07 → +1.00` became `+0.49 → +1.00`), which can distort MCTS leaf evaluation.
   - Therefore: (a) whenever PPO is used inside the Phase-1/2 search loop, run a short **search-shard critic re-calibration pass** (freezing actor/trunk or re-running `calibrate_value` on latest search shards) before exporting the search `.onnx`; (b) once `v3` graduates Phase 1, skip per-gen PPO inside the MCTS self-play loop and reserve PPO for **standalone Architect `.onnx` hardening** (against a balanced ~50% WR PFSP pool) and **Phase 3 fast specialist forks**.

---

## 6. Cross-Profile Frozen Legacy League (Supporting `v3` vs. Frozen `v2`)

To spar our fresh `standard_v3` learner against frozen historical `standard_lite_v2` champions without converting or retraining legacy checkpoints:

### 6.1 Engine & Wrapper Seams
1. **Rust `OpponentEntry` (`code/digimon-engine/src/selfplay/opponents.rs`):**
   - Add optional `#[serde(default)] pub observation_profile: Option<String>`.
   - When loading an opponent `.onnx`, inspect its embedded `digimon_contract` metadata to auto-resolve its `ObservationProfileId` (verifying match if explicitly specified).
   - In `selfplay/driver.rs`, store `opponent_profiles: Vec<ObservationProfileId>`. Whenever Seat B is controlled by a historical opponent (either `OpponentMode::Search` or `OpponentMode::PolicyLstm`), build Seat B's observation tensor using `opponent_profiles[opp_idx]` while Seat A builds `config.search.observation_profile` (`standard_v3`).
   - Learner training rows are recorded **strictly from Seat A (`v3`)**; Seat B (`v2`) trajectories are never mixed into `v3` shards.
2. **PyO3 & Python PPO (`code/digimon-engine-py/src/lib.rs`, `code/digimon_gym/agents/pilot_training.py`):**
   - Expose `RustHeadlessGame.get_board_tensor_for_profile(player_id, profile_id: str)` wrapping `build_observation_tensor`.
   - In `make_agent_opponent_fn` / `OpponentWrapper`, read `contract["observation_profile"]` from the loaded frozen opponent `.onnx`/`.zip`. If it differs from `env.tensor_profile`, fetch Seat 2's observation via `get_board_tensor_for_profile(2, opp_profile)` instead of `get_board_tensor(2)`.

---

## 7. Phased Training Curriculum ("Clean Baby → Delayed Legacy League")

To ensure the brand-new `v3` model develops clean habits first and **does not inherit bad habits from frozen `v2` checkpoints** (such as premature promotion from Raising or closed-pool biases):

```mermaid
flowchart LR
    P0["Phase 0: Clean Bootstrap\n(53 verified extra_shards +\nshort mixed_v2/tamer_first)"] --> P1["Phase 1: Pure v3 Foundation\n(Gens 1-3: Generalist Search\n<-> KL-Distill <-> Fast PPO\nNO legacy v2 opponents)"]
    P1 -->|"Graduation Gate:\n>=95% greedy, >=70% dev_v1,\n>=60% search_exam"| P2["Phase 2: Delayed Frozen v2 League\n(Gens 4+: Ramp 15% -> 30% PFSP\nvs frozen v2 champions as\nopponents ONLY, never distilled)"]
    P2 --> P3["Phase 3: Fast PPO Specialists\n& Multi-Fidelity Architect\n(DeckPoolWrapper flex PPO +\nTier-2 Search Fidelity Check)"]
```

### Phase 0 — Clean Habit Seed (`Gen 0`)
- **Zero legacy `v2` imitation.**
- Combine the **53 engine-verified EX13 teaching puzzles** (`qa/puzzles/ex13-specialists/`, Type-A Stay-in-Raising + Type-B signature lethals compiled to `standard_v3` `extra_shards`) with `~400` `mixed_v2` + `tamer_first` heuristic games.
- Pre-train `EntityAttentionRecurrentPolicy` (`lr = 3e-4`, cosine schedule) → `v3_gen0.{zip,onnx}`.

### Phase 1 — Pure `v3` Generalist Foundation (`Gens 1–3`, No Legacy Opponents)
Each generation trains **one unified deck-conditioned Generalist across all 26 EX13 archetypes** (with `DeckPoolWrapper` flex variants enabled so it sees deck swaps from Day 1):
1. **Search Collection:** `1,500–2,000` games/gen across all 26 decks (`320/4`, `--reduced-sims 64`, `--full-search-fraction 0.25`, `--macro-substeps 16 --macro-substep-min-prior 0.85`, emitting `root_q.npy`, `sec_margin.npy`, `turns_remaining.npy`, `chain_anchor_idx.npy`). Opponents: `60%` current self-play + `40%` rolling `v3` history (plus `v3` policy-LSTM sparring after Gen 1 to prevent value collapse).
2. **KL-Anchored Sequence Distillation:** Pool last 3 `v3` gens + all 53 `v3` `extra_shards` (capped at `10%`), `avoid_loss`, `--consistency-coef 0.25`, `--q-mix 0.40`, `--kl-anchor-coef 0.03`, aux heads active.
3. **Fast KL-Anchored Recurrent PPO (Phase 1 Exploration + Critic Re-Calibration):** `300k–500k` non-forced steps (`AutoAdvanceForcedWrapper`, `terminal_strategic_v1`, `kl_coef = 0.03`, `DeckPoolWrapper` flex swaps) vs. balanced rolling `v3` `.onnx` pool (`PFSP`) + `development_v1`, followed by a fast critic-only re-calibration pass on the current search shards before exporting the next search `.onnx` (preventing PPO value optimism from distorting MCTS). Once graduated into Phase 2, keep per-gen search iterations on **KL-anchored distillation (`lr=4e-5`, `bs=32`, `kl=0.03`)** and branch standalone PPO snapshots specifically for Architect / sparring!
4. **Graduation Gate (to unlock Phase 2):**
   - Policy-only `>= 95%` vs `greedy`, `>= 70%` vs `development_v1` (unseen held-out lists).
   - `>= 60%` pass rate across the 53 `search_exam` suite.

### Phase 2 — Delayed Frozen Legacy `v2` League (`Gens 4+`)
Once `v3` has clean, self-discovered habits:
- Introduce frozen legacy `v2` champions (`ex13-superwide-lstm384-r2`, promoted `Gen 1/2` `v2` specialists, `CP8`, `CP20`) as **Seat B sparring opponents only** via cross-profile loading:
  - **Gen 4:** `15%` legacy `v2` league (`PolicyLstm` + `Search` mix) / `50%` `v3` self-play / `35%` `v3` rolling history + `v3` PPO-LSTM.
  - **Gen 5+:** `30%` legacy `v2` league sampled by **PFSP** (automatically concentrating games on whichever frozen `v2` opponents still beat `v3`, teaching `v3` to counter their lines without copying their policy logits).
- **Direct A/B Head-to-Head Benchmark:** Run paired, seat-balanced `v3` vs. frozen `v2` matches on unseen held-out EX13 lists in both **policy-only** (Architect speed) and **`320/4` search** modes at matched wall-clock compute.

### Phase 3 — Fast Specialists & Multi-Fidelity Architect Pipeline
1. **Cheap Specialist Forks (Minutes, Not 19 Hours):**
   - Fork per-archetype specialists from the Phase 2 `v3` Generalist using **low-LR KL-anchored PPO (`250k–500k` steps)** with `DeckPoolWrapper` over the archetype's `CandidatePool` + that archetype's `extra_shards` puzzles (optionally freezing the shared `CardEncoder` / attention trunk for extra stability).
   - Reserve targeted search bursts strictly for archetypes that fail `search_exam` or underperform their PFSP target (bandit / weakest-first scheduling rather than uniform alphabetical round-robin).
2. **Two-Stage Adaptive Gating (Replaces Fixed 40-Game Gate):**
   - **Stage A (Seconds):** `200`-game policy-only screen + archetype `search_exam` check. Reject clear regressions immediately without paying MCTS gate cost.
   - **Stage B (Adaptive SPRT `320/4` Search):** Run paired batches of `20` games; promote immediately if `diff >= +0.10`, reject if `diff <= -0.075`, extend up to `80` games only on close calls. Decouple warm-start on ties/near-ties (`diff > -0.075`).
3. **Architect Multi-Fidelity Loop & Fidelity Benchmark (`code/tools/architect_fidelity_eval.py`):**
   - **Tier 1 (Inner loop):** `DeckSimulator` runs the fast standalone `v3` `.onnx` LSTM across swap candidates.
   - **Tier 2 (Outer loop):** Paired `320/4` search shootout on Base Deck + Top-K Architect finalists.
   - **Key Metric:** Spearman rank correlation $\rho$ between Tier-1 `.onnx` deck rankings and Tier-2 search rankings on controlled swap panels. Whenever Tier 1 and Tier 2 disagree on a new flex card, trigger a short targeted search burst + re-distillation on that deck.

---

## 8. Implementation Milestones & Verification Plan

| Milestone | Scope & Key Files | Verification Gate |
| :--- | :--- | :--- |
| **M1: `standard_v3` Tensor & Cross-Profile Engine** | `tensor_profiles/standard/v3.rs`, `observation/tensor_v3.rs`, `observation/mod.rs`, `selfplay/opponents.rs`, `selfplay/driver.rs`, `digimon-engine-py/src/lib.rs`, `pilot_training.py`, `docs/TENSOR_SPEC.md` | Rust unit tests; `fuzz-tensor --profile standard_v3 --fail-on-collision` (**0 collisions**); cross-profile `v3` vs. frozen `v2` self-play & PPO smoke test |
| **M2: `EntityAttentionRecurrentPolicy` & Single-Graph ONNX** | `digimon_gym/agents/entity_policy/` (`card_metadata.py`, `entity_encoder.py`, `pointer_head.py`, `policy.py`), `tools/export_onnx.py`, `digimon-engine/src/inference/lstm_evaluator.rs` | PyTorch vs. ONNX logit/value parity (`max_abs_diff < 1e-4`); CPU latency benchmark vs. legacy `384`-LSTM; slot-permutation equivariance unit test; `search_exam` smoke test |
| **M3: Enhanced Shards, Losses & Aux Heads** | `selfplay/driver.rs` (`root_q.npy`, `sec_margin.npy`, `turns_remaining.npy`, `opp_archetype_id.npy`), `azero_lstm_distill.py` (`--q-mix`, cosine LR, aux losses — building on PR #817's `--kl-anchor-coef`) | Synthetic shard overfitting & gradient flow tests; confirm `Best Epoch > 0` on small 50k-row specialist shard set; confirm `extra_shards` + `avoid_loss` pass on unanchored rows |
| **M4: Phased Generalist + Delayed Legacy League Orchestrator** | `tools/run_v3_hybrid_campaign.py`, adaptive 2-stage gate CLI, `extra_shards` `standard_v3` recompilation for all 53 puzzles | End-to-end 2-gen smoke run on `ex13-small3` (Phase 0 → Phase 1 → Phase 2 vs. frozen `v2` `lstm_ppo_r1.onnx`) with 0 truncations and measurable held-out improvement |
| **M5: Specialist Fork & Architect Fidelity Benchmark** | `tools/architect_fidelity_eval.py`, `DeckPoolWrapper` specialist fork preset | Controlled 10-variant swap panel comparing Spearman $\rho$ vs. `320/4` search for `greedy`, legacy `v2` `.onnx`, and `v3` distilled+PPO `.onnx` |

---

## 9. Implementation & Verification Status (2026-11-28)

All five milestones (**M1–M5**) — plus compact native `standard_v3` (`5,890` floats), board-wide lingering blankets / non-Lv.3 floodgates / `<Succession>` OPT tracking, DigiLab partial-deck Aegis warm-start shards, lossless `SharedCardEncoder` ONNX table-baking, and the EX4-074 Ruin Mode Stay-in-Raising teaching exam — are implemented on branch `mlp_lstm_model_distillation` (merged with `origin/main` `ca41fe1a9` and PR #817 `bd7b4c2da`):

- **`standard_v3` Fuzzer Gate:** `python -m tools.puzzle_lab fuzz-tensor --profile standard_v3 --fail-on-collision` passed **`5/5` core families + `lingering_blanket_ruin_mode` (`6/6` distinguished, `0` collisions)** vs. `3` collisions on `standard_lite_v2` (`delay_armed_vs_placing_turn`, `modifier_active_vs_absent`, and `lingering_blanket_ruin_mode` with `L1 = 0.0` on `v2` vs. `L1 = 5803.7` on `v3`).
- **Model Footprint, Throughput & Time-Saved Benchmark (`code/tools/benchmark_v3_throughput.py`):**
  - Default `EntityAttentionRecurrentPolicy(d_model=128, n_attn_layers=1, card_dim=48, lstm_hidden_size=192)` on compact `standard_v3` (`5,890` floats, hash `sha256:605585e6...`) has **`1,221,609` inference parameters**, exports as a **`7.28 MB`** single-graph baked policy+value `.onnx` (`7.7×` smaller than `55.90 MB` dual-graph `v2` `384`-LSTM), and shrinks shard disk/RAM by **`-37.6%`** (`23.7 KB/row` vs. `37.9 KB/row`).
  - **1-Thread CPU ONNX:** `376.9 dec/s` (`B=1` policy-only, `+19.8%` vs. `384`-LSTM) and **`366.9 dec/s` (`B=1` MCTS policy+value, `2.11×` faster than `384`-LSTM `173.7 dec/s` and `+6%` faster than `192`-LSTM `346.1 dec/s`)**; `616.7 dec/s` at `B=4` (`+4.5%` vs. `384`-LSTM).
  - **Distillation (2k rows):** `0.71 s/epoch` on CUDA (`-20.2%` faster than `384`-LSTM `0.89 s/epoch`).
  - **Live Release Rust MCTS (`320/64/4`, `ex13-small3`):** **`31.26 s/game` (`0.166 s/row`)** vs. `v2` `384`-LSTM's `40.54 s/game` (`0.245 s/row`) — **`-22.9%` wall-time per game (`-32.3%` per decision row, `+29.7%` projected 16-core `ccx43` games/hr: `1,843` vs. `1,421`)**.
- **Ruin Mode Blanket Exam:** Committed engine-verified [`qa/puzzles/ex4-ruin-mode-stay-in-raising-under-dp-blanket.json`](../../../qa/puzzles/ex4-ruin-mode-stay-in-raising-under-dp-blanket.json) teaching Stay-in-Raising (`action 62`) over promoting a `<5000 DP` body (`avoid: [61]`) while EX4-074's lingering `-DP` blanket persists even after Ruin Mode leaves the field.
- **Operational Runbook:** See [`docs/runbooks/v3-entity-hybrid-campaign.md`](../../runbooks/v3-entity-hybrid-campaign.md).
