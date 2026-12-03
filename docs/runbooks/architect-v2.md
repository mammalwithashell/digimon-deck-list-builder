# Architect v2 — Operator Runbook

Operational guide for running **Architect v2** (Meta- & Pilot-Aware Deck Optimizer) end to end — from Monday-night local store scouting and `standard_v3` specialist pilots through Pairwise Surrogate training, Meta-Attention + Hindsight Meta Replay (HMR) policy training, Multi-Fidelity SPRT verification, and the DeckBuilder Workbench UI.

For full architectural rationale, tensor layouts, and mathematical specifications, see [`docs/superpowers/specs/2026-11-28-architect-v2-meta-pilot-aware-design.md`](../superpowers/specs/2026-11-28-architect-v2-meta-pilot-aware-design.md).
For `standard_v3` generalist & specialist pilot training details, see [`docs/runbooks/v3-entity-hybrid-campaign.md`](./v3-entity-hybrid-campaign.md).

---

## 1. End-to-End Workflow Overview

```text
1. v3 Generalist (.zip/.onnx)
       │
       ▼  (run_v3_phase3_specialists.py --flex-variants 8 + --calib-shards-dir)
2. Calibrated v3 Specialist Pilot (.onnx + .onnx.meta.json with critic_calibrated=true)
       │
       ├──► 3a. Monday-Night CLI (store_night.py) ──► MetaFieldSnapshot + DeckEvalReport + CurveMetrics
       │                                                     │
       │                                                     ▼ (train_architect_surrogate.py)
       │                                             PairwiseMatchupSurrogate (*surrogate*.pt)
       │                                                     │
       │                                                     ▼ (architect_training.py --arch attention_v2 --hmr)
       │                                             MetaAttentionSwapPolicy (*attention_v2*.pt)
       │
       └──► 3b. DeckBuilder Workbench UI ("TUNE FOR META" drawer -> /deck-optimizer/*)
                • Tab 1: Local Meta Field + Monday Roster Overrides
                • Tab 2: Async Tier-1 CRN Pilot Diagnostics (Loss Mass, Card Telemetry, V0/ΔV)
                • Tab 3: Instant Hybrid Proposals (<500 ms) + Diff Overlay + Tier-1/Tier-2 Verify + Apply/Undo
```

### Rule-34 Training Gate Separation (Important)
- **Training CLIs** (`train_architect_surrogate.py`, `architect_training.py`, `architect_cotraining.py`) enforce the two-layer training admission gate (`data/mechanics_readiness.json` + `data/card_admissibility.json`).
- **Interactive / Local Deck Tools** (`store_night.py` and every `/deck-optimizer/*` endpoint under `code/server/`) are intentionally **ungated** so players can evaluate and tune any implemented decklist.

---

## 2. Prerequisites

### Rebuild the Rust `digimon_engine` PyO3 Wheel
Cross-profile sparring (`standard_v3` pilot vs. `standard_lite_v2` legacy opponent) requires `RustHeadlessGame.get_board_tensor_for_profile()`. Rebuild once after pulling `main`:

```bash
maturin develop --release --manifest-path code/digimon-engine-py/Cargo.toml
```

### Pilot `.onnx` & Critic Calibration Guard Sidecar
Place exported `standard_v3` pilot checkpoints (`*.onnx` + `*.onnx.meta.json`) in `PILOT_MODELS_DIR` (defaults to `models/`).

The **Critic Calibration Guard** inspects `<model>.onnx.meta.json`:
- `"observation_profile": "standard_v3"` — enables automatic cross-profile routing.
- `"value_head": "inline"` (or `"calibrated"`) + `"critic_calibrated": true` — unlocks inline $V_0$ and card $\Delta V$ diagnostics in `store_night.py` and DeckBuilder Tab 2.
- If `critic_calibrated` is `false` or absent (e.g., an uncalibrated PPO checkpoint), win rates, matchup splits, and card play/dead-in-hand telemetry still run normally while $V_0 / \Delta V$ fields are suppressed (`value_diagnostics_trusted: false`).

