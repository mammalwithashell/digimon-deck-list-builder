# `v3.4` Deep-Search `3L-wide` Mastery Campaign Runbook

Operational runbook for taking the `standard_v3` specialist league from strong tactical play (`v3.3` `2L-wide`) to true archetype mastery using:
- **32-core cloud self-play** (Hetzner `ccx53`) with expanded MCTS (`640–800` full sims / `8` PIMC worlds + full search on `Breeding` & `Mulligan`),
- **`3L-wide` Entity-Attention LSTM** (`n_attn_layers=3, d_model=192, ffn_dim=384, n_heads=6, card_dim=48, lstm_hidden_size=256`, `2.63M` params, `~13.5 MB` ONNX),
- **Community DCGO (`DcgoRecorder v0.3.0`) + Aegis human replay corpus** synced from DigitalOcean Spaces,
- **Local RTX 4070 GPU** for all distillation, critic calibration, and Breeding/Mulligan-protected PPO sharpening.

---

## 1. Continue Off `v3_3_gen12` or Start Fresh?

**Recommended: Fresh `3L-wide` weights, warm-distilled offline at Gen 0 (do NOT start cold from random play, and do NOT warm-start MCTS from a collapsed PPO specialist).**

| Option | Pros | Cons | Verdict |
| :--- | :--- | :--- | :--- |
| **Fresh `3L-wide` + Offline Gen-0 Bootstrap** *(train `3L-wide` offline on `v3.3` Gens 10–12 shards + human replays + 96 puzzles)* | Starts Gen 1 already at/above `v3_3_gen12` strength; zero wasted early random gens; unlocks 3-hop attention (`Hand ↔ Trash ↔ Tamer ↔ Board`) at only **`+1%` CPU latency** (`20.9 ms` vs `20.7 ms`); clean, uncollapsed `Breeding`/`Mulligan` priors. | ~20 min local RTX 4070 bootstrap before starting `ccx53`. | **Recommended** for `v3.4` |
| **Continue `v3_3_gen12` (`2L-wide`)** | Zero bootstrap step; can launch `ccx53` immediately. | Stuck at 2 attention layers; must lower `kl_anchor_coef` on Gen 1 so it can break old `v3.3` habits. | Good fallback if staying on `2L-wide` |
| **Cold Scratch (Random Weights)** | Zero inherited biases. | Wastes 3–4 cloud gens (~4 hrs of `ccx53`) rediscovering basic Digimon rules and combat. | **Avoid** |
| **Continue from a PPO Specialist** | High policy-only win rate on one deck. | `Breeding` (`P(promote) ≈ 0.999`) & `Mulligan` priors are already collapsed, starving MCTS PUCT exploration. | **Never** feed directly into MCTS |

---

## 2. Pre-Flight Engineering Gates (Before Spinning Up `ccx53`)

Complete these four checks **before** paying for 32-core cloud compute:

### Gate A — Full Search on `Breeding` & `Mulligan` in Rust MCTS *(Implemented)*
In `code/digimon-engine/src/selfplay/driver.rs` and `digimon-engine-cli selfplay`:
- Flag **`--full-search-strategic-phases`** exempts `Mulligan` and genuine binary `Breeding` promote-vs-stay (`MOVE_FROM_BREEDING` + `PASS`) roots from both `reduced_simulations` and `full_search_fraction`, always running full search (`640–800` sims across `8` worlds with root Dirichlet noise and `policy_weight = 1.0`).
- Routine selection prompts stay at `--reduced-sims 64`.

### Gate B — Phase-Protected PPO (`--breeding-kl-mult`, `--mulligan-kl-mult`, `--binary-phase-ent-coef`) *(Implemented)*
In `code/digimon_gym/agents/maskable_recurrent/maskable_recurrent_ppo.py` and `code/digimon_gym/agents/pilot_training.py`:
- **`--breeding-kl-mult 4.0`** and **`--mulligan-kl-mult 4.0`** multiply per-step anchor KL on genuine `Breeding` and `Mulligan` steps (`episode_starts` + binary keep/redraw mask).
- **`--binary-phase-ent-coef 0.03`** applies extra entropy regularization specifically on binary `Breeding`/`Mulligan` steps so PPO cannot collapse them to `0.999` / `0.000`.

### Gate C — Sync & Build the Expanded Human Replay Corpus (Target: `250+` Clean Games)
Pull all automatic `DcgoRecorder v0.3.0` community uploads from DigitalOcean Spaces and merge with Aegis replays:

