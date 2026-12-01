# `standard_v3` Entity-Attention LSTM & Hybrid Campaign Runbook

Operational and architectural guide for training, exporting, evaluating, and benchmarking `standard_v3` entity-centric recurrent pilots (`EntityAttentionRecurrentPolicy`) with single-graph combined policy+value ONNX inference and delayed frozen legacy (`v2`) sparring leagues.

- **Design Spec:** [2026-11-28-entity-v3-hybrid-distillation-design.md](../superpowers/specs/2026-11-28-entity-v3-hybrid-distillation-design.md)
- **Observation Layout:** [TENSOR_SPEC.md](../TENSOR_SPEC.md) (`### standard_v3`)
- **Action Contract:** [ACTION_SPEC.md](../ACTION_SPEC.md) (unchanged: `ACTION_SPACE_SIZE = 2192`, `SCHEMA_VERSION = 2`)

---

## 1. Architecture Overview

Legacy `v2` models (`MaskableMlpLstmPolicy` + `CardEmbeddingExtractor`) concatenate all 604 embedded card IDs and 8,830 scalars into a single flat vector and project it through a dense `Linear(18494, features_dim)` input layer and a flat `Linear(H, 2192)` action head, exported as two separate ONNX graphs (`model.onnx` + `model.value.onnx`).

The `v3` stack replaces both ends with a compact, permutation-equivariant entity architecture:

```text
standard_v3 flat tensor (5,890 floats — 38–40% smaller than v2 9,434 / 9,874)
  ├─ SharedCardEncoder (frozen 32-dim printed card features from data/cards.json + 16-dim learned ID residual -> card_dim=48;
  │                     pre-baked into a single lossless lookup initializer at ONNX export)
  ├─ Entity Encoders (shared weights across slots; strict permutation equivariance)
  │    ├─ global_tok (1):       global[48] (incl. 13-float active combat context) + player_summary[2][28] (incl. 19 floodgates & lingering DP sum) -> d_model=128
  │    ├─ perm_tok (30):        15 own + 15 opp permanents (56-float header + top_card + sum-pooled 2 linked_card_ids + mean/max pooled 12 sources) -> d_model=128
  │    ├─ hand_tok (30):        30 own hand cards (12 scalars + card_emb) -> d_model=128
  │    └─ zone_tok (7):         mean/max pools over own/opp trash, own/opp face-up sec, revealed, own decklist, and active_lingering_effects[8][8] -> d_model=128
  ├─ Core Pre-LN Self-Attention (1 layer, 4 heads, ffn=256 over 68 tokens with key-padding mask)
  ├─ Pending-Choice Cross-Attention (32 pending rows [56 floats] attending onto the 68 core tokens)
  ├─ Shared LSTM Core (H=192, shared_lstm=True) over pooled [global, my_perms, opp_perms, hand, zones/lingering]
  ├─ FactorizedPointerHead (exact static (B, 2192) logits):
  │    ├─ PLAY_HAND (0..30), HAND_EFFECT (30..60), DNA (63..93) from conditioned hand_tok
  │    ├─ ATTACK (100..310) via bilinear Q(my_perm[0..14]) · K([opp_perm[0..14], sec_target])
  │    ├─ DIGIVOLVE (400..850) via bilinear Q(hand[0..30]) · K(my_perm[0..15])
  │    ├─ FIELD_EFFECT (1000..1150) from my_perm[0..15] -> 10 sub-slots
  │    ├─ TRASH_EFFECT (1150..1195) & SOURCE_SELECT (2000..2192) from conditioned card/source tokens
  │    ├─ Scalar/global actions (60..62, 93..95, 99, 59) + pending choice residual scatter onto exact raw action_id
  ├─ Inline Value Head: Linear(H + d_model -> d_model -> 1)  [exported on the SAME ONNX graph]
  └─ Training-Only Auxiliary Heads (dropped at ONNX export): sec_margin, turns_remaining, opp_archetype_logits
```

### Measured Footprint, Throughput & Time-Saved Benchmark vs. Legacy `v2`

Measured apples-to-apples on idle local CPU + CUDA (`code/tools/benchmark_v3_throughput.py`, release `digimon-engine-cli selfplay` with production `320` sims / `64` reduced / `25%` full / `4` worlds / `B=4` / `macro-substeps 16` on `data/training_pools/ex13-small3/decks.json`):