---

## 3. Fork & Calibrate a `v3` Specialist Pilot (Recommended)

A generalist pilot plays ~26 archetypes well, but Architect's reward signal depends on the pilot knowing how to play **1-of and 2-of tech swaps** for your specific deck. Use `run_v3_phase3_specialists.py` to fork a fast KL-anchored PPO specialist with **structured in-archetype flex-slot variation** (`--flex-variants 8`) and automatic CUDA `--calibrate-critic-only` re-calibration:

```bash
PYTHONPATH=code python3 code/tools/run_v3_phase3_specialists.py \
  --work-dir runs/v3_phase3_specialists \
  --base-zip runs/v3_gen6/model.zip \
  --base-onnx runs/v3_gen6/model.onnx \
  --opponent-onnx runs/v3_gen6/model.onnx \
  --decks data/training_pools/ex13-superwide-20261127/decks.json \
  --heldout-decks data/training_pools/ex13-superwide-20261127/heldout_decks.json \
  --calib-shards-dir runs/v3_gen6/shards \
  --archetypes "Medusamon" \
  --timesteps 300000 \
  --flex-variants 8 \
  --kl-coef 0.03 \
  --device cuda
```

> **Tip:** Keep your **generalist** training on clean tournament lists, and use `--flex-variants` on **specialists** so they learn tactical timing for candidate tech cards without corrupting core 4-of ratios. Keep the **opponent field** in Architect on your `v3` generalist (or top promoted specialists).

Copy the resulting `<slug>.onnx` and `<slug>.onnx.meta.json` into `models/`.

---

## 4. Monday-Night Store Scouting & Pilot Diagnostics (`store_night.py`)

`code/tools/store_night.py` works **immediately** with just a `v3` `.onnx` (no surrogate or Architect policy required yet). It builds a recency- and threat-weighted player-mixture `MetaFieldSnapshot`, computes exact hypergeometric + 1-mulligan curve metrics, and runs paired Common-Random-Numbers (CRN) pilot diagnostics.

### Basic Store Evaluation + Artifact Emission
```bash
PYTHONPATH=code python3 code/tools/store_night.py \
  --store "The Card Haven" \
  --archetypes "Medusamon,Rocks" \
  --library my_decks.json \
  --since 2026-10-01 \
  --pilot models/medusamon_v3.onnx \
  --opponent-pilots models/v3_gen6.onnx \
  --games 60 \
  --half-life 21.0 \
  --threat-weight 0.30 \
  --walkin-prior 0.20 \
  --workers 4 \
  --seed 42 \
  --emit-field-json runs/cardhaven_field.json \
  --emit-eval-json runs/cardhaven_eval.json
```

### Optional Monday Roster Override JSON (`--roster-override`)
If you know specific regulars are out or switching decks tonight, pass `--roster-override monday_roster.json`:

```json
{
  "exclude_players": ["Alex"],
  "confirm_players": [
    {"player_name": "Chris", "archetype": "Imperialdramon", "deck_override": null}
  ],
  "archetype_weight_overrides": {
    "Rocks": 0.25
  },
  "walkin_prior": 0.15
}
```

---

## 5. Train the Pairwise Matchup Surrogate

`code/tools/train_architect_surrogate.py` trains the `PairwiseMatchupSurrogate` deep ensemble ($E=5$) directly on logged matchup records from:
- `--eval-json` (`DeckEvalReport` JSON files emitted by `store_night.py`)
- `--sqlite` (`MetaIndependentMatchupStore` SQLite files from `architect_training.py --arch attention_v2`)
- `--jsonl` (exported JSONL matchup logs)

Pass `--pilot-model` pointing to your `v3` `.onnx` or `.zip` to extract its frozen 48-dim `SharedCardEncoder` embeddings automatically (combined with deterministic 48-dim `ArchitectMetaTechFeatures` for `CARD_RAW_DIM = 96`):