```powershell
# 1. Pull new community uploads from Spaces
python code/dcgo-melon-recorder/download_uploads.py `
  --out D:\dcgo-recordings-private\community `
  --decompress

# 2. Convert & triage raw logs (keep 100% replay-clean games only)
python code/dcgo-melon-recorder/triage_recordings.py `
  --raw-dir D:\dcgo-recordings-private\community `
  --out-dir runs/v34_human_clean

# 3. Emit standard_v3 human warm-start / anchor shards
$env:PYTHONPATH = "code"
python code/tools/aegis_corpus.py convert `
  --out-dir runs/aegis_replays `
  --sets EX13,BT27 `
  --use-digilab-api `
  --emit-shards runs/v34_human_shards `
  --tensor-profile standard_v3 `
  --policy-weight 1.0 --loser-policy-weight 0.35 --policy-label-smoothing 0.05
```

### Gate D — Tensor Completeness & Zero-Truncation Hygiene
```powershell
$env:PYTHONPATH = "code"
python -m tools.puzzle_lab fuzz-tensor --profile standard_v3 --fail-on-collision
```
Run a 50-game smoke check on the target deck pool (especially after adding any BT27 cards) and verify **`0` infinite-loop truncations** before launching cloud self-play.

---

## 3. Hardware, Search Budget & Throughput Plan

Split compute across two machines (same proven topology as `v3.3`, upgraded to 32 cores):

| Machine | Role | Spec / Config | Expected Wall Time |
| :--- | :--- | :--- | :--- |
| **Hetzner `ccx53`** (`32` dedicated EPYC vCPUs) | Rust MCTS self-play (`digimon-engine-cli selfplay`) | `32` workers, `full_sims = 640–800`, `worlds = 8`, `evaluation_batch_size = 8`, `full_search_fraction = 0.25`, `cheap_sims = 64–96`, `reduced_sims = 64` (except full on `Breeding`/`Mulligan`), `1,000` games/gen | **`~40–55 min / gen`** |
| **Local RTX 4070** (`12 GB` VRAM) | All CUDA distillation (`3L-wide`), critic calibration, and parallel challenger specialist training | `--seq-batch-size 8`, `~5.5 GB` resident VRAM (no WDDM paging), 4 epochs + `kl_anchor_coef = 0.03` | **`~10–14 min / gen`** (runs challenger specialists *during* the `ccx53` window!) |

**Why `1,000` deeply searched games beats `1,500` shallow games:**
- `8` PIMC worlds × `80–100` sims/world yields much cleaner policy distributions on multi-turn setups (`Assembly`, `DNA`, trash-evos) and stops MCTS from overfitting to topdecks.
- Keeping `1,000` games/gen across a **3–4 gen sliding replay window** still gives the value head **`3,000–4,000` unique terminal outcomes** per distillation pass.

---

## 4. Step-by-Step Campaign Execution

### Phase 0 — Offline `3L-wide` Gen-0 Bootstrap (Local RTX 4070, ~20 min, `$0` Cloud)

Distill a fresh `3L-wide` network from `v3.3` Gens 10–12 searched shards + `runs/v34_human_shards` + verified puzzle shards (`extra_shards_v3_v33`):

```powershell
$env:PYTHONPATH = "code"
python -m digimon_gym.agents.azero_lstm_distill `
  --shards `
    C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3.3-2l-wide-coevolution\gen10\shards `
    C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3.3-2l-wide-coevolution\gen11\shards `
    C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3.3-2l-wide-coevolution\gen12\shards `
    C:\Users\james\Documents\digimon-deck-list-builder-1\runs\extra_shards_v3_v33 `
    runs\v34_human_shards `
  --out runs/v3.4-3l-deep/models/v34_gen0.zip `
  --export-onnx runs/v3.4-3l-deep/models/v34_gen0.onnx `
  --policy-kind entity `
  --n-attn-layers 3 --d-model 192 --ffn-dim 384 --n-heads 6 --card-dim 48 `
  --lstm-hidden-size 256 `
  --epochs 6 --lr 1e-4 --cosine-lr --seq-batch-size 8 `
  --q-mix 0.45 --consistency-coef 0.25 `
  --device cuda
```

**Gen-0 Gate (must pass before launching `ccx53`):**
- Beats Greedy `≥ 95%` (40 games)
- Held-out Value MSE `≤ 0.58`
- New 14 raising/DNA puzzles `≥ 13/14` AND 82 core puzzles `≥ 79/82`
- Parity or better vs `v3_3_gen12.onnx` in a 50-game paired H2H

