# v3.5 → v3.7 KataGo Training Campaigns & Architect Studies

Time-stamped engineering log and operational reference for the **December 2026** `EntityAttentionRecurrentPolicy` (`standard_v3`, `5,890` floats, `ACTION_SPACE_SIZE = 2,192`) campaigns spanning:

1. **Architecture & Human-Replay Ablation (`4L → 12L`)** — why `6L-d192-H256` (`3.52M` params) is the scaling sweet spot and why 1-hot human replays are held out for evaluation rather than mixed 1:1 into MCTS distillation.
2. **`v3.6` Generalist (`6L-d192-H256`, `Gen 0 → Gen 10`)** — `12,000` `960/6` co-evolution games on multi-GPU fleet.
3. **`v3.6` Season-2 Specialist League (`27` BT27 Archetypes)** — `32,400` lockstep `960/6` games (`23/27` promoted) followed by the **zero-cloud KataGo distillation upgrade** (`19/27` promoted, `25/27` staged).
4. **`v3.7` KataGo Generalist (`6L-d192-H256`, `Gen 0 → Gen 10`)** — our reigning champion (**`v3.7 Gen 8`**, `+86.8` BT Elo on DigiLab Top-12 Tier-1 meta and `+51.9` BT Elo over `v3.6 Gen 8` on the 27-deck ladder).
5. **Post-`v3.7` Architect Deck-Optimization Studies** — DATA SQUAD ShineGreymon, Virus Busters BT27 Lv.4 & Option sweep, and Royal Knights (`P-255 Omnimon Incursion` + `BT27-104 King Drasil`) including a local 2-round RTX 4070 specialist run.

For the underlying v3 entity-attention architecture and earlier v3.4 strategic-phase search design, see [v3-entity-hybrid-campaign.md](v3-entity-hybrid-campaign.md) and [v34-deep-search-3l-mastery.md](v34-deep-search-3l-mastery.md).

---

## 1. Architecture Depth Scaling & Human-Replay Ablation (`4L → 12L`)

- **Corpus:** `10,800` peak champion-round `960/6` specialist games + `1,000` `v3.5 Gen 10` games (`~752k` rows, fixed `15%` game-level holdout split, `seed=3600`), post-PR-#824 engine.
- **Evaluation:** `7,300` paired-CRN `0`-sim games jointly fit via Bradley-Terry Elo anchored at `v3.5 4L Gen 10 = 0.0 Elo`.

| Rank | Model (`EntityAttentionRecurrentPolicy`) | Params / ONNX | Held-Out Loss (`CE` / `MSE`) | BT Elo (vs `v3.5 Gen 10`) | vs `26-Spec League` (`200g`) | RTX 4070 `B=64` |
|---:|---|---|---|---:|---:|---:|
| **1** | **`6L-d192-H256` (`old` extra shards)** | `3.52M` / `16.1 MB` | **`1.7130`** (`1.0511` / **`0.6619`**) | **`+32.9`** | **`121–79` (`+74.1`)** | `2.31 ms` |
| 2 | `6L-d256-H384` (`old`) | `6.23M` / `26.4 MB` | `1.7147` (`1.0460` / `0.6687`) | `+18.9` | `106–94` (`+20.9`) | `2.70 ms` |
| 3 | `6L-d192-H256` (`hr` +1-hot human mix) | `3.52M` / `16.1 MB` | `1.7176` (`1.0511` / `0.6665`) | `+9.5` | `108–92` (`+27.9`) | `2.33 ms` |
| 4 | `4L-d192-H256` (`hr`) | `2.93M` / `13.8 MB` | `1.7221` (`1.0525` / `0.6696`) | `+7.5` | `111–89` (`+38.4`) | `1.95 ms` |
| 5 | `12L-d192-H256` (`hr`) | `5.30M` / `23.0 MB` | `1.7136` (`1.0513` / `0.6623`) | `+5.3` | `119–81` (`+66.8`) | `3.46 ms` |
| 6 | `8L-d192-H256` (`hr`) | `4.12M` / `18.4 MB` | `1.7206` (`1.0521` / `0.6685`) | `+4.8` | `117–83` (`+59.6`) | `2.66 ms` |
| 7 | `10L-d192-H256` (`hr`) | `4.71M` / `20.7 MB` | `1.7176` (`1.0523` / `0.6652`) | `+1.7` | `111–89` (`+38.4`) | `3.15 ms` |
| 8 | `v3.5 4L Gen 10` (anchor) | `2.93M` / `13.8 MB` | — | `0.0` | `46–54` (`-27.9`, `100g`) | `1.95 ms` |