| Metric | Legacy `v2` Flat `384`-LSTM (`standard_lite_v2`, 9,434) | Legacy `v2` Flat `192`-LSTM (`standard_lite_v2`, 9,434) | **`v3` Entity-Attention (`standard_v3`, 5,890)** | **`v3` vs. `v2` `384`-LSTM (Current `ccx43` Prod)** |
|---|---:|---:|---:|---:|
| ONNX Graphs | 2 (`actor` + `.value`) | 2 (`actor` + `.value`) | **1 (`value_head: "inline"`, baked `SharedCardEncoder`)** | **Half the graph passes** |
| Inference Params / Total ONNX Size | `9.21M` / `55.90 MB` | `3.95M` / `25.83 MB` | **`1.22M` / `7.28 MB`** | **`7.7×` smaller ONNX** |
| Shard Footprint (`MB / 100k rows` / live `B/row`) | `3,598.8 MB` / `37.9 KB` | `3,598.8 MB` / `37.9 KB` | **`2,246.9 MB` / `23.7 KB`** | **`-37.6%` disk & RAM** |
| 1-Thread CPU ONNX `B=1` Policy-Only (Architect Tier-1) | `314.7 dec/s` | `701.0 dec/s` | **`376.9 dec/s`** | **`+19.8%` faster** |
| 1-Thread CPU ONNX `B=1` MCTS Policy+Value | `173.7 dec/s` | `346.1 dec/s` | **`366.9 dec/s`** | **`2.11×` faster** (`+6%` vs `192`) |
| 1-Thread CPU ONNX `B=4` MCTS Policy+Value | `590.1 dec/s` | `1,373.6 dec/s` | **`616.7 dec/s`** | **`+4.5%` faster** |
| Distillation (`s/epoch`, 2k rows, CUDA / CPU) | `0.89s` / `8.49s` | `0.41s` / `5.92s` | **`0.71s` / `12.63s`** | **`20.2%` faster on GPU** |
| Live Release Rust MCTS `320/64/4` (`s/game`, 1 core) | `40.54 s/game` (`0.245 s/row`) | `23.53 s/game` (`0.160 s/row`) | **`31.26 s/game` (`0.166 s/row`)** | **`-22.9%` wall-time/game (`-32.3%` per row)** |
| Projected 16-Core `ccx43` (`games/hr` / `hr per 1,500g`) | `1,421 g/hr` / `1.06 hr` | `2,448 g/hr` / `0.61 hr` | **`1,843 g/hr` / `0.81 hr`** | **`+29.7%` higher throughput** |

Because policy and value share one ONNX graph (`(obs, h_in, c_in) -> (logits, value, h_out, c_out)`) and `SharedCardEncoder` (`static_table + id_embedding + proj`) is losslessly pre-baked into a single lookup initializer at ONNX export (`code/tools/export_onnx.py`), Rust `BatchedLstmPolicyValueEvaluator` runs a single forward pass per MCTS leaf batch (`critic_session: None`) while policy-only `OnnxLstmPolicy` consumers fetch `["logits", "h_out", "c_out"]` by name unchanged.

---

## 2. `standard_v3` & Tensor Completeness Gate (`fuzz-tensor`)

Before running a campaign, `standard_v3` is gated by `puzzle-lab fuzz-tensor`:

```bash
PYTHONPATH=code python -m tools.puzzle_lab fuzz-tensor \
  --profile standard_v3 \
  --fail-on-collision
```

Verified results across the 5 core single-frame rule families:

| Rule Family | `standard_lite_v2` | `standard_v3` | Surfacing Fields in `standard_v3` |
|---|---|---|---|
| `opt_spent_vs_unspent` | Distinguished | **Distinguished** | `<Succession>`-aware & linked-card deduplicated `opt_total`, `opt_used`, per-source `opt_state` (both own & opp permanents) |
| `delay_armed_vs_placing_turn` | **COLLISION** (`L1=0`) | **Distinguished** (`L1=2.40`) | `turn_played_delta` (`17`), `placed_this_turn` (`18`), `delay_armed` (`19`) |
| `modifier_active_vs_absent` | **COLLISION** (`L1=0`) | **Distinguished** (`L1=1.00`) | 24 permanent modifier/suppression/keyword bits (`29..55`, incl. `CannotUnsuspend`, Venusmon `CannotActivateWhenDigivolving/WhenAttacking`, `CannotSuspend`, `CannotBeAttackedBySecurityAttackChanged`) |
| `facedown_vs_faceup_source` | Distinguished | **Distinguished** | Source redaction + `facedown_source_count` (`10`) + `has_facedown_source` (`11`) + remaining deck counts |
| `linked_vs_unlinked` | Distinguished | **Distinguished** | `linked_count` (`12`) + **2 visible `linked_card_id`s** (`13..14`) |