---

### Phase 1 — 32-Core Deep-Search Co-Evolution (`Gens 1–10`, ~9–11 hrs Total)

1. **Sync `live_league` (all 26 locked `2L-wide` specialists + `v3_3_gen12.onnx`) and `v34_gen0.onnx` to `ccx53`.**
2. **Per-generation opponent mix on `ccx53` (`1,000` games/gen at `640–800` sims / `8` worlds):**
   - `45%` current `v34_gen(N-1)` self-play (searched)
   - `15%` rolling `v3.4` history (`gen(N-2)`, `gen(N-3)`)
   - `40%` archetype-locked 26-specialist `live_league` (hot-swapped whenever a challenger specialist passes the paired held-out gate)
3. **Per-generation distillation on local RTX 4070 (`~12 min`):**
   - **3-gen sliding window** of `v3.4` deep-search shards + `extra_shards_v3_v33` (puzzles) + **human setup anchor** (`runs/v34_human_shards` sampled at ~10% weight on `Mulligan`/`Breeding`/`SelectHand` so human raising/discard discipline never drifts away!).
   - Hyperparameters: `--epochs 4 --lr 4e-5 --cosine-lr --seq-batch-size 8 --q-mix 0.45 --consistency-coef 0.25 --kl-anchor-coef 0.03 --init-from v34_gen(N-1).zip`.
   - Push `v34_genN.onnx` back to `ccx53` for Gen `N+1`.
4. **While `ccx53` runs each 45-min self-play window**, local RTX 4070 trains and gates upgraded `3L-wide` specialists on the bottom / priority archetypes.

---

### Phase 2 — True AlphaZero Specialist Loops (Flagship Mastery)

For your top **5–8 priority decks** (e.g., *Adventure Omni*, *Royal Knights*, *Virus Busters*, *SW*, *ShineGreymon Data Squad*, *TS Mervamon*, *TS Plutomon*, *Medusamon*), do **not** rely on PPO polish alone — run **2–3 dedicated searched specialist iterations** per deck:

1. **Start from `v34_gen10.zip` (NOT a collapsed PPO checkpoint).**
2. **Iteration `k = 1..3` (~25–35 min/iter on `ccx53`):**
   - Generate **`400–600` searched games** (`640–800` sims / `8` worlds, full search on `Breeding` & `Mulligan`) of `<Archetype>` vs all 25 other archetypes in `live_league` (archetype-locked specialist opponents).
   - Distill `3L-wide` on: `archetype_shards[1..k]` + human DCGO games of `<Archetype>` + deck-specific puzzles (4 epochs, `lr = 3e-5`, `q_mix = 0.45`, `kl_anchor_coef = 0.02`).
3. **Optional Sharpening Pass (Gated):**
   - Run a short `50k–100k`-step `MaskableRecurrentPPO` pass **with `--breeding-kl-mult 4.0 --mulligan-kl-mult 4.0`**, followed by `--calibrate-critic-only` (3 epochs on the searched shards) so the value head stays calibrated for MCTS!
4. **Strict Promotion Gate:**
   - Must beat incumbent in a **100-game paired CRN held-out gauntlet** (`50` field + `20` mirror + `30` worst-matchup stress test) **AND** pass the Objective Mastery Gates below.

---

### Phase 3 — Dual-Mode Deployment (Fast Policy + Searched Mastery)

- **Architect v2 Deck Optimization (Bulk Rollouts):** Use the fast **policy-only `3L-wide` `.onnx`** (`~20.9 ms` CPU batched, zero search overhead) for Stages 1–3, and optionally run a **64-sim MCTS Stage-4 tiebreaker** on the top 3 deck finalists when evaluating subtle setup/combo techs (like Assembly or trash-evo cards).
- **Live Play vs Humans (`dcgo-agent`):** Run the calibrated `3L-wide` `.onnx` **with `128–320` sims of test-time MCTS** (`~0.3–1.0s/move`). Combining a sharp `3L-wide` critic with lightweight search is what closes the final gap to top Regional/National-level mastery.

---

## 5. Objective Mastery Exit Gates (How We Know It's Ready)

A specialist is **not** marked "mastered" on Elo alone — it must clear every applicable behavioral gate:

| Gate | `v3.3` Baseline (Measured) | `v3.4` Mastery Target | Diagnostic Tool |
| :--- | :---: | :---: | :--- |
| **Live Breeding Patience** | `0.0%` stay (`148/148` promote) | **`15%–40%` stay** (stack/combo decks) | `audit_50_specialist_games.py` |
| **Warm-LSTM Raising Puzzles** | `1/2` (`v3.3` specialists failed both) | **`≥ 90%`** | `eval_v33_policy_and_puzzles.py` |
| **Mulligan Calibration** | `7` decks pinned at `0%` or `100%` | **`0` decks pinned** (`15%–85%` range) | `audit_50_specialist_games.py` |
| **Early Memory Dumps (`≥ 5` mem, T1–3)** | `0.36 / game` | **`< 0.05 / game`** | `audit_50_specialist_games.py` |
| **Missed Empty-Board Direct Lethal** | `1 / 50` games (`2%`) | **`< 0.2%`** | `audit_50_specialist_games.py` |
| **Early Critic (`T1–T3`) Calibration** | `57.4%` sign acc / `0.988` MSE | **`≥ 68%` sign acc / `< 0.75` MSE** | `audit_50_specialist_games.py` |
| **Mid Critic (`T4–T6`) & OTK Blindspots** | `65.1%` sign acc / `8%` OTK blindspots | **`≥ 78%` sign acc / `< 2%` blindspots** | `audit_50_specialist_games.py` |
| **Archetype Mechanic Probes** | AdvOmni Assembly pitch = random (`11%–28%`); VB trash-evo `0/30` | **AdvOmni `> 2×` random pitch**; VB/Examon/DS mechanics active | Per-archetype probe scripts |
| **26×26 League Floor** | `1400` Elo (`36%`–`77%`) | **`≥ 1430` Elo**, tighter balance | `eval_26x26_specialist_matrix.py` |
| **Human PvP Blind Check (`dcgo-agent`)** | Unverified on `v1.20.0` | Competitive vs strong human pilots (`< 5%` major strategic blunders) | Live DCGO matches + replay audit |

---

## 6. Quick Operational Checklist & Orchestrator Commands

All orchestration is wired in `code/tools/v34_coevolution_driver.py` (using `code/tools/run_remote_selfplay_gen.py` on `ccx53`) and gated by `code/tools/eval_mastery_gates.py`:

```powershell
$env:PYTHONPATH = "code"

# 1. Phase 0 — Offline 3L-wide Gen-0 Bootstrap on local RTX 4070 (~20 min, $0 cloud)
python code/tools/v34_coevolution_driver.py --mode bootstrap `
  --work-dir C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3.4-3l-deep `
  --decks C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\pools\decks.json `
  --heldout-decks C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\pools\heldout_decks.json `
  --bootstrap-shards `
    C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3.3-2l-wide-coevolution\gen10\shards `
    C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3.3-2l-wide-coevolution\gen11\shards `
    C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3.3-2l-wide-coevolution\gen12\shards `
  --extra-shards `
    C:\Users\james\Documents\digimon-deck-list-builder-1\runs\extra_shards_v3_v33 `
    runs\v34_human_shards

# 2. Phase 1 — 32-core ccx53 Deep-Search Co-Evolution (add --dry-run first to inspect!)
python code/tools/v34_coevolution_driver.py --mode coevolve `
  --host root@<ccx53-ip> `
  --work-dir C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3.4-3l-deep `
  --decks C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\pools\decks.json `
  --heldout-decks C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\pools\heldout_decks.json `
  --workers 32 --sims 640 --worlds 8 --eval-batch-size 8 --games-per-gen 1000 `
  --start-gen 1 --end-gen 10

# 3. Phase 2 — Flagship AlphaZero Specialist Loop (3 iters + Breeding/Mulligan-protected PPO sharpen)
python code/tools/v34_coevolution_driver.py --mode specialist `
  --archetype "Adventure Omni" `
  --host root@<ccx53-ip> `
  --work-dir C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3.4-3l-deep `
  --decks C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\pools\decks.json `
  --heldout-decks C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\pools\heldout_decks.json `
  --league-dir C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3.3-2l-wide-coevolution\live_league

# 4. Evaluate Objective Mastery Exit Gates
python code/tools/eval_mastery_gates.py `
  --registry C:\Users\james\Documents\digimon-deck-list-builder-1\models\v3_specialists\registry.json `
  --decks C:\Users\james\Documents\digimon-deck-list-builder-1\runs\v3-ex13-entity\pools\heldout_decks.json `
  --games 50 --out runs\v3.4-3l-deep\mastery_audit.json
```