**Key findings:**
1. **`6L-d192-H256` (`ffn=384, heads=6`) is the canonical production architecture.** Scaling past `6L` to `8L/10L/12L` or widening to `d=256, H=384` produced no Elo gain while adding `+14%` to `+49%` inference latency and faster value-head overfitting.
2. **Keep 1-hot human replays out of MCTS distillation targets.** Mixing 1-hot human replay targets at `policy_weight=1.0` directly into soft MCTS visit distributions regressed `6L-d192` by `-23.4` BT Elo (`-36.6` direct `400g` Elo). Use the clean human corpus (`86` completed / `<=1`-security DCGO+Aegis games, `9,533` non-forced decisions) strictly as a **zero-leakage behavioral evaluation benchmark** (Top-1/Top-3 human agreement, `Evo`-vs-`Atk` balance, critic MSE).

---

## 2. `v3.6` Generalist (`6L-d192-H256`, `Gen 0 → Gen 10`)

- **Gen-0 Warmstart:** Distilled on `1.51M` pure specialist + generalist rows (`23,600` games, `weight_decay=5e-4`, zero human replay mixing).
- **Co-Evolution Fleet (`108` workers, `4` GPUs):** Local RTX 4070 (`16` workers) + `3×` RunPod Secure Cloud GPUs (`28–32 vCPU`, `/tmp` local NVMe, `max_slots=32` with all `27/27` companion `.zip` checkpoints hot in FP16 CUDA-Graph VRAM).
- **Sustained Throughput:** `3,800–4,462` `960/6` games/hr (`1,200` games in `16–19 min/gen`).
- **Recipe:** `5`-gen sliding window (`100%` pure `v3.6` from Gen 5 onward), `selfplay_prob=0.60`, `legacy_share=0.40` vs 26 Season-1 specialists + `v3.5 Gen 10`, `3` epochs/gen (`lr=2.5e-5` cosine, `wd=5e-4`, `q_mix=0.50`, `kl_anchor_coef=0.03`).

| Gen | Held-Out Loss | Policy CE | Value MSE | Held-Out vs Greedy (`40g`) | Joint BT Elo (`6,400g`, vs `v3.5 Gen 10`) |
|---:|---:|---:|---:|---:|---:|
| Gen 0 | `1.6697` | `1.0349` | `0.6348` | — | `+40.5` |
| Gen 1 | `1.6180` | `1.0208` | `0.5972` | `39–1` (`97.5%`) | — |
| Gen 5 | `1.5666` | `1.0034` | `0.5633` | `40–0` (`100%`) | **`+63.8`** |
| Gen 7 | `1.5834` | `0.9972` | `0.5862` | `40–0` (`100%`) | `+53.6` |
| **Gen 8** | `1.5475` | **`0.9891`** | `0.5584` | `40–0` (`100%`) | **`+62.3`** (`239–161` / `+68.6` vs `v3.5 Gen 10`) |
| Gen 9 | `1.5209` | `0.9971` | `0.5238` | `40–0` (`100%`) | `+49.7` |
| **Gen 10** | **`1.5069`** | `0.9948` | **`0.5120`** | `40–0` (`100%`) | `+48.7` (`232–168` / `+56.1` vs `26-Spec`) |