`standard_v3` also surfaces:
- **Board-wide lingering blankets (`active_lingering_effects[8][8]` + `player_summary[27]`):** `FloatingMassModifier`s (EX4-074 ShineGreymon: Ruin Mode `-5000 DP`, BT25-059 / BT26-032 Ceresmon) and `DynamicTriggeredGrant`s (EX1-068 Ice Wall!) with `source_card_id` embedded by `SharedCardEncoder`, visible even after the source leaves the field or on an empty board.
- **19 player-level floodgates (`player_summary[8..26]`):** `cannot_gain_memory`, `cannot_play_digimon_by_effect`, `cannot_use_option_cards`, `cannot_activate_{on_play,when_digivolving,when_attacking,main_or_sec}`, `cannot_unsuspend_phase`, normalized `cannot_play_digimon_dp_cap / DP_NORM`, etc.
- **Active combat context (`global_features[35..48]` + `is_current_attacker`/`is_current_defender`),** `effective_dp`/`dp_modifier_delta`/`effective_sa_delta`/`effective_level`/`is_digimon_now`/`cannot_be_blocked`, per-hand effective play cost / min legal digivolve cost / breeding & battle evo flags, exact raw pending-choice `action_id`, multi-hot `DigimonAndTamer`/`DigiEgg` source kinds, and fair-information `remaining_unseen` / `in_hand` / `in_trash` counts in `own_original_decklist`.

---

## 3. Cross-Profile Frozen Legacy League (`v3` vs. Frozen `v2`)

Because `ACTION_SPACE_SIZE = 2192` (`SCHEMA_VERSION = 2`) is unchanged across `v2` and `v3`, a `standard_v3` learner can spar directly against frozen `standard_lite_v2` champions without re-training or converting legacy checkpoints:

- **Rust self-play (`digimon-engine-cli selfplay`):** Each opponent entry in `search-opponent-pool-v1` supports an optional `"observation_profile"` field (or auto-resolves it from `<model>.onnx.meta.json`). Seat A builds `standard_v3` observations (`5,890`) and emits only learner rows; Seat B builds `standard_lite_v2` (`9,434`) observations for its frozen opponent (`mode: "policy_lstm"` or `"search"`).
- **Python PPO (`pilot_training.py`):** `make_agent_opponent_fn` reads the opponent's `.onnx` contract metadata and fetches Seat 2 observations via `game.get_board_tensor_for_profile(2, opp_profile)`.
- **Delayed introduction:** `run_v3_hybrid_campaign.py` keeps frozen `v2` models **off** during Phase 0 and Phase 1 so the fresh `v3` policy learns clean `v3`-grounded habits first, then ramps frozen `v2` opponents in Phase 2 (`15% -> 30%` via PFSP weighting) strictly as **sparring opponents** (never teacher-distilled).

---

## 4. Shard Sidecars, Distillation & Critic Re-Calibration

Rust self-play (`code/digimon-engine/src/selfplay/driver.rs`) emits four backward-compatible sidecars alongside every `selfplay-shards-v1` shard:

- `root_q.npy` (`float32`): MCTS root value estimate from the mover's perspective (blended with terminal `z` via `--q-mix`, default `0.40`).
- `sec_margin.npy` (`float32`): `(my_sec - opp_sec) / 5.0` clamped to `[-1, 1]` at game end (`--aux-margin-coef 0.10`).
- `turns_remaining.npy` (`float32`): normalized plies remaining until terminal (`--aux-turns-coef 0.05`).
- `opp_archetype_id.npy` (`int32`): opponent deck-pool index for opponent belief modeling (`--aux-belief-coef 0.10`).

### Standalone Distillation (`azero_lstm_distill.py`)

```bash
PYTHONPATH=code python -m digimon_gym.agents.azero_lstm_distill \
  --shards runs/v3/gen1/shards runs/v3/gen2/shards \
  --out runs/v3/gen2/model.zip \
  --export-onnx runs/v3/gen2/model.onnx \
  --policy-kind entity \
  --d-model 128 --card-dim 48 --n-heads 4 --n-attn-layers 1 --ffn-dim 256 \
  --lstm-hidden-size 192 \
  --epochs 4 --lr 4e-5 --cosine-lr --seq-batch-size 32 \
  --q-mix 0.40 --consistency-coef 0.25 --kl-anchor-coef 0.03 \
  --init-from runs/v3/gen1/model.zip \
  --device cuda
```

### Post-PPO Critic Re-Calibration Guard

KL-anchored PPO (`--policy-kind entity --tensor-profile standard_v3`) improves policy win rate rapidly but can drift the value head's `terminal_outcome` calibration needed by MCTS. Before exporting a PPO-updated checkpoint back into MCTS search, freeze the actor/trunk and re-calibrate only `entity_value_head` on recent search shards:

```bash
PYTHONPATH=code python -m digimon_gym.agents.azero_lstm_distill \
  --shards runs/v3/gen2/shards \
  --init-from runs/v3/ppo/final.zip \
  --out runs/v3/ppo/final_calibrated.zip \
  --export-onnx runs/v3/ppo/final_calibrated.onnx \
  --calibrate-critic-only \
  --epochs 3 --lr 3e-4 --q-mix 0.40 --device cuda
```