```bash
PYTHONPATH=code python3 code/tools/train_architect_surrogate.py \
  --eval-json runs/cardhaven_eval.json \
  --sqlite models/architect/matchup_store.sqlite \
  --pilot-model models/v3_gen6.onnx \
  --epochs 30 \
  --batch-size 64 \
  --ensemble-size 5 \
  --d-model 128 \
  --device cpu \
  --out models/architect/ex13_surrogate.pt
```

Target health check: held-out `val_spearman_rho >= 0.70` (logged at training completion and stored in checkpoint metadata).

---

## 6. Train the Meta-Attention Swap Policy (`attention_v2` + HMR)

Train a variable-$N$/variable-$K$ `MetaAttentionSwapPolicy` with **Hindsight Meta Replay (HMR)** so a single trained Architect adapts to arbitrary Monday-night room weights with **zero retraining**:

```bash
PYTHONPATH=code python3 -m digimon_gym.agents.architect_training \
  --archetype "Medusamon" \
  --arch attention_v2 \
  --hmr --hmr-k 16 \
  --pilot models/medusamon_v3.onnx \
  --pilot-encoder models/v3_gen6.onnx \
  --surrogate-model models/architect/ex13_surrogate.pt \
  --episodes 200 \
  --games-per-eval 40 \
  --max-swaps 6 \
  --workers 4 \
  --use-restricted-list \
  --seed 42 \
  --output-dir models/architect
```

### Useful Optional Constraints
- Lock core 4-ofs: `--lock-cards "BT24-001:4,BT24-010:4"`
- Min/max copy bounds: `--min-counts "BT24-012:2" --max-counts "EX4-074:2"`
- Add sideboard tech candidates: `--extra-cards "EX4-074,BT16-082"`
- Fine-tune from a multi-archetype prior: `--warm-start-prior models/architect/generalist_attention_v2.pt`

---

## 7. Hybrid Proposals, Multi-Fidelity Verification & Fidelity Audits

### Full Monday-Night Hybrid Proposal + Tier-1/Tier-2 Verification (CLI)
Once a surrogate and/or policy checkpoint exists, pass them to `store_night.py` to run `HybridProposer` (`SurrogateBeamSearch` + `MetaAttentionSwapPolicy`) followed by `MultiFidelityVerifier` (Stage-1 Tier-1 CRN + Stage-2 Adaptive SPRT):

```bash
PYTHONPATH=code python3 code/tools/store_night.py \
  --store "The Card Haven" \
  --archetypes "Medusamon" \
  --library my_decks.json \
  --pilot models/medusamon_v3.onnx \
  --opponent-pilots models/v3_gen6.onnx \
  --surrogate-model models/architect/ex13_surrogate.pt \
  --policy-model models/architect/medusamon_attention_v2.pt \
  --max-swaps 6 \
  --games 60 \
  --workers 4 \
  --tier2-verify
```

If Tier-1 policy-only ranking and Tier-2 SPRT ranking disagree significantly, the report prints a warning flagging the archetype for targeted MCTS re-distillation.

### Standalone Tier-1 vs. Tier-2 Rank-Correlation Audit
To measure Spearman $\rho$ / Kendall $\tau$ between fast Tier-1 pilots and Tier-2 search scores across a fixed set of deck variants:

```bash
PYTHONPATH=code python3 code/tools/architect_fidelity_eval.py \
  --variants-json runs/variants.json \
  --opponents-json runs/opponents.json \
  --tier2-scores-json runs/tier2_scores.json \
  --pilot v3_spec=models/medusamon_v3.onnx \
  --pilot greedy=greedy \
  --opponent-policy models/v3_gen6.onnx \
  --games-per-opponent 20 \
  --workers 4 \
  --out runs/architect_fidelity.json
```

---

## 8. DeckBuilder Workbench UI & FastAPI Backend