**Takeaway:** `v3.6 Gen 8` hit the lowest `policy_ce` (`0.9891`) and peaked at `0`-sim (`+41.9 Elo` over `v3.6 Gen 10` direct `400g`), while `v3.6 Gen 10` achieved the sharpest value critic (`0.5120` MSE). `v3.6 Gen 8` was selected as the Season-2 specialist parent.

---

## 3. `v3.6` Season-2 Specialist League & Zero-Cloud KataGo Distillation Upgrade

### Stage A — Lockstep 3-Round Season-2 Specialist League (`32,400` MCTS Games)
- **Protocol:** `27` BT27 archetypes × `3` lockstep rounds × `400` `960/6` games (`1,200` games/deck), gated on `120g` Hard/Swing/Best matrix-stratified paired-CRN `0`-sim gates (`0` mirrors) seeded from the `v3.6 Gen 8` `27 × 27` matchup matrix.
- **Fleet & Spend:** Local RTX 4070 + `2×` RTX 3090 + `1×` RTX PRO 4500 (`~17.2 hrs`, `~2,450 g/hr`, `0` failed slices, `$30.30` total RunPod spend).
- **Result:** **`23 / 27` (`85.2%`)** unique archetypes promoted (`R1: 12/27`, `R2: 14/27`, `R3: 19/27`). Biggest breakouts vs `v3.6 Gen 8`: `Examon (+13.3pp)`, `TS Plutomon (+7.5pp)`, `Imperialdramon UG (+7.5pp)`, `Dynasmon (+6.7pp)`, `Toho Braves (+5.8pp)`, `TS Vulcanusmon (+5.8pp)`.

### Stage B — KataGo Policy Pruning & Sharpening Upgrade (`$0.00` Cloud, Local RTX 4070)
Wired `--policy-prune-min-share 0.03` and `--policy-target-power 1.75` into `code/digimon_gym/agents/azero_lstm_distill.py` (`_normalize_policy_target`), `code/tools/run_fleet_specialists.py`, and `code/tools/v34_coevolution_driver.py` to strip PUCT exploration noise tails before distilling into the `0`-sim policy head.

- **Re-distillation:** Re-distilled all `27` archetypes locally on RTX 4070 (`~140 min` total, `$0.00` cloud) over their saved cumulative `1,200` `960/6` Season-2 shards (`lr=4e-5`, `kl=0.015`, `epochs=6`) and gated on strict **`240g` Hard/Swing/Best paired-CRN `0`-sim gates** (`6,480` gate games total).
- **Result:**
  - **`19 / 27` (`70.4%`)** beat their reigning Season-2 champion (avg **`+1.71pp`** across all 27, **`+2.96pp`** across the 19 promoted; avg **`+3.15pp`** vs `v3.6 Gen 8` base), including unlocking 2 previously unpromoted decks (`Adventure Omni +5.42pp`, `Virus Busters +0.83pp`).
  - **Total staged specialists:** **`25 / 27` (`92.6%`)**.
  - **League-vs-League `400g` paired-CRN `0`-sim H2H:**
    - `KataGo Season-2 League` vs `Original Season-2 League`: **`211–189` (`52.8%`, `+19.1 Elo`)**
    - `KataGo Season-2 League` vs `v3.6 Gen 8`: **`204–196` (`51.0%`, `+6.9 Elo`)**

---

## 4. `v3.7` KataGo Generalist (`6L-d192-H256`, `Gen 0 → Gen 10`)

- **Gen 0 (`$0.00` cloud, RTX 4070, `44.3 min`):** Warmstarted from `v3.6 Gen 8` over `25,200` pure `6L` `960/6` games (`Season-2 R2+R3` across all 27 decks + `v3.6 Gen 8–10` = `~1.47M` non-forced rows, zero human replay mixing) with KataGo targets (`prune=0.03, power=1.75, q_mix=0.50, kl=0.015, lr=6e-5, 4 epochs`). Immediately beat `v3.6 Gen 8` **`220–180` (`+34.9 Elo`)**.
- **Co-Evolution (`Gen 1 → Gen 10`, `12,000` new `960/6` games):** `3×` RunPod RTX PRO 4500 SECURE (`28–32 vCPU`) + local RTX 4070 (`16` workers), `3,225–3,805 g/hr` (`~19–22 min/gen`), `60%` self-play / `40%` legacy vs the `27`-model `KataGo Season-2 Champion League + v3.6 Gen 8/10`, `5`-gen sliding window (`100%` pure `v3.7` from Gen 5 onward).

