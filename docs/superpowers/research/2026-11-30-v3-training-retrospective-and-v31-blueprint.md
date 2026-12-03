# v3 Training Retrospective & From-Scratch Blueprint (`v3.1` `2L-wide`)

**Date:** 2026-11-30  
**Branch / PR:** `mlp_lstm_model_distillation` (PR #818)  
**Scope:** Empirical lessons from `v3-r1`, `v3-r2` (Gens 1–10 + 26 specialists + 26×26 H2H), Phase 3.5 Searched Specialist Burst (8 decks), and the `1L` vs `2L-wide` vs `3L-wide` architecture ablation.

---

## 1. Empirical Highlights Driving This Blueprint

### Generalist Progression (`standard_v3`, `5,890` floats, inline policy+value ONNX)
- **`v3-r2` (`1L, d128, ffn256, 4h, LSTM 192`, `7.3 MB` ONNX):**
  - Human warm-start (`46` clean Aegis/DCGO games) + `77` compiled puzzles (`14,613` rows) + upgraded 20-model league (`frozen_league_r3`) drove monotonic heldout Policy CE improvement across all 10 generations without plateauing:
    - `Gen 6`: `ce = 1.1538`, vs `base_r2` (`320/4`) `49.0%` (`+9.6%` over `v3-r1`), Main-phase human agreement `51.1%` (`+4.5%`).
    - `Gen 7 → Gen 10` (against `frozen_league_r3`, `6,000` searched games, **`0` truncations** after `BT26-079` fix):
      - `Gen 7`: `ce = 1.1379`, `mse = 0.6061` (vs `0.9764` const), `avoid = 0.0001`, vs Greedy `97.5%`
      - `Gen 8`: `ce = 1.1341`, `mse = 0.6310` (vs `0.9797` const), `avoid = 0.0000`, vs Greedy `97.5%`
      - `Gen 9`: `ce = 1.1303`, `mse = 0.6003` (vs `0.9921` const), `avoid = 0.0000`, vs Greedy `100.0%` (`40-0`)
      - `Gen 10`: `ce = 1.1255` (ep3 `1.1248`), `mse = 0.6124` (vs `0.9882` const), `avoid = 0.0000`, vs Greedy `95.0%`

### Phase 3.5 Searched Specialist Burst (8 Decks × 320 `320/4` Games, `0` Truncations)
- 50-game paired policy-only A/B vs `v3-r2` PPO specialists against all 25 other specialists (`800` total games):
  - **Promoted (5/8):** `Glowing Dawn` (`+8.0%`, `42% → 50%`), `TS Jupitermon` (`+6.0%`, `50% → 56%`), `Examon` (`+4.0%`, `52% → 56%`), `Toho Braves` (`+4.0%`, `68% → 72%`), `TS Mervamon` (`+2.0%`, `60% → 62%`).
  - **Kept `v3-r2` PPO (3/8):** `Medusamon` (`0.0%`, tie at `58%`), `Galacticmon` (`-4.0%`, `38% → 34%`, only won `27.8%` of searched games), `Royal Knights` (`-10.0%`, `68% → 58%` despite `77.5%` searched WR — soft MCTS visit targets dulled an already-crisp deterministic PPO policy).
  - **Net impact:** `+1.3%` ungated (`54.5% → 55.8%`) vs **`+3.0%` gated** (`54.5% → 57.5%`).
  - **Disproved hypothesis:** Phase 3.5 did **not** restore Raising patience (`98.6%–100.0%` promote stayed unchanged) because MCTS started from an already-collapsed PPO prior (`P(promote) ≈ 0.999`), starving "stay in Raising" of PUCT exploration visits.

### Architecture Scaling Ablation (`1L` vs `2L-wide` vs `3L-wide`)
Offline 6-epoch CUDA distillation on RTX 4070 (`seq_batch_size=8`, `~5 GB` VRAM, `~14.5 min` each) from `1,900` pooled shards (`gen7–gen10` + 5 winning Phase 3.5 bursts + `77` puzzles), evaluated on `468` paired games (`0` truncations):

| Model | Params / ONNX | CPU `b=16` | Heldout CE | Heldout MSE | H2H vs `v3_gen10_1L` (`104g`) | Gauntlet vs 26 Specs (`52g`) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| `v3_gen10_1L` (`1L, d128, H192`) | `1.23M` / `7.3 MB` | `15.5 ms` | `1.1255` | `0.6124` | — | `25.0%` (`13-39`) |
| **`v3_2l_wide` (`2L, d192, H256`)** | `2.33M` / `~12 MB` | `20.7 ms` | **`1.0911`** | **`0.6101`** | **`58.7%` (`61-43`)** | **`36.5%` (`19-33`, `+11.5%`)** |
| `v3_3l_wide` (`3L, d192, H256`) | `2.63M` / `~13.5 MB` | `20.9 ms` | `1.0906` | `0.6154` | `59.6%` (`62-42`) | `36.5%` (`19-33`, `+11.5%`) |

- Direct `2L-wide` vs `3L-wide`: **`54-50` (`51.9%` for `2L-wide`)** with better value MSE, smaller ONNX, and faster training.
- First live MCTS gen on `ccx43` (`v3.1` `2L-wide` Gen 1): **`69.4 min` total** (essentially identical wall time to `1L`'s `68 min`), `0` truncations, **all-time best value MSE `0.5576` vs `1.0233` const** (`45.5%` variance explained), total heldout loss **`1.6840`**, vs Greedy `97.5%`.

---

## 2. From-Scratch Blueprint: What Stays the Same

1. **Observation & Export Contract:** `standard_v3` (`5,890` floats, `0` fuzz-tensor collisions) + single-graph inline policy+value ONNX (`(obs, h, c) -> (logits, value, h, c)`).
2. **Reward Contract:** Pure terminal `±1.0` (`terminal_strategic_v1`) with zero dense shaping hacks.
3. **3-Stage Pipeline:**
   - **Phase 0–2:** MCTS generalist against a delayed, diverse opponent league (`frozen_league` + rolling self-play).
   - **Phase 3:** Local GPU `MaskableRecurrentPPO` specialists (`+20%` to `+42%` policy-only lift in `~20 min/deck`).
   - **Phase 3.5:** Strictly **A/B-gated** searched specialist distillation.
4. **Human Warm-Start + Verified Puzzle Shards (`avoid_loss`):** High-leverage priors for multi-step lines and anti-blunder constraints.
5. **Zero-Truncation Engine Hygiene:** Audit and fix infinite no-op loops (like `BT26-079`) before burning cloud MCTS hours.
6. **Split Compute:** Multi-core CPU (`ccx43`, 16 workers) for Rust MCTS self-play + local GPU (RTX 4070) for PPO specialists and CUDA distillation.

---

## 3. From-Scratch Blueprint: What Changes from Day 1

1. **Start directly on `2L-wide` (`n_attn_layers=2, d_model=192, ffn_dim=384, n_heads=6, lstm_hidden_size=256`).**
   - Skip `1L` entirely. 2-layer attention enables 2-hop board/hand line evaluation at virtually the same wall-clock gen time (`~69 min/gen`).
2. **Offload ALL distillation from CPU to GPU (`seq_batch_size=8–12` on 12 GB VRAM).**
   - CPU distillation ate `~30–35 min` of every `69 min` gen on `ccx43` (~50% of cloud cost). On RTX 4070, keeping `seq_batch_size` at `8–12` holds VRAM around `~5 GB / 12 GB` with zero Windows shared-VRAM paging.
3. **Add `--breeding-kl-mult` (`~4.0×`) to Phase-3 PPO (`MaskableRecurrentPPO`).**
   - Identify genuine promote-vs-stay turns directly from `action_masks` (`legal[:, 61] & legal[:, 62]`) and weight `kl_per_step` harder on `Breeding` (and `Mulligan`) while keeping `Main` & `Selection` looser (`~0.04–0.06`). Preserves conditional Raising selectivity and keeps PUCT exploration alive for Phase 3.5.
4. **Plan for `10–12` generalist gens and increase PIMC worlds (`4 → 8–16`).**
   - Generalist CE was still falling at Gen 10, and `4` worlds lets MCTS overfit to known topdecks instead of learning expected-value "play to your outs" decisions over unknown deck order.
5. **Scale the human-replay corpus before Phase 0 (`46 → 250+` clean games).**
   - Prioritize high-level games featuring **behind-on-board / missing-piece** turns, **clap-back board clears**, and deep trigger-stacking chains (humans average `18.7` decisions/turn vs bot's `11.1`).
6. **Tighter rules for Phase 3.5 Searched Specialist Distillation:**
   - Only run on decks scoring **`>50%` under search** (skip losing teachers like `Galacticmon` at `27.8%`).
   - Run MCTS from a **non-collapsed prior** (generalist or Breeding-KL-anchored PPO).
   - Always keep the **per-deck A/B promotion gate**, and consider a short `20k–50k`-step PPO sharpening pass after distillation for crisp deterministic decks (e.g., `Royal Knights`).
7. **Upfront engineering cleanups:**
   - Expose `--ffn-dim` and `--n-heads` on `code/tools/run_v3_hybrid_campaign.py` CLI.
   - Guard `0.0 * -inf` inside `_cached_anchor_kl_loss` (`code/digimon_gym/agents/azero_lstm_distill.py`) so `kl_anchor` never logs `nan`.
