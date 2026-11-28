# EX13 Superwide Specialist League — Gen 1 & Gen 2 Progress Report

**Date:** 2026-11-28  
**Snapshot Time:** `18:19 UTC` (`12:19 PM CST`)  
**Compute:** Hetzner `ccx43` (`digimon-ex13-superwide-ccx43`, 16 dedicated AMD EPYC vCPUs, 64 GB RAM, `€0.528/hr`)  
**League Root:** `/opt/digimon-work/specialist-league-ex13-superwide`  
**Base Model (`Gen 0`):** `ex13-superwide-lstm384-r2` (`lstm_ppo_r2.onnx`, `standard_lite_v2`, 9434-float obs, 384-unit LSTM)  
**Controller Commit:** `2504c2da7` (PR #815 — continuation-consistency critic, `avoid_loss`, chain-anchored `extra_shards`, paired promotion gate)

---

## 1. Executive Summary

1. **Round 1 (`Gen 1`, 26 / 26 archetypes) is 100% trained and gated.**
   - Paired 40-game deterministic `Gate Gen 1` (`320` sims / `4` worlds / `0` root noise vs `Gen 0` on the base field) completed **26 / 26**: **`11` promoted to `gen1`**, **`15` kept `gen0`** for `Gen 2` warm-start.
   - Every un-gated `Gen 1` regression spotted in our whitebox / `search_exam` audit (`Galacticmon`, `TS Plutomon`, `ShineGreymon Data Squad`, `Light Hybrid`, `Metal Empire`) was automatically blocked by the paired gate.
2. **53 engine-verified specialist teaching scenarios (`26 / 26` archetypes) were authored, verified, and compiled into PR #815 `extra_shards`.**
   - `53` `studio-puzzle-v1` files (`qa/puzzles/ex13-specialists/*.json`) + `53` `search-exam-v1` files (`qa/search-exams/ex13-*.json`), `53 / 53` verified via `digimon-engine-mcp` `verify_puzzle` (`winner == 1`, all `avoid` lines refuted).
   - Compiled into 26 per-specialist `extra_shards/<slug>/` bundles on `ccx43` (`15,624` total rows, `7,413` `chain_anchored_rows`, `2,061` `avoid_edges`, plus `policy_weight=0.0` LSTM `(h, c)` warm-up rows across `prefix_actions`).
3. **Round 2 (`Gen 2`) is actively running at full 16 workers (`8 / 26` trained, `7 / 26` gated, `0` truncations).**
   - `extra_shards` (`0.7%–1.3%` row share, capped at `10%`), `avoid_loss` (`~0.3–0.8 -> <0.03`), and `--consistency-coef 0.25` are all active in `[lstm_distill]`.
   - Early `Gate Gen 2` results (`7 / 26`): **`Chronicle`** (`0.425` vs `gen0 0.400`, `+0.025` — reversing its `Gen 1` regression) and **`Gallantmon`** (`0.450` vs `gen0 0.400`, `+0.050` — breaking its `Gen 1` tie) have already promoted to `gen2`. `Galacticmon` doubled its win rate from `0.075` (`Gen 1`) to `0.150` (`Gen 2`).

---

## 2. Training Configuration (`Gen 1` → `Gen 2..4`)

| Parameter | Value | Notes |
| :--- | :--- | :--- |
| Archetypes | `26` EX13 decks | Alphabetical rotation |
| Self-play games / gen / specialist | `600` | `16` workers, `chunk_games=4` (`150` chunks) |
| Search budget (training) | `320` sims, `4` worlds, `pimc`, `--reduced-sims 64`, `--full-search-fraction 0.25`, `--macro-substeps 16` (`min_prior=0.85`) | `~0.27x` cost vs full search |
| Distillation (`azero_lstm_distill`) | `4` epochs, `lr=1e-4`, `seq_batch_size=16`, `weight_decay=3e-4`, `value_label_smoothing=0.1`, `value_holdout_fraction=0.2` | Restores best held-out epoch |
| Replay window | `3` generations (`600` games/gen cap) | `Gen 2` fits over `Gen 1 + Gen 2` (`~40k–65k` rows) |
| PR #815 curriculum levers (new in `Gen 2`) | `--extra-shards extra_shards/<slug>`, `--max-extra-shard-share 0.10`, `--consistency-coef 0.25` | `avoid_loss` + `chain_anchor_idx` active |
| Paired promotion gate (`enable-gate`) | `40` paired games (`40` challenger + `40` champion), `320` sims, `4` worlds, `temperature=0`, `root_noise_epsilon=0` | Promotes iff paired mean diff `> 0` |
| Measured cadence on `ccx43` | `~30.8 min` train (`~24–29m` self-play + `~5–7m` CPU distill) + `~12.4 min` gate = **`~43–46 min / specialist`** | `~18–20h` per full generation + gate |

---

## 3. Round 1 (`Gen 1`) Paired Promotion Gate Results (`26 / 26`)

| # | Archetype | `Gen 1` Score | `Gen 0` Score | Diff | Verdict | Champion Entering `Gen 2` |
| :-: | :--- | :-: | :-: | :-: | :--- | :-: |
| 1 | Adventure Omni | `0.650` | `0.400` | **`+0.250`** | **PROMOTED** | `gen1` |
| 2 | Dynasmon | `0.650` | `0.450` | **`+0.200`** | **PROMOTED** | `gen1` |
| 3 | UlforceVeedramon | `0.525` | `0.325` | **`+0.200`** | **PROMOTED** | `gen1` |
| 4 | Examon | `0.525` | `0.375` | **`+0.150`** | **PROMOTED** | `gen1` |
| 5 | TS Gear Forest | `0.850` | `0.725` | **`+0.125`** | **PROMOTED** | `gen1` |
| 6 | TS Vulcanusmon | `0.550` | `0.425` | **`+0.125`** | **PROMOTED** | `gen1` |
| 7 | Royal Knights | `0.750` | `0.675` | **`+0.075`** | **PROMOTED** | `gen1` |
| 8 | Medusamon | `0.500` | `0.425` | **`+0.075`** | **PROMOTED** | `gen1` |
| 9 | Imperialdramon (UG) | `0.325` | `0.250` | **`+0.075`** | **PROMOTED** | `gen1` |
| 10 | SW | `0.700` | `0.650` | **`+0.050`** | **PROMOTED** | `gen1` |
| 11 | Rose Rave | `0.425` | `0.400` | **`+0.025`** | **PROMOTED** | `gen1` |
| 12 | Gallantmon | `0.575` | `0.575` | `0.000` | Kept `gen0` (tie) | `gen0` |
| 13 | Jesmon | `0.325` | `0.350` | `-0.025` | Kept `gen0` | `gen0` |
| 14 | TS Plutomon | `0.500` | `0.525` | `-0.025` | Kept `gen0` | `gen0` |
| 15 | Virus Busters | `0.450` | `0.475` | `-0.025` | Kept `gen0` | `gen0` |
| 16 | Chronomon | `0.550` | `0.600` | `-0.050` | Kept `gen0` | `gen0` |
| 17 | Metal Empire | `0.675` | `0.725` | `-0.050` | Kept `gen0` | `gen0` |
| 18 | Toho Braves | `0.825` | `0.875` | `-0.050` | Kept `gen0` | `gen0` |
| 19 | TS Jupitermon | `0.700` | `0.750` | `-0.050` | Kept `gen0` | `gen0` |
| 20 | TS Mervamon | `0.750` | `0.825` | `-0.075` | Kept `gen0` | `gen0` |
| 21 | Glowing Dawn | `0.350` | `0.450` | `-0.100` | Kept `gen0` | `gen0` |
| 22 | Three Musketeers | `0.400` | `0.500` | `-0.100` | Kept `gen0` | `gen0` |
| 23 | Chronicle | `0.375` | `0.525` | `-0.150` | Kept `gen0` | `gen0` |
| 24 | Galacticmon | `0.075` | `0.225` | `-0.150` | Kept `gen0` | `gen0` |
| 25 | Light Hybrid | `0.275` | `0.475` | `-0.200` | Kept `gen0` | `gen0` |
| 26 | ShineGreymon Data Squad | `0.475` | `0.725` | `-0.250` | Kept `gen0` | `gen0` |

**Summary:** `11 / 26` promoted (`42.3%`), `15 / 26` retained `Gen 0`.

---

## 4. Round 2 (`Gen 2`) Live Progress (`8 / 26` Trained, `7 / 26` Gated)

| # | Archetype | Warm Start | Train Time | Total Rows (`extra_shards`) | Best Epoch | `Gate Gen 2` Score | Diff | Verdict |
| :-: | :--- | :-: | :-: | :-: | :-: | :-: | :-: | :--- |
| 1 | Adventure Omni | `gen1` | `33.5m` | `56,488` (`461`) | `0 / 4` | `0.500` vs `gen1 0.525` | `-0.025` | Kept `gen1` |
| 2 | **Chronicle** | `gen0` | `30.4m` | `50,303` (`459`) | `1 / 4` | **`0.425` vs `gen0 0.400`** | **`+0.025`** | **PROMOTED `gen2`** |
| 3 | Chronomon | `gen0` | `37.3m` | `65,390` (`681`) | `0 / 4` | `0.575` vs `gen0 0.625` | `-0.050` | Kept `gen0` |
| 4 | Dynasmon | `gen1` | `26.9m` | `46,219` (`476`) | `2 / 4` | `0.575` vs `gen1 0.625` | `-0.050` | Kept `gen1` |
| 5 | Examon | `gen1` | `31.0m` | `55,205` (`544`) | `1 / 4` | `0.525` vs `gen1 0.525` | `0.000` | Kept `gen1` (tie) |
| 6 | Galacticmon | `gen0` | `29.8m` | `45,198` (`393`) | `1 / 4` | `0.150` vs `gen0 0.200` | `-0.050` | Kept `gen0` |
| 7 | **Gallantmon** | `gen0` | `26.9m` | `39,339` (`272`) | `1 / 4` | **`0.450` vs `gen0 0.400`** | **`+0.050`** | **PROMOTED `gen2`** |
| 8 | Glowing Dawn | `gen0` | `30.2m` | `51,398` (`697`) | `0 / 4` | *gating now* | — | *in progress* |

**Key Observations in `Gen 2`:**
- Zero truncated/excluded games across all `4,800` collected `Gen 2` games so far.
- `extra_shards` are mixing cleanly (`0.7%–1.3%` share) with `avoid_loss` dropping rapidly (`~0.3–0.8 -> <0.03`) and `consistency_loss` converging (`~0.015 -> 0.008`).
- Both `Chronicle` and `Gallantmon` (which failed/tied `Gate Gen 1`) promoted in `Gen 2` after adding `extra_shards` + `--consistency-coef 0.25`.
- Remaining ETA (at `~44 min / specialist`): `~13.5h` for remaining `18.5` `Gen 2` specialists (`~01:50 AM CST` tonight), plus `~19h` each for `Gen 3` and `Gen 4`.

---

## 5. Diagnostic Findings (`search_exam`, Whitebox & `fuzz-tensor`)

1. **`Gen 0` vs `Gen 1` `search_exam --seeds 4` Audit (53 scenarios across all 26 archetypes):**
   - **Breakthroughs:** `Toho Braves Gen-1` jumped `0/4 -> 3/4` seeds chosen (`4/4` `>=50%` visits, `Q=+0.61`) on Stay-in-Raising; `SW Gen-1` jumped `0/4 -> 2/4` on Stay-in-Raising; `TS Mervamon Gen-1` (`1/4 -> 4/4`, `Q=+0.96`) and `Royal Knights Gen-1` (`1/4 -> 4/4`, `Q=+0.77`) solved their Type-B lethals. Across all 26 archetypes, 1 round of specialist training raised `P(action 62 Stay in Raising)` by `4.4x–10.8x` (`~0.6–0.9% -> 3–10.2%`).
   - **Regressions caught:** `Galacticmon Gen-1` (`4/4 -> 0/4`, `-0.37` 4-step Vemmon tuck valley) and `TS Plutomon Gen-1` (`4/4 -> 0/4`, Main evo over `Cerberusmon` mid-attack `Dark Field` chain) — directly motivating PR #815's paired gate + `--consistency-coef 0.25` + `extra_shards`.
2. **ShineGreymon Data Squad Whitebox (`plasticity_probe`):**
   - On `ex13-shinegreymon-stay-in-raising-into-5sec-otk`, `SG-Gen1`'s critic already preferred Stay-in-Raising (`+0.44` vs `-0.01` for premature promote), while the policy prior still favored promoting; `plasticity_probe` flipped `P(action 62)` from `5.7% -> 68.5%` in 10 Adam steps, confirming the policy head has full plasticity and simply lacked supervised/avoid gradient signal (now supplied by `extra_shards`).
3. **Tensor Observability (`tools.puzzle_lab fuzz-tensor --profile standard_lite_v2`):**
   - Single-frame `obs` cleanly distinguishes `opt_spent_vs_unspent`, `facedown_vs_faceup_source`, and `linked_vs_unlinked`, but has `l1_diff == 0.0` on `delay_armed_vs_placing_turn` and `modifier_active_vs_absent` — confirming that recurrent LSTM `(h, c)` warm-up trajectories across the placing turn are essential for `<Delay>` puzzles.

---

## 6. Accompanying Tooling & Exam Corpus Changes in This PR

- **53 EX13 Specialist Teaching Scenarios (`26 / 26` archetypes):**
  - `qa/puzzles/ex13-specialists/*.json` (`53` `studio-puzzle-v1` puzzles)
  - `qa/search-exams/ex13-*.json` (`53` `search-exam-v1` exams, all verified with `verify_puzzle`)
- **Board-State Studio Exam Review UI & Play-Through Controls:**
  - Backend review & sidecar notes persistence (`GET /studio/search-exams`, `PUT /studio/search-exams/{exam_id}/review` → `qa/search-exams/_review_notes.json`) in `code/server/routers/studio.py`.
  - `EXAM REVIEW` tab in Board-State Studio (`ExamReviewView.tsx`, `useSpeechToText.ts`) with status workflow (`Unreviewed`, `Approved`, `Needs Fix`, `Flagged`), Web Speech API voice-to-text dictation, auto-save, Markdown export, and Zustand-persisted selection across tab switches.
  - Interactive `Play Through Exam Line` stepper (`↺ Start`, `← Back`, `Step →`, `▶ Play / ⏸ Pause`), `← Prev Exam` / `Next Exam →` workspace header controls, and live stack/breeding/trash/security inspection in Play mode (`StudioPage.tsx`).

---

## 7. Chronomon A/B Recipe Benchmark (`384` KL-Distill, KL-PPO, & `192`/`128` Student LSTMs)

Using Chronomon's already-collected `Gen 1 + Gen 2` shards (`300` proc dirs = `1,200` games, `65,390` rows) + `chronomon` `extra_shards` on a local RTX 4070 (`code/tools/cloud_search/benchmark_specialist_recipes.py`), we compared 5 arms (all evaluated on 1-thread CPU ONNX throughput, 80-game seat-balanced policy-only H2H vs `Gen 0`, and both Chronomon `search_exam --seeds 4` exams):

| Arm | Hidden / Size | ONNX Speed (1-thread CPU) | Distill Best Epoch | Policy H2H vs `Gen 0` (`80` games) | `search_exam` (`Stay-in-Raising` / `Destroy Mode`) | Value Curve Calibration |
| :--- | :--- | :---: | :---: | :---: | :---: | :--- |
| **`baseline_gen2`** (`ccx43` `lr=1e-4`, no KL) | `384` / `29.6 MB` | `407 dec/s` (`1.0x`) | `0 / 4` *(overfit)* | **`60.0%`** (`48–32`) | Pass (`4/4`) / Pass | `+0.09 → +1.00` |
| **`kl_distill_384`** (`lr=4e-5`, `bs=32`, `kl=0.03`) | `384` / `29.6 MB` | `435 dec/s` (`1.1x`) | **`3 / 4`** *(monotonic)* | **`58.8%`** (`47–33`) | Pass (`4/4`) / Pass | **`+0.07 → +1.00` (cleanest)** |
| **`kl_distill_384_ppo`** (`+120k` KL-PPO, `kl=0.03`) | `384` / `29.6 MB` | `415 dec/s` (`1.0x`) | — | `56.2%` (`45–35`) | Pass (`4/4`) / Pass | `+0.49 → +1.00` (optimistic) |
| **`student_lstm_192`** (cold-start + `kl=0.10`) | `192` / `13.7 MB` | **`1,004 dec/s` (`2.5x`)** | `4 / 6` | `46.3%` (`37–43`) | Pass (`4/4`) / Pass | `+0.50 → +1.15 → +1.00` |
| **`student_lstm_192_ppo`** (`+120k` KL-PPO, `kl=0.03`) | `192` / `13.7 MB` | **`1,004–1,603 dec/s` (`2.5–4.0x`)** | — | `47.5%` (`38–42`) | Pass (`4/4`) / Pass | `+0.65 → +1.18 → +1.00` |
| **`student_lstm_128`** (cold-start + `kl=0.10`) | `128` / `9.1 MB` | **`2,079 dec/s` (`4.9x`)** | `3 / 6` | `40.0%` (`32–48`) | Fail (`0/4` `[61]`) / Pass | `+0.37 → +1.19 → +1.00` |

### Recipe Decisions Adopted for `Gen 3+` & Architect
1. **Specialist League (`384`-unit):** Switch to `lr=4e-5`, `seq_batch_size=32`, `kl_anchor_coef=0.03` (eliminates `Best Epoch = 0 / 4` overfitting while keeping `avoid_loss -> 0.000` and cleanest value calibration), and set `warm_start_revert_threshold = -0.075` so 1–2 game flips in the 40-game search gate do not throw away genuinely stronger checkpoints (like Chronomon `Gen 2`, which beat `Gen 0` `60.0%` policy-only). Skip mandatory per-gen PPO in the search loop when warm-starting from PPO-hardened `Gen 0`.
2. **Architect Fast Pilot (`192`-unit):** `192`-unit LSTM is the clear sweet spot (`2.5–4.0x` faster CPU ONNX, `13.7 MB`, `4/4` exam pass, full `<Delay>` recurrence), whereas `128`-unit lost Stay-in-Raising discipline (`0/4`). Rather than cold-starting `192` per deck from 1,200 games, distill one `192`-unit generalist student from the combined `Gen 1 + Gen 2` multi-archetype shards (`~31,000+` games), then specialize per deck.
3. **Inference Fix:** Updated `OnnxLstmPolicy` (`code/digimon_gym/inference/onnx_policy.py`) to auto-detect `h_in.shape[-1]` instead of hardcoding `hidden_size=256`.