---

## 5. Phased Campaign & Architect Fidelity Benchmark

### Dry-Run / Plan Inspection (runs live `fuzz-tensor` Phase 0 gate)

```bash
PYTHONPATH=code python code/tools/run_v3_hybrid_campaign.py \
  --work-dir runs/v3_ex13_smoke \
  --decks data/training_pools/ex13-small3/decks.json \
  --heldout-decks data/training_pools/ex13-small3/heldout_decks.json \
  --frozen-v2-league path/to/v2_champ1.onnx path/to/v2_champ2.onnx \
  --dry-run
```

### Live Campaign Launch (with Optional Phase-0 Aegis Human Warm-Start Shards)

First, optionally harvest & emit `standard_v3` Phase-0 warm-start shards from public Aegis replays with DigiLab partial decklist completion (avoiding `BT1-010` / `BT1-001` starter-deck filler):

```bash
PYTHONPATH=code python code/tools/aegis_corpus.py convert \
  --out-dir runs/aegis_replays \
  --sets EX13,BT27 \
  --use-digilab-api \
  --emit-shards runs/aegis_v3_shards \
  --tensor-profile standard_v3 \
  --policy-weight 1.0 --loser-policy-weight 0.35 --policy-label-smoothing 0.05
```

Then launch the phased campaign (`--warmstart-shards` is pooled into **Phase 0 only** and never leaks into Phase 1+ MCTS replay windows):

```bash
PYTHONPATH=code python code/tools/run_v3_hybrid_campaign.py \
  --work-dir runs/v3_ex13_entity_g0 \
  --decks data/training_pools/ex13-superwide-20261127/decks.json \
  --heldout-decks data/training_pools/ex13-superwide-20261127/heldout_decks.json \
  --warmstart-shards runs/aegis_v3_shards \
  --frozen-v2-league path/to/v2_r2.onnx path/to/v2_spec1.onnx \
  --phase1-gens 2 --total-gens 6 --games-per-gen 1500 --device cuda
```

### Architect Multi-Fidelity Rank-Correlation Benchmark

Measures how faithfully fast Tier-1 pilots (standalone `v3` `.onnx`, `v2` `.onnx`, `greedy`) reproduce Tier-2 MCTS deck-variant rankings (Spearman ρ, Kendall τ, Top-1/Top-3 overlap, and disagreement lists for targeted re-distillation):

```bash
PYTHONPATH=code python code/tools/architect_fidelity_eval.py \
  --variants path/to/variants.json \
  --opponents data/training_pools/ex13-small3/decks.json \
  --oracle-model runs/v3_ex13_entity_g0/champion.onnx \
  --tier1-pilot v3_entity=runs/v3_ex13_entity_g0/champion.onnx \
  --tier1-pilot greedy=greedy \
  --out runs/v3_ex13_entity_g0/architect_fidelity.json
```

---

## Recommended `v3.1` (`2L-wide`) Architecture & Operational Notes (2026-11-30)

Empirical ablations across the 26-archetype EX13 pool (see [2026-11-30-v3-training-retrospective-and-v31-blueprint.md](../superpowers/research/2026-11-30-v3-training-retrospective-and-v31-blueprint.md)) established the following operational defaults for new `standard_v3` campaigns:

- **Default Architecture (`2L-wide`):** `n_attn_layers=2, d_model=192, ffn_dim=384, n_heads=6, card_dim=48, lstm_hidden_size=256` (`2.33M` params, `~12 MB` ONNX). Outperformed `1L` Gen 10 (`1.23M` params) **`58.7%` (`61–43`)** head-to-head and **`+11.5%`** against all 26 active specialists, while running at nearly the same `~69 min/gen` wall time on `ccx43` and cutting held-out value MSE to **`0.5576`** in Gen 1.
- **GPU Distillation Sizing (12 GB VRAM):** Keep `--seq-batch-size 8` to `12` when distilling `2L-wide`/`3L-wide` over long Digimon sequences on a 12 GB GPU (`~5 GB` resident VRAM, avoiding Windows WDDM shared-VRAM paging).
- **Phase 3.5 Searched Specialist Distillation:** Only run searched specialist bursts on decks scoring `>50%` under MCTS search, and **always gate promotion per-deck** against the `v3` PPO specialist on paired unseen games (5/8 flagship decks improved `+2%` to `+8%`, while soft MCTS visit targets can dull already-sharp deterministic PPO policies like Royal Knights without a follow-up PPO sharpening pass).
- **Raising Patience under PPO:** Policy-only PPO collapses `Breeding` promote priors to `~99–100%` unless anchored harder on `Breeding`/`Mulligan` than `Main`; avoid running Phase 3.5 MCTS from a `0.999`-collapsed promote prior if Raising selectivity is desired.
