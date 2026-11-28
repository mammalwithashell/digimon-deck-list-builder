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
standard_v3 flat tensor (9,746 floats)
  ├─ SharedCardEncoder (frozen 32-dim printed card features from data/cards.json + 16-dim learned ID residual -> card_dim=48)
  ├─ Entity Encoders (shared weights across slots)
  │    ├─ global_tok (1):       global[64] + player_summary[64] + decision_context[64] -> d_model=128
  │    ├─ perm_tok (30):        15 own + 15 opp permanents (header + top_card + mean/max pooled 12 sources) -> d_model=128
  │    ├─ hand_tok (30):        30 own hand cards (scalars + card_emb) -> d_model=128
  │    └─ zone_tok (6):         mean/max pools over own/opp trash, own/opp face-up sec, revealed, own decklist -> d_model=128
  ├─ Core Pre-LN Self-Attention (1 layer, 4 heads, ffn=256 over 67 tokens with key-padding mask)
  ├─ Pending-Choice Cross-Attention (32 pending rows attending onto the 67 core tokens)
  ├─ Shared LSTM Core (H=192, shared_lstm=True) over pooled [global, my_perms, opp_perms, hand, zones]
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

### Measured Footprint & CPU ONNX Speed vs. Legacy `v2`

| Model | Observation Profile | ONNX Graphs | Inference Params | Total ONNX Size | 1-Thread CPU ONNX Speed |
|---|---|---|---:|---:|---:|
| Legacy flat `384`-LSTM | `standard_lite_v2` (9,434) | 2 (`actor` + `.value`) | ~14.8M combined | `59.2 MB` (`29.6 × 2`) | `407–435 dec/s` actor only (~`215 dec/s` MCTS) |
| Legacy flat `192`-LSTM | `standard_lite_v2` (9,434) | 2 (`actor` + `.value`) | ~6.8M combined | `27.4 MB` (`13.7 × 2`) | `1,004–1,603 dec/s` actor only (~`550 dec/s` MCTS) |
| **`EntityAttention(d=128,1L,H=192)`** | **`standard_v3` (9,746)** | **1 (`value_head: "inline"`)** | **`1,236,729`** | **`7.36 MB`** | **`417.9 dec/s` combined policy + value** |

Because policy and value share one ONNX graph (`(obs, h_in, c_in) -> (logits, value, h_out, c_out)`), Rust `BatchedLstmPolicyValueEvaluator` runs a single forward pass per MCTS leaf batch (`critic_session: None`), while policy-only `OnnxLstmPolicy` consumers fetch `["logits", "h_out", "c_out"]` by name unchanged.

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
| `opt_spent_vs_unspent` | Distinguished | **Distinguished** | `opt_total`, `opt_used`, per-source `opt_state` |
| `delay_armed_vs_placing_turn` | **COLLISION** (`L1=0`) | **Distinguished** (`L1=2.40`) | `turn_played_delta` (`27`), `placed_this_turn` (`28`), `delay_armed` (`29`) |
| `modifier_active_vs_absent` | **COLLISION** (`L1=0`) | **Distinguished** (`L1=1.00`) | 16 permanent modifier/keyword bits (`38..53`, incl. `CannotUnsuspend`) |
| `facedown_vs_faceup_source` | Distinguished | **Distinguished** | Source redaction + `has_facedown_source` (`54`) + remaining deck counts |
| `linked_vs_unlinked` | Distinguished | **Distinguished** | `linked_count` |

`standard_v3` also surfaces `effective_dp`, `dp_modifier_delta`, `effective_sa_delta`, `summoning_sick`, per-hand effective play cost / min legal digivolve cost / breeding & battle evo flags, exact raw pending-choice `action_id`, multi-hot `DigimonAndTamer`/`DigiEgg` source kinds, and fair-information `remaining_unseen` / `in_hand` / `in_trash` counts in `own_original_decklist`.

---

## 3. Cross-Profile Frozen Legacy League (`v3` vs. Frozen `v2`)

Because `ACTION_SPACE_SIZE = 2192` (`SCHEMA_VERSION = 2`) is unchanged across `v2` and `v3`, a `standard_v3` learner can spar directly against frozen `standard_lite_v2` champions without re-training or converting legacy checkpoints:

- **Rust self-play (`digimon-engine-cli selfplay`):** Each opponent entry in `search-opponent-pool-v1` supports an optional `"observation_profile"` field (or auto-resolves it from `<model>.onnx.meta.json`). Seat A builds `standard_v3` observations (`9746`) and emits only learner rows; Seat B builds `standard_lite_v2` (`9434`) observations for its frozen opponent (`mode: "policy_lstm"` or `"search"`).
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

### Live Campaign Launch

```bash
PYTHONPATH=code python code/tools/run_v3_hybrid_campaign.py \
  --work-dir runs/v3_ex13_entity_g0 \
  --decks data/training_pools/ex13-superwide-20261127/decks.json \
  --heldout-decks data/training_pools/ex13-superwide-20261127/heldout_decks.json \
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