### Backend Environment Variables (`code/server/routers/deck_optimizer.py`)

| Variable | Default | Purpose |
| --- | --- | --- |
| `PILOT_MODELS_DIR` | `models` | Directory scanned recursively for `*.onnx` pilots + `.onnx.meta.json` sidecars |
| `ARCHITECT_MODELS_DIR` | `models/architect` | Directory scanned recursively for `*surrogate*.pt` and `*attention_v2*.pt` |
| `ARCHITECT_MAX_TIER1_GAMES` | `200` | Per-job Tier-1 game cap for `/deck-optimizer/jobs/evaluate` & `/verify` |
| `ARCHITECT_MAX_CONCURRENT_JOBS` | `2` | Worker threads in `ArchitectJobManager` |
| `ARCHITECT_ENABLE_TIER2` | `0` | Set to `1` on local/beefy servers to enable **TIER-2 MCTS VERIFY** (`0` returns HTTP 403) |

### Starting Backend & Frontend Locally
```bash
# Terminal 1: FastAPI backend (repo root)
PILOT_MODELS_DIR=models \
ARCHITECT_MODELS_DIR=models/architect \
ARCHITECT_ENABLE_TIER2=1 \
PYTHONPATH=code python3 -m uvicorn server.api:app --reload --reload-dir code/server

# Terminal 2: React frontend (code/frontend/)
npm run dev
```

### DeckBuilder UI Flow
1. Open a deck in `/deckbuilder/:id` — the live **Analytical Curve Strip** updates automatically (`POST /deck-optimizer/curve`) with Lv.3+Mulligan, Egg-Matched Lv.3, T2 Lv.3→4, Brick %, and Searcher Whiff %.
2. Click **`TUNE FOR META`** to open the 3-tab Architect drawer (and reveal per-card lock pins 🔒 on the Main Deck list):
   - **Tab 1 (`1. LOCAL META`):** Pick DigiLab store, scraped Deck Library, or custom JSON; adjust half-life / threat weight / walk-in prior; click **`EDIT MONDAY ROSTER`** for player/deck overrides; click **`BUILD META FIELD`**.
   - **Tab 2 (`2. PILOT DIAG`):** Pick your `v3` `.onnx` pilot and opponent policy; run **`RUN PILOT DIAGNOSTICS`** (`POST /deck-optimizer/jobs/evaluate`, streamed via SSE) to inspect Matchup Loss Mass (sorted by tournament pain) and Card Telemetry (dead-in-hand %, play conversion, GIH ΔWR, and calibrated $V_0/\Delta V$).
   - **Tab 3 (`3. PROPOSALS`):** Choose mode (`Hybrid`, `Surrogate`, `Policy`), max swaps, extra sideboard card IDs, and curve guardrails; click **`PROPOSE SWAPS`** (`POST /deck-optimizer/propose`, works zero-shot even before a `.pt` checkpoint exists).
     - Click **`PREVIEW DIFF`** to see inline `-N`/`+N` badges, green ghost rows in your deck list, and green/red curve delta pills in the Curve Strip.
     - Select top plans and run **`TIER-1 SIM SELECTED`** (or **`TIER-2 MCTS VERIFY`** when enabled).
     - Click **`APPLY PLAN`** to batch-update the deck (marks dirty; click **`UNDO APPLIED PLAN`** anytime before saving).

---

## 9. Quick Verification Commands

```bash
# 1. Rule-34 server guard (must return zero matches)
rg -n "training_gate|architect_admission" code/server/

# 2. All Architect Python + FastAPI tests (excluding oracle_gate)
python3 -m pytest $(find code/tests -type f \( -name "*architect*.py" -o -name "*deck_optimizer*.py" -o -name "*store_night*.py" \)) -m "not oracle_gate" -v

# 3. Frontend DeckBuilder tests & production build (from code/frontend/)
npx vitest run src/pages/DeckBuilderPage.test.tsx
npx vite build
```