| Gen | Window Mix | Self-Play (`1,200`g) | Held-Out Loss | Policy CE | Value MSE |
|---:|---|---|---:|---:|---:|
| Gen 0 | `25,200`g warmstart (`$0`) | — | `1.4394` | `0.8527` | `0.5868` |
| Gen 1 | `20% v3.7` | `19.7m` (`3,655 g/h`) | `1.3230` | `0.8143` | `0.5087` |
| Gen 2 | `40% v3.7` | `18.9m` (`3,805 g/h`) | `1.3201` | `0.7997` | `0.5205` |
| Gen 3 | `60% v3.7` | resumed (`1,200`g) | `1.3555` | `0.7618` | `0.5937` |
| Gen 4 | `80% v3.7` | `20.3m` (`3,548 g/h`) | `1.2793` | `0.7363` | `0.5430` |
| Gen 5 | `100% v3.7` | `19.6m` (`3,676 g/h`) | `1.2581` | `0.6997` | `0.5584` |
| Gen 6 | `100% v3.7` | `21.3m` (`3,379 g/h`) | `1.2310` | `0.6813` | `0.5497` |
| Gen 7 | `100% v3.7` | `20.0m` (`3,591 g/h`) | `1.1918` | `0.6603` | `0.5314` |
| **Gen 8 (Champion)** | **`100% v3.7`** | `21.9m` (`3,288 g/h`) | **`1.1554`** | `0.6391` | **`0.5163`** |
| Gen 9 | `100% v3.7` | `21.3m` (`3,381 g/h`) | `1.1988` | `0.6346` | `0.5642` |
| Gen 10 | `100% v3.7` | `22.3m` (`3,225 g/h`) | `1.1695` | **`0.6219`** | `0.5476` |

### `v3.7 Gen 8` Multi-Benchmark Verification (`0%` Mirrors, True Deck+Seat Swap)
1. **DigiLab Top-12 Human-Meta Tier-1 Showdown (`2,800g`):** **`+86.8` BT Elo over `v3.5 Gen 10`** (`250–150` / `62.5%` / `+88.7` direct), beating `v3.6 Gen 8` (`207–193`, `+12.2`), `KataGo Season-2 League` (`204–196`, `+6.9`), and `v3.7 Gen 10` (`214–186`, `+24.4`).
2. **Full 27-Deck Pool (`400g`):** **`222–178` (`55.5%`, `+38.4 Elo`)** over `v3.6 Gen 8` (`+51.9` Joint BT Elo on the `5,200`-game ladder; `~+114 Elo` over `v3.5 Gen 10`).
3. **Unseen Held-Out Decklists (`heldout_decks.json`, `400g`):** **`212–188` (`53.0%`, `+20.9 Elo`)** over `v3.6 Gen 8`.
4. **Zero-Leakage 86-Game Human Corpus (`9,533` decisions):**
   - `v3.6 Gen 8`: Top-1 `54.15%` (winners `55.12%`), MSE `0.9857`, `Evo/Atk = 40.4% / 42.8%`.
   - **`v3.7 Gen 8`:** Top-1 **`55.13%`** (winners **`56.18%`**), MSE `0.9829`, **`Evo/Atk = 43.8% / 39.8%`** (humans `40.5% / 39.1%` — eliminated the rookie-rush bias).
   - `v3.7 Gen 10`: Top-1 `55.20%`, Top-3 `88.29%`, MSE **`0.9524`**, `Evo/Atk = 44.2% / 38.9%`.

---

## 5. Post-`v3.7` Architect Studies & Local Specialist Methodology (`$0.00` Cloud)

Three full-scale paired-CRN Architect optimization studies were run locally against the DigiLab Top-12 Tier-1 KataGo Champion field (`0%` draws, `max_steps=800`, dual-pilot verified across each deck's specialist and `v3.7 Gen 8`):

| Archetype Study | Total Eval Games | Key Verified Finding | Pilot Usage Audit Lesson |
|---|---:|---|---|
| **DATA SQUAD ShineGreymon** | `20,406` | `-1 BT27-035, -1 LM-064, -1 BT26-091 → +2 BT27-030 (4x), +1 BT25-087 (2x)` gained **`+6.14pp` (`p=0.0124`)** on `602g` Specialist and **`+4.18pp` (`p=0.0110`)** pooled (`1,324g`). | Audited `LM-064 Bobbing Training` (`50–73%` wasted `<Delay>` on empty/no-target boards — pilot blind spot!) and `BT27-035` Option side (`16–17%` legitimate casts vs `TS Jupitermon`). |
| **Virus Busters BT27 Lv.4 & `EX12-069` Option** | `19,852` | `3 Kaus / 2 Wezen / 4 Betel / 4 Garurumon` (`0` Greymon, `0` Gatomon) on the 13-Lv.3/10-Lv.5 shell ranked `#1` on **both** pilots (`50.31%` pooled `1,084g`, **`+6.03pp, p=0.0021`** vs Heavy-BT27; `53.02%, +9.00pp` on Gen 8). Sweeping `0–4x EX12-069` confirmed `0–1x` optimal (`0x` edged `+1.82pp, p=0.285`). | Audited `EX12-069` (`64%` cast, `65–88%` `-3`-cost play, `100%` security free play — zero pilot blind spots). |
| **Royal Knights (`P-255 Omnimon Incursion` + `BT27-104 King Drasil`)** | `20,572` + `480` trained | Trained a dedicated **2-round local RTX 4070 KataGo specialist** (`480` `960/6` games on a balanced 6-list RK pool `0/0, 3/0, 4/0, 0/3, 3/2, 3/3` initialized from `v3.7 Gen 8`; promoted R2 at **`+4.4pp`**, pushed `Base_P0_K0` to **`72.30%`** on `460g` fresh non-mirror seeds). Even after training, both `P-255` and `BT27-104` cap at **`0–1x`** tech over `EX13-076` (`1x+1x: -4.69pp p=0.013`, `2x P-255: -5.17pp p=0.004`, `2x+2x: -6.57pp p=0.0008`; never cut `EX11-071` or `BT20-100`). | Discovered ONNX `SharedCardEncoder` pre-baked table requires refreshing unseen card rows (`P-255` `idx 4634`) from `cards.json` (jumped cosine similarity to `BT13-110` from `0.07 → 0.62` and nearly doubled `[Main]` casts `0.58 → 1.14`/game drawn). Also exposed `BT27-104` Start-of-Main tuck blind spot (`BT13-112` buried under non-`King Drasil_7D6` Tamer). |

### Operational Checklist for Future New-Card Architect Runs
1. **Verify official printed card text** before authoring YAML or interpreting card interactions (do not rely on pre-release leaks/ingests).
2. **Refresh `SharedCardEncoder` static features** when evaluating newly added card IDs against existing exported `.onnx` checkpoints (otherwise unseen registry indices default to all-zero static vectors).
3. **Always run a live step-by-step usage audit** on newly added or 1-of cards before trusting win-rate deltas — separates real card weakness from pilot blind spots.
4. **If a blind spot is found, run a balanced-pool local KataGo specialist** (`~480` `960/6` games across `0x` through `4x` ratios so ratio-exposure bias stays zero; ~1.1 hr on local RTX 4070 at `$0.00` cloud), then re-audit and re-verify on disjoint paired-CRN seeds (`0%` mirrors).
