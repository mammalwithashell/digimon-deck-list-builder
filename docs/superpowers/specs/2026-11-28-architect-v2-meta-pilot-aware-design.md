# Architect v2: Meta-Aware, Pilot-Aware Hybrid Deck Optimizer Design

**Date:** 2026-11-28  
**Status:** Proposed Design Spec (post-grill-me; aligned with PR #818 `standard_v3` / `EntityAttentionRecurrentPolicy`)  
**Scope:** Core Architect v2 library & training stack (`code/digimon_gym/agents/`), DigiLab local-meta field builder (`code/tools/store_night.py`), FastAPI `/deck-optimizer/*` REST surface (`code/server/routers/deck_optimizer.py`), and React `DeckBuilderPage` UI (`code/frontend/src/`).

---

## 1. Executive Summary & Goals

The goal of Architect v2 is to take a player's decklist (e.g., for Monday locals at *The Card Haven*) and produce **targeted, statistically grounded, explainable card swaps** tailored to:

1. **The actual expected local room** — specific regulars' attendance, recency-decayed deck loyalty, actual local decklists, Swiss top-table threat weighting, walk-in drift, and optional manual roster overrides from DigiLab.
2. **The cards and playstyles inside opponent decks** — represented as a permutation-invariant set of card-grounded deck tokens + cached gameplay signatures rather than opaque archetype IDs or constant `meta_weights` vectors.
3. **How the user's specific Pilot actually performs** — explicit per-matchup win/loss diagnostics, loss mass $w_j(1 - \text{WR}_j)$, play/draw splits, inline Pilot value trajectories ($V(s_0)$, swing turns, per-card $\Delta V$), and per-card play-conversion telemetry (`CardEvalCollector`).
4. **Exact deckbuilding mathematics** — acknowledging that `SharedCardEncoder` learns *in-game tactical roles*, not nonlinear *hypergeometric deckbuilding ratios* (mulligan keep odds, brick rate, color-matched Lv.3→4→5 curve reachability, searcher whiff rates), and pairing the warm-started `SharedCardEncoder` with explicit analytical hypergeometric curve scalars.

### Prerequisites & Invariants

- **Prerequisite:** PR #818 (`mlp_lstm_model_distillation`) landing on `main`, providing `standard_v3` (`5,890` floats with `own_original_decklist[55][6]`), `SharedCardEncoder` (`bake_for_export()`), `PreLNAttentionBlock` / `CrossAttentionBlock`, single-graph combined `(logits, value, h_out, c_out)` ONNX export, `RustHeadlessGame.get_board_tensor_for_profile`, and `code/tools/architect_fidelity_eval.py`.
- **Zero game-contract churn:** Does **not** alter `ACTION_SPACE_SIZE = 2192` or any active game observation tensor layout (`standard_v3`, `standard_lite_v2`, `standard_lite_deck_v2`).
- **Admissibility gate preservation (Rule 34):** Training CLIs (`architect_training.py`, `architect_cotraining.py`, surrogate and policy trainers) continue to enforce `training_gate=True` (`data/mechanics_readiness.json` + `data/card_admissibility.json`). Personal tuning tools (`store_night.py`, `/deck-optimizer/*`, DeckBuilder UI) remain ungated (requiring `load_implemented_card_ids()`) while surfacing transparent coverage and admissibility warnings.
- **Egg & legality invariants (v2.0):** Digi-Eggs (4–5 cards) remain fixed during swap search (while still encoded in the deck representation and egg-color curve legality checks). Main deck remains fixed at 50 cards with full `CardConstraint` (`locked`, `min_count`, `max_count`), restricted list, and optional user curve guardrails.

### End-to-End Architecture

```mermaid
flowchart TB
    subgraph L1["Layer 1: Local Meta Field Builder"]
        DL["DigiLab DB/API + deck_library.json"] --> FB["FieldBuilder\n(Player mixture + recency +\nSwiss threat + walk-in prior +\nmanual roster overrides)"]
        MO["Manual Monday Roster Override"] --> FB
        FB --> MFS["MetaFieldSnapshot\n(K weighted opponent deck pools +\nFieldCoverageReport)"]
    end

    subgraph L2["Layer 2: Representations"]
        SCE["Frozen Pilot SharedCardEncoder\n(48-dim baked table from PR #818)"] --> CR["Card Token x_i\n[48-dim + TechSlice + counts +\nCardTelemetry + delta_curve]"]
        TS["ArchitectMetaTechFeatures\n(traits, granular removal, floodgates)"] --> CR
        HC["Analytical Hypergeometric Curve\n(mulligan, Lv.3->4->5, searcher whiff)"] --> GT["Own Deck Global Token g"]
        MFS --> OT["Opponent Tokens z_1..z_K\n[MaskedMeanMax(opp_pool) + OppCurve +\nGameplaySig + w_j + MatchupDiag]"]
        SCE --> OT
        TS --> OT
    end

    subgraph L3["Layer 3: Hybrid Architect v2"]
        CR --> SUR["Pairwise Matchup Surrogate f_theta\n(Ensemble: WR, margin, turns, uncertainty)"]
        GT --> SUR
        OT --> SUR
        CR --> POL["Meta-Conditioned Attention Swap Policy\n(Self-Attn + Cross-Attn -> Cut/Add/STOP)\nTrained w/ Hindsight Meta Replay"]
        GT --> POL
        OT --> POL
        SUR --> PROP["Fast Proposal Engine (<500ms)\nTop-K Diverse Swap Plans"]
        POL --> PROP
    end

    subgraph L4["Layer 4: Multi-Fidelity Verification & Surfaces"]
        PROP --> T1["Tier-1 DeckSimulator\n(v3 ONNX + Cross-Profile Opponents +\nCRN Paired Seeds + Inline V(s_t) + CardTelemetry)"]
        T1 -->|"Top-3 Finalists + Base"| T2["Tier-2 Rust 320/4 PIMC-MCTS Shootout\n(architect_fidelity_eval.py -> Spearman rho)"]
        T1 -.->|"Diagnostics feed next round & Surrogate/HMR cache"| L2
        PROP --> API["FastAPI /deck-optimizer/*\n& store_night.py CLI"]
        T1 --> API
        T2 --> API
        API --> UI["React DeckBuilderPage\n(Live Curve Strip + Architect Drawer + Diff Preview)"]
    end
```

---

## 2. Immediate Baseline Fixes Required

Before building Architect v2 modules, three concrete defects in existing `main` / PR #818 code must be fixed in Phase 1:

1. **`MetaOptimizer.train()` state-dimension bug (`code/digimon_gym/agents/architect_optimizer.py:299`):** Currently passes `state_dim = self._pool.n_candidates` instead of `env.observation_space.shape[0]` (`n_candidates + n_opponents + 1`), causing a tensor shape mismatch against `DeckBuildingEnv._build_obs()`.
2. **Cross-profile sparring blocked in `DeckSimulator` (`code/digimon_gym/agents/architect_simulator.py:196-207`):** `_matchup_observation_profile()` raises `ValueError` when pilot and opponent use different observation profiles, preventing `standard_v3` pilots from sparring against frozen `standard_lite_v2` champions despite PR #818 adding `RustHeadlessGame.get_board_tensor_for_profile`.
3. **Missing `seed` parameter in `DeckSimulator.__init__` (`code/digimon_gym/agents/architect_simulator.py:301`):** PR #818's `code/tools/architect_fidelity_eval.py` calls `DeckSimulator(..., seed=seed)`, which `DeckSimulator.__init__` does not yet accept.

---

## 3. Layer 1: Local Meta Field Builder (`architect_field.py`)

**Module:** `code/digimon_gym/agents/architect_field.py` (pure Python, no app DB/auth imports; consumes DigiLab records via `server.digilab_client` or cached JSON snapshots).

### 3.1 Player-Mixture Room Model

Instead of collapsing 90 days of store logs into flat archetype shares paired with a single static `deck_library.json` list, the Field Builder models Monday night as a mixture of **known regulars** and a **walk-in / meta-drift prior**:

1. **Recency Weighting:** Every historical tournament result $r$ at age $\Delta t_r$ days receives decay weight:
   $$\lambda(r) = 2^{-\Delta t_r / H}$$
   with default half-life $H = 21$ days. Results prior to an explicit `format_start_date` or `banlist_date` are either excluded or downweighted by a configurable cliff factor (default `0.15`).
2. **Regular Attendance Probability $p_{\text{attend}}(u)$:** For each player $u$ observed in `get_player_history(store_ids, since_date)`:
   $$p_{\text{attend}}(u) = \text{clip}\!\left(\frac{\sum_{e \in E_u} 2^{-\Delta t_e / H}}{\sum_{e \in E_{\text{store}}} 2^{-\Delta t_e / H}},\; 0.05,\; 0.95\right)$$
   where $E_u$ is the set of distinct event dates attended by player $u$ and $E_{\text{store}}$ is all store events in the window.
3. **Per-Player Deck Distribution $P(a \mid u)$:** Recency-decayed archetype counts for player $u$, smoothed gently toward the player's primary archetype when loyalty $\ge 0.70$ so one-off fun nights don't dilute a loyal specialist's signature deck.
4. **Swiss / Top-Table Threat Weighting:** Winning a 4-round local means disproportionately facing stronger players in Rounds 3–4. Each player receives a bounded threat multiplier:
   $$\tau(u) = (1 - \gamma_{\text{threat}}) + \gamma_{\text{threat}} \cdot \frac{\text{threat\_score}(u)}{\overline{\text{threat\_score}}}, \quad \gamma_{\text{threat}} \in [0, 0.5]\; (\text{default } 0.30)$$
   where $\text{threat\_score}(u) = \text{WR}_{\text{shrunk}}(u) \cdot \sqrt{\text{events}(u)}$ using an empirical-Bayes prior of 50% WR over 6 pseudo-games so small-sample 3-0 spikes don't dominate.
5. **Walk-In / Meta-Drift Prior ($\alpha_{\text{walkin}}$, default `0.20`):** Reserves `20%` of total field weight for unknown walk-ins and emerging meta shifts, distributed proportional to:
   $$w_{\text{walkin}}(a) \propto \max\!\big(0,\; \text{recent\_store\_share}(a) + 0.5 \cdot \max(0, \text{meta\_velocity}(a))\big) + 0.25 \cdot \text{scene\_share}(a)$$
   (When DigiLab has no player-identity column for a store, gracefully degrades to $\alpha_{\text{walkin}} = 1.0$, using recency-weighted store shares + velocity + local decklists.)
6. **Manual Monday Roster Overrides:** Accepts an optional JSON/YAML override payload (from `--roster-override` CLI flag or UI Roster Editor):
   ```json
   {
     "exclude_players": ["Alice"],
     "confirm_players": [
       {"player_name": "Bob", "archetype": "Rocks", "attendance_prob": 1.0, "deck_override": ["BT24-001", "..."]}
     ],
     "archetype_weight_overrides": {
       "Medusamon": 0.15
     },
     "walkin_prior": 0.15
   }
   ```
   Manual overrides always take precedence over inferred attendance/archetype probabilities before final weight normalization.

### 3.2 Per-Archetype Local Deck Pools & Tiered Coverage Fallback

Each opponent archetype slot $j$ holds a **weighted pool of up to $M$ actual decklists** (default $M = 5$) rather than one static library decklist, preserving local tech variance (e.g., Cardhaven's Rocks regulars running extra floodgates or specific ACEs).

When resolving a decklist against the playable card set (`load_implemented_card_ids()`, plus `admissible_card_ids()` whenever `training_gate=True`), the Field Builder executes a **4-tier fallback**:

| Tier | Source | Behavior |
| :--- | :--- | :--- |
| **Tier A (Exact Local)** | The specific regular's / store's recent DigiLab decklist (`get_decklists_for_archetype`) | Used directly if 100% playable (and admissible if gated). |
| **Tier B (Closest Local/Scene)** | Most similar playable recent DigiLab decklist for the same archetype (ranked by Jaccard card overlap with the unplayable local list, then recency & placement) | Substituted while **preserving the regular's full room weight**; missing cards logged in `FieldCoverageReport`. |
| **Tier C (Library Fallback)** | Best playable decklist in `data/deck_library.json` (`digilab_api > digilab > digimonmeta > egman`) | Used when no store/scene list passes; flagged as `library_fallback`. |
| **Tier D (Uncovered Drop)** | No playable decklist exists for the archetype | Dropped from simulation; remaining weights renormalized; total dropped weight surfaced prominently in `FieldCoverageReport.dropped_meta_share`. |

### 3.3 `MetaFieldSnapshot` Artifact Schema

Every field build emits a self-contained, deterministic JSON object (`schema_version: "architect-meta-field-v1"`):
- `store_name`, `store_id`, `since_date`, `generated_at`, `params` (`half_life_days`, `threat_weight`, `walkin_prior`, `training_gate`)
- `opponents[]`: each entry has `archetype`, `weight` (normalized, sums to 1.0), `raw_attendance_share`, `threat_adjusted_share`, `meta_velocity`, `list_variance` (mean pairwise Jaccard distance inside the archetype's deck pool), `contributors[]` (contributing regulars & weights), `deck_pool[]` (`{deck_id, cards, weight, source, fallback_tier, player_name, event_date}`), and `opponent_pilot_hint`
- `coverage`: `{total_raw_weight, covered_weight, dropped_meta_share, exact_local_share, fallback_substitutions[], dropped_archetypes[]}`

---

## 4. Layer 2: Upgraded `DeckSimulator` & Pilot Diagnostics (`architect_simulator.py`)

### 4.1 Cross-Profile Sparring & Opponent Pilot Resolution

1. **Independent Per-Seat Observation Profiles:** Replace `_matchup_observation_profile()`'s single-profile check with per-seat resolution:
   - `pilot_profile = _policy_observation_profile(pilot)`
   - `opp_profile = _policy_observation_profile(opponent)`
   - When `pilot_profile == opp_profile`, call `runner.get_board_tensor(current_pid)`.
   - When they differ (e.g., `standard_v3` pilot vs. frozen `standard_lite_v2` champion), call PR #818's `runner.get_board_tensor_for_profile(current_pid, active_profile)`.
2. **Per-Archetype Opponent Pilot Resolver (`OpponentPilotResolver`):** Instead of a single hardcoded `opponent_policy="greedy"`, `DeckSimulator` accepts either a single policy string OR an `OpponentPilotResolver` mapping each opponent archetype to the strongest available policy in priority order:
   1. Registered `v3` archetype specialist `.onnx` (`specialist_registry.py`)
   2. Active `v3` generalist `.onnx`
   3. Frozen `v2` archetype champion `.onnx` (`champion_registry.py`, via cross-profile tensor)
   4. Explicit fallback (`greedy` only if no trained checkpoint is configured)
   Each opponent slot in `DeckEvalReport` records the exact `opponent_pilot_id` used so evaluation provenance is unambiguous.

### 4.2 Variance Reduction: CRN Paired Seeds & Adaptive Allocation

- **Explicit `seed` argument** added to `DeckSimulator.__init__(..., seed: int = 42)` (resolving the PR #818 `architect_fidelity_eval.py` mismatch).
- **Common Random Numbers (CRN):** Game index $i$ against opponent slot $j$ uses deterministic seed `hash(base_seed, opp_slot_id, i // 2) * 2` with alternating sides (`i % 2`), and draws the exact same opponent list index `deck_pool[i % len(deck_pool)]` for both base and candidate decks. Paired win-rate deltas $\Delta \text{WR} = \text{WR}_{\text{cand}} - \text{WR}_{\text{base}}$ cancel out shuffle and opponent-draw variance dramatically.
- **Adaptive Game Allocation:** Given a total Tier-1 budget $G$, allocate games across opponent slots $j$ via Neyman-weighted budgeting:
  $$n_j \propto w_j \sqrt{\hat{p}_j (1 - \hat{p}_j) + 0.04}$$
  with minimum 4 games (2 first, 2 second) per active opponent slot, and optional successive halving across candidate swap lists (prune candidates > 2 standard errors below the current leader after 25% of the game budget).

### 4.3 Free Inline Value-Trajectory Capture (`v3` Single-Graph ONNX) & Critic Calibration Guard

For `v3` single-graph combined ONNX models (`metadata["value_head"] == "inline"`), `OnnxLstmPolicy` exposes `predict_with_value(obs, mask) -> (action, value)` that fetches `["logits", "value", "h_out", "c_out"]` in the **exact same ONNX Runtime call** (clamping `value` to `[-1.0, 1.0]` per PR #818 `QUALITY-1`). Cost: **zero additional forward passes**.

> **Mandatory Critic Calibration Guard (PR #817 / PR #818 Lesson):** Running KL-anchored PPO on top of a calibrated checkpoint inflates its value head (`+0.07 → +1.00` shifted to `+0.49 → +1.00` on Chronomon), which distorts **both** Tier-2 MCTS leaf evaluation and inline $V(s_t)$ / $\Delta V$ diagnostics. Any PPO-forked specialist or CoTrainer pilot **must** run the ~1-minute `--calibrate-critic-only` pass on recent search shards before ONNX export for Architect. Export metadata carries `critic_calibrated: bool`; if `false` or absent on a PPO checkpoint, `DeckSimulator` flags `value_diagnostics_trusted = false` (and drops inline value features from Architect observations rather than feeding inflated values).

From the step-by-step trajectory $v_0, v_1, \dots, v_T$ of each game, `DeckSimulator` computes:
- `v0`: post-mulligan opening-hand value $V(s_0)$ (measures opening-hand keepability vs. opponent $j$).
- `min_dv` and `min_dv_turn`: steepest single-turn value drop $\min_t (V_{\text{turn } t} - V_{\text{turn } t-1})$ and when it occurred.
- **Per-card value deltas:** for each card $c$ in the pilot's deck:
  - `mean_dv_on_draw(c)`: average $V(s_{\text{after}}) - V(s_{\text{before}})$ on turns where $c$ newly appears in hand.
  - `mean_dv_on_play(c)`: average $V(s_{\text{after\_step}}) - V(s_{\text{before\_step}})$ when the pilot selects a play/digivolve/effect action for $c$.

### 4.4 Structured `DeckEvalReport` & Lightweight In-Sim Telemetry

`DeckSimulator.evaluate_deck_detailed(deck, field_snapshot) -> DeckEvalReport` preserves the legacy `evaluate_deck(...) -> float` API while returning:

- **Summary:** `weighted_wr`, `weighted_wr_se`, `games_played`, `pilot_id`, `critic_calibrated`, `value_diagnostics_trusted`, `seed`.
- **Per-Opponent `MatchupDiagnostics` (`matchups[archetype]`):**
  - `weight` ($w_j$), `wins`, `losses`, `draws`, `wr`, `loss_mass` ($w_j \cdot (1 - \text{WR}_j)$)
  - `wr_first`, `wr_second` (play/draw split)
  - `avg_turns_win`, `avg_turns_loss`, `avg_sec_margin` (aligned with PR #818 `sec_margin.npy`: `(my_sec - opp_sec) / 5.0`), `avg_opp_sec_on_loss`
  - `brick_rate` (fraction of games where pilot neither develops a Lv.3+ Digimon nor plays a Tamer/Search Option by turn 2)
  - `avg_v0`, `avg_min_dv`, `avg_min_dv_turn` (populated when `value_head == "inline"` and `value_diagnostics_trusted`, else `null`)
  - `opponent_pilot_id`
  - `opp_gameplay_signature` (12-float behavioral summary of the opponent in this matchup — also cacheable per opponent decklist across runs):
    `[median_kill_turn/15, avg_board_width/6, peak_board_width/8, avg_top_dp/15000, peak_top_dp/17000, effect_plays_per_game/10, direct_plays_per_game/10, breeding_promos_per_game/5, dna_per_game/4, tamers_peak/4, sec_recovered_per_game/5, trash_growth_per_turn/4]`
- **Per-Card `CardTelemetry` (`cards[card_id]`):** collected via an embedded lightweight hook sharing route-decoding logic with `code/digimon_gym/agents/card_eval.py`:
  - `copies`, `games_seen_in_hand`, `seen_in_hand_rate`
  - `opportunities`, `choices`, `play_conversion` (`choices / max(opportunities, 1)`)
  - `dead_in_hand_rate` (fraction of games seen in hand and never played/digivolved/used before terminal)
  - `gih_wr_delta` (WR in games seen in hand minus deck's overall WR, shrinkage-regularized)
  - `entered_wr_delta` (WR in games entered play minus deck's overall WR)
  - `avg_first_entry_turn`, `avg_memory_paid`
  - `mean_dv_on_draw`, `mean_dv_on_play`
  - Optional per-matchup breakdown for the top-5 highest-weight opponents.

---

## 5. Layer 3: Card, Curve & Meta Representations

### 5.1 Card Representation (`architect_card_features.py`)

Architect represents every card $c \in \text{CardRegistry}$ by concatenating two complementary vectors (`D_card_raw = 96`):

1. **`PilotBakedCardEmbed(c)` (`48` floats, frozen by default):**
   - Loaded directly from the active `v3` Pilot's `SharedCardEncoder.bake_for_export()` table (`(REGISTRY_CAPACITY, 48)`), stored in `.zip` or exported `.onnx` constant initializer.
   - Provides zero-shot static priors (`card_static_table`, 32-dim) fused with Pilot-learned gameplay identity (`id_embedding`, 16-dim).
   - Remains **frozen** in Architect v2.0 to prevent overfitting on smaller deck-level datasets and preserve Pilot–Architect alignment (with an optional `--unfreeze-card-encoder-lr` escape hatch for future experiments).
2. **`ArchitectMetaTechFeatures(c)` (`48` floats, deterministic from `data/cards.json`):**
   - Explicitly closes the deckbuilding/tech blind spots of `card_metadata.py` (32-dim) without modifying `standard_v3` Pilot checkpoints:
     - **Split-zone presence & effect hooks (`8`):** separate main / inherited / security / link presence; main vs. inherited Blocker/Rush/Jamming/Piercing; security bomb (Option/Tamer/Digimon security trigger).
     - **Granular removal taxonomy (`10`):** `dp_minus`, `lingering_dp_blanket`, `hard_delete`, `bounce_to_hand`, `bottom_deck`, `de_digivolve`, `suspend_or_stun`, `source_strip`, `tamer_removal`, `security_trash`.
     - **Floodgate & hate axes (`8`):** `blocks_play_by_effect`, `blocks_memory_gain`, `blocks_cost_reduction`, `blocks_digivolve`, `blocks_attack_or_block`, `effect_immunity`, `removal_protection` (Armor Purge / Evade / Partition / Decoy / Barrier), `plays_by_effect`.
     - **Engine & consistency hooks (`6`):** `searcher_reveal_top`, `draw_engine`, `memory_setter_tamer`, `cost_reducer`, `trash_recursion_or_mill`, `sec_recovery`.
     - **Attribute one-hot (`6`):** Vaccine, Virus, Data, Free, Variable, Other/None.
     - **Hashed tribal trait signature (`10`):** deterministic signed feature-hash projection over `type_eng` traits (e.g., `Royal Knight`, `TS`, `LIBERATOR`, `Mineral`, `Rock`, `Reptile`, `Dark Masters`, `X Antibody`), allowing tribal searchers and trait-gated tech to match cleanly without a fixed trait vocabulary.

### 5.2 Analytical Hypergeometric Deck-Curve & Consistency Module (`architect_curve.py`)

**Rationale:** `SharedCardEncoder` + mean/max pooling captures *what cards do in play*, not the nonlinear combinatorics of drawing playable hands from a 50-card deck under Digimon's 1-mulligan rule and color-gated digivolution trees.

`architect_curve.py` computes an **exact, deterministic `32`-float vector** (using `math.comb` / exact hypergeometric inclusion-exclusion, `< 0.5 ms` per deck) from `(main_counts, egg_counts)` + `data/cards.json`:

| Slice | Dim | Features |
| :--- | :---: | :--- |
| **Counts & Ratios** | `10` | `lv3/20`, `lv4/16`, `lv5/12`, `lv6/10`, `lv7/6`, `digimon/50`, `tamer/12`, `option/12`, `ace/8`, `egg_count/5` |
| **Curve & Cost Stats** | `4` | `mean_play_cost/15`, `mean_evo_cost/6`, `lv3_to_lv4_ratio` (clamped), `lv4_to_lv5_ratio` (clamped) |
| **Opening Hand (5 cards) & 1-Mulligan Odds** | `8` | Using Digimon's exact single redraw rule ($P_{\text{mull}}(\text{hit}) = 1 - P_0(\text{miss})^2$ where $P_0(\text{miss}) = \binom{50 - K}{5} / \binom{50}{5}$):<br>• `p_lv3_open`, `p_lv3_mull`<br>• `p_egg_matched_lv3_mull` (only counting Lv.3s whose `evo_costs` legally evolve on at least one Digi-Egg in `egg_deck`)<br>• `p_t1_play_mull` (Lv.3 $\cup$ cost $\le 4$ Tamer $\cup$ Memory Boost/Training)<br>• `p_brick_mull` ($1 - \text{p\_t1\_play\_mull}$)<br>• `p_top_heavy_open` ($P(\ge 3\text{ cards of Lv.5+ in 5-card opener})$)<br>• `p_tamer_by_t2` (7 cards seen)<br>• `p_option_color_live` (probability opener + egg deck satisfies color requirement of deck's Options) |
| **Color-Matched Evo Chain Reachability** | `4` | Exact inclusion-exclusion over legal `(Lv.3 -> Lv.4)` and `(Lv.4 -> Lv.5)` color/trait edges from `cards.json`:<br>• `p_lv3_and_legal_lv4_t2` (6 cards seen, 1 mulligan)<br>• `p_lv3_lv4_lv5_chain_t3` (8 cards seen)<br>• `p_lv6_by_t4` (9 cards seen)<br>• `evo_dead_end_rate` (fraction of Lv.3/4 copies with $< 4$ legal next-level targets in deck) |
| **Searcher Hit & Whiff Consistency** | `4` | For all cards in the deck with parsed reveal-top-$k$ search clauses (`reveal the top k cards...`):<br>• `searcher_count/12`<br>• `mean_searcher_hit_rate` (weighted mean $1 - \binom{50 - H_s}{k_s}/\binom{50}{k_s}$ over each searcher $s$'s actual matching targets $H_s$ in the deck)<br>• `worst_searcher_whiff_rate` ($\max_s P(\text{whiff}_s)$)<br>• `mean_double_hit_rate` (for 2-target searchers) |
| **Tech / Defensive Coverage** | `2` | `security_bomb_density` (fraction of main deck with non-empty security effect), `floodgate_and_removal_density` |

**Per-Swap Curve Deltas (`delta_curve`):** Because `compute_curve_vector()` takes `< 0.5 ms`, evaluating `delta_curve(deck, remove_id, add_id) = curve(deck') - curve(deck)` is instant for candidate swaps and directly exposes nonlinear cliff effects (e.g., cutting the 10th Rookies vs. the 13th Rookie) to both the Surrogate, the Attention Swap Policy, and the UI Diff Preview.

### 5.3 Unified Token Schemas

- **Own Deck Global Token $g$ (`d_model = 128`):**
  Projects `[OwnCurveScalars(32), MaskedMeanMax(own_main_cards + egg_cards -> 2*96), PilotGlobalSummary(6: overall_wr, avg_v0, avg_brick_rate, step_frac, swaps_remaining_frac, has_live_diagnostics)]`.
- **Candidate / Deck Card Token $x_i$ (`d_model = 128`):**
  For every card $i$ in `CandidatePool` (main deck + archetype pool + personal pool + general tech):
  Projects `[PilotBakedCardEmbed(48), ArchitectMetaTechFeatures(48), copy_count/max_copies, in_deck_flag, can_remove, can_add, is_locked, min_copies/4, max_copies/4, CardTelemetry(10), has_card_telemetry_flag]`.
- **Cardhaven Opponent Token $z_j$ (`d_model = 128`):**
  For each active opponent slot $j \in \{1, \dots, K\}$ in `MetaFieldSnapshot`:
  - Encode each deck $d_{j,m}$ in slot $j$'s local deck pool via masked `mean + max` pooling over `[PilotBakedCardEmbed(48), ArchitectMetaTechFeatures(48)]` weighted by copy count (including eggs), then average across pool entries weighted by local list weight $p_{j,m}$.
  - Concatenate `[OppDeckPoolEmbed(2*96), OppCurveScalars(32), OppGameplaySignature(12), FieldContext(4: w_j, threat_ratio, meta_velocity, list_variance), MatchupDiagnostics(10: wr_j, loss_mass, wr_first, wr_second, avg_turns_loss/15, avg_sec_margin, avg_opp_sec_on_loss/5, brick_rate, avg_v0, avg_min_dv), has_matchup_diag_flag]`.
  - Project to `d_model = 128`.

---

## 6. Layer 4: Hybrid Architect v2 Model & Training Stack

Both neural components reuse PR #818's `PreLNAttentionBlock` and `CrossAttentionBlock` (`d_model = 128`, `n_heads = 4`, `ffn_dim = 256`), keeping total parameter counts small (`~1–2M` params) and inference sub-second on CPU.

### 6.1 Component A: Pairwise Matchup Surrogate (`architect_surrogate.py`)

**Purpose:** Predict exact matchup performance for *any* `(my_deck, opp_deck, pilot)` pair without running games — powering instant Monday-night search, cold-start evaluation on new rogue Cardhaven decks, and low-variance guidance for the Swap Policy.

- **Architecture:**
  1. Encode `my_deck` cards → `PreLNAttentionBlock` (1 layer, intra-deck synergy) → deck tokens $H_A$.
  2. Encode `opp_deck` cards → `PreLNAttentionBlock` (1 layer) → opponent tokens $H_B$.
  3. Bidirectional `CrossAttentionBlock`: $H_A \leftarrow \text{CrossAttn}(H_A, H_B)$ and $H_B \leftarrow \text{CrossAttn}(H_B, H_A)$ (directly captures card-vs-card counterplay: e.g., my floodgates attending to opponent effect-play cards, my removal attending to opponent top-end DP & protection).
  4. Pool `[MaskedMeanMax(H_A), MaskedMeanMax(H_B), OwnCurve(32), OppCurve(32), OppGameplaySig(12), PilotDescriptor(16)]` → **Deep Ensemble of $E = 5$ MLP heads**.
  5. **Multi-Task Outputs per head:** `wr_logit`, `wr_first_logit`, `wr_second_logit`, `sec_margin`, `turns_norm`, `brick_rate`.
  6. **Ensemble Mean & Epistemic Uncertainty:** $\hat{\mu}_j = \frac{1}{E}\sum_e \hat{y}_{j,e}$, $\hat{\sigma}_j = \text{std}_e(\hat{y}_{j,e})$.
- **Zero-Extra-Cost Training Data Pipeline:**
  - Automatically ingests matchup records from:
    1. `v3` self-play & specialist league shards (`sec_margin.npy`, `turns_remaining.npy`, deck metadata).
    2. `architect_fidelity_eval.py` variant sweeps.
    3. Cached `DeckSimulator` evaluation logs (`architect_matchup_cache.sqlite` / `.jsonl`).
  - **Symmetry Augmentation:** Every `(deck_A, deck_B, wr, margin)` record doubles into `(deck_B, deck_A, 1 - wr, -margin)` whenever symmetric pilots are used.
  - **Loss:** Binomial NLL weighted by game count $n$ (so 200-game matches outweigh 6-game probes) + Huber loss on `sec_margin`, `turns_norm`, and `brick_rate`.
- **Surrogate-Guided Beam Search (`architect_search.py`):**
  - Objective for candidate deck $d'$ against `MetaFieldSnapshot`:
    $$J(d') = \sum_{j=1}^{K} w_j \left(\hat{\mu}_j(d') - \beta_{\text{unc}} \hat{\sigma}_j(d')\right) - \lambda_{\text{curve}} \cdot \text{GuardrailPenalty}(d')$$
    where $\beta_{\text{unc}} \ge 0$ (default `0.25`) penalizes high-uncertainty out-of-distribution swaps during exploitation (or uses $+\beta_{\text{unc}}$ for exploratory finalists).
  - Expands legal 1-card swaps (filtered by `CandidatePool.get_action_mask` + optional hard curve guardrails) over up to `max_swaps` steps with `beam_width = 16`, deduplicating transpositions by canonical deck hash. Runs in **`< 300 ms` on CPU** and yields Top-$K$ diverse finalist decklists.

### 6.2 Component B: Meta-Conditioned Attention Swap Policy (`architect_policy.py`) + Hindsight Meta Replay

**Purpose:** Learn multi-swap synergy sequences (e.g., cutting 2 cards of Engine A and adding a 2-card Package B that only pays off together) and instant conditioned swap proposals across shifting store metas.

- **Architecture (`MetaAttentionSwapPolicy`):**
  1. Card tokens $X \in \mathbb{R}^{N \times 128}$ (`CandidatePool`) + Global token $g \in \mathbb{R}^{1 \times 128}$ pass through 2 layers of `PreLNAttentionBlock` (models deck synergy & ratio interactions).
  2. `CrossAttentionBlock`: Card tokens $X$ attend over Cardhaven Opponent Tokens $Z \in \mathbb{R}^{K \times 128}$ (each carrying opponent deck pool embed, curve, gameplay signature, room share $w_j$, and Pilot matchup diagnostics / loss mass!).
  3. **Dueling Factorized `(cut, add, STOP)` Pointer Head:**
     - **Dueling state-value baseline:** $V(s) = w_V^\top h_g$ (separates the current deck's baseline expected return from individual swap advantages, stabilizing Double DQN over `3.6k–14.4k` swap pairs).
     - **Cut & add marginals:** $s_{\text{cut}}(i) = w_{\text{cut}}^\top h_i$, $s_{\text{add}}(k) = w_{\text{add}}^\top h_k$.
     - **Contextual pairwise synergy:** $s_{\text{ctx}}(i, k) = \frac{Q_{\text{cut}}(h_i)^\top K_{\text{add}}(h_k)}{\sqrt{d_p}}$.
     - **Raw card-embedding substitution residual:** $s_{\text{sub}}(i, k) = e_i^\top W_{\text{sub}} e_k$ directly over the frozen `48`-dim `PilotBakedCardEmbed` vectors, providing Episode-1 zero-shot transfer for like-for-like substitutions (e.g., swapping one Lv.3 searcher or floodgate for another) before attention layers converge.
     - **Analytical curve-delta term** (computed on top-$M$ cut $\times$ top-$M$ add pairs or all legal pairs when $N \le 80$): $s_{\text{curve}}(i, k) = w_{\Delta}^\top \Delta\text{curve}(d, i \to k)$.
     - **Raw advantage & centered Dueling Q-value:**
       $$A(s, i \to k) = s_{\text{cut}}(i) + s_{\text{add}}(k) + s_{\text{ctx}}(i, k) + s_{\text{sub}}(i, k) + s_{\text{curve}}(i, k), \qquad A(s, \text{STOP}) = w_{\text{stop}}^\top h_g$$
       $$Q(s, a) = V(s) + A(s, a) - \frac{1}{|\mathcal{A}_{\text{valid}}(s)|} \sum_{a' \in \mathcal{A}_{\text{valid}}(s)} A(s, a')$$
       masked strictly by `CandidatePool.get_action_mask` (and optional hard curve guardrails).
  - **Properties:** Works for *any* candidate pool size $N$ (adding a new personal tech card requires zero retraining) and *any* number of local Cardhaven opponents $K$.
- **Generalist Offline Prior → Per-Archetype Specialist Architect Split:**
  - **Pairwise Matchup Surrogate (Section 6.1):** Always trained as a **format-wide generalist** offline across *all* pooled evaluation caches, `v3` self-play shards, and specialist league games.
  - **Attention Swap Policy:** Simulation cost (`games × matchups`), not parameter count, is the live RL bottleneck. Rather than spreading live rollouts thinly across all 26 archetypes, we:
    1. Pre-train a **generalist Swap Policy meta-prior offline** over pooled multi-archetype evaluation caches via Hindsight Meta Replay + Surrogate rollouts (sharing the exact factorized architecture).
    2. **Fine-tune per-archetype Specialist Architect policies** scoped to a single archetype's `60–120` card `CandidatePool` (fast convergence in `100–300` episodes, while inheriting cross-archetype card transfer from the offline prior).
- **Hindsight Meta Replay (`architect_hmr.py`):**
  - Because `(my_deck_hash, opp_deck_hash, pilot_id) -> MatchupDiagnostics` is **meta-weight independent**, every real simulated swap transition $(d \to d')$ evaluated against a set of opponents is stored in a **Meta-Independent Matchup Store**.
  - During training, each transition is replayed under **16–32 resampled meta weight vectors $w'$** (historical DigiLab store-weeks + Dirichlet perturbations + single-archetype hate drills) at **zero extra game simulation cost**.
  - Rewards are recomputed analytically per synthetic meta $w'$ using exponential win-rate amplification $\exp(b \cdot \text{WR}(d', w')) - \exp(b \cdot \text{WR}(d, w'))$ plus optional Surrogate rollouts for fast policy warm-starting.
- **Hybrid Proposal Fusion (`architect_proposer.py`):**
  - At inference time, both the **Attention Swap Policy** (greedy + top-p sampled rollouts) and **Surrogate-Guided Beam Search** propose candidate swap sequences, all scored through the Surrogate ensemble to return a deduplicated, diverse Top-$K$ finalist set (plus exact swap-by-swap attribution).

### 6.3 Multi-Fidelity Verification Pipeline & Adaptive SPRT Gate

Aligned directly with PR #818's `code/tools/architect_fidelity_eval.py` and `evaluate_sprt_gate_decision` (`run_v3_hybrid_campaign.py` on PR #818):

| Stage | Engine / Model | Latency | Output |
| :--- | :--- | :---: | :--- |
| **Stage -1: Pilot Pre-Conditioning** *(per-archetype, once per set/pool)* | Fork cheap `v3` KL-PPO specialist (`250k–500k` non-forced steps, `AutoAdvanceForcedWrapper`, `kl_coef = 0.03`) with **`DeckPoolWrapper` over `CandidatePool`** + archetype `extra_shards_v3` + **`--calibrate-critic-only`** | `~5–15 min` | Calibrated `7.3 MB` `v3` specialist `.onnx` that already knows how to pilot candidate flex/tech cards before Architect starts |
| **Stage 0: Propose** | Hybrid Surrogate Ensemble + Attention Policy + `architect_curve.py` | `< 500 ms` | Top-8 candidate swap plans + predicted $\Delta \widehat{\text{WR}}$, per-matchup $\Delta$, exact $\Delta\text{curve}$ |
| **Stage 1: Tier-1 Live Eval (SPRT Stage A)** | `DeckSimulator` with calibrated `v3` `.onnx` Pilot + cross-profile `OpponentPilotResolver` + CRN paired seeds + adaptive allocation (`~200`-game policy screen + archetype `search_exam`) | `15–90 s` (multi-core) | Verified `DeckEvalReport` (actual WR, SE, play/draw, calibrated inline $V(s_0)$/$\Delta V$, `CardTelemetry`) → rejects clear regressions immediately and narrows to Base + Top-3 |
| **Stage 2: Tier-2 Adaptive SPRT MCTS Shootout (SPRT Stage B)** *(opt-in / final lock-in)* | Rust `320/4` PIMC-MCTS (`architect_fidelity_eval.py` + `evaluate_sprt_gate_decision`) in paired batches of `20` games: early promote at `diff >= +0.10`, early reject at `diff <= -0.075`, extend to `80` only on close calls | `2–8 min` | Ground-truth rankings, Spearman $\rho$, Kendall $\tau$, SPRT promotion decision, and `needs_targeted_distill` alert whenever Tier-1 `.onnx` mis-ranks a new flex/tech card |

### 6.4 `v3` CoTrainer & Targeted Search-on-Demand Loop (`architect_cotraining.py`)

Replaces legacy [`CoTrainer._run_pilot_cycle()`](file:///home/antigravity/mammalwithashell/digimon-deck-list-builder/code/digimon_gym/agents/architect_cotraining.py#L377-L440) (which retrained a scratch PPO pilot vs. `--opponent greedy` on a fixed deck) with PR #818's cheap-PPO-first + search-on-demand recipe:

1. **Fast Specialist Re-Fork (Default per cycle — minutes, not hours):** When Architect discovers a strong new tech package, warm-start from the previous cycle's specialist (or `v3` Generalist), run low-LR KL-anchored `MaskableRecurrentPPO` (`--policy-kind entity`, `250k–500k` non-forced steps, `kl_coef = 0.03`, `DeckPoolWrapper` over updated `CandidatePool`, optionally freezing `SharedCardEncoder` + attention trunk), run `--calibrate-critic-only` on recent search shards, and export single-graph `.onnx`.
2. **Targeted MCTS Burst (Only on Disagreement or Exam Failure):** Only launch a `600`-game `320/4` MCTS burst + KL-anchored distillation pass when (a) Stage 2 triggers `needs_targeted_distill: True` (Tier-1 `.onnx` mis-ranked a newly added tech card against Tier-2 MCTS), (b) the archetype fails its `search_exam`, or (c) PFSP win rate stalls.
3. **Adaptive SPRT Promotion Gate:** Each CoTrainer cycle promotes the new `(deck, specialist_pilot)` pair through `evaluate_sprt_gate_decision`, preventing silent regressions while keeping warm-start continuity on near-ties (`diff > -0.075`).

### 6.5 Optional User Curve Guardrails

By default, hypergeometric curve scalars guide Architect softly through learned models and Surrogate penalties. Users may also enable optional hard guardrails (via CLI flags or UI settings) that mask out swaps violating:
- `min_lv3_count` (e.g., `>= 10`)
- `max_post_mulligan_brick_rate` (e.g., `<= 0.12`)
- `min_egg_matched_lv3_mull_rate` (e.g., `>= 0.85`)
- `min_lv3_to_lv4_t2_rate` (e.g., `>= 0.55`)

---

## 7. CLI & `store_night.py` Integration

`code/tools/store_night.py` becomes the primary CLI workflow for Monday-night tuning:

```bash
python code/tools/store_night.py \
  --store "The Card Haven" \
  --archetypes "Medusamon,Rocks" \
  --library my_decks.json \
  --roster-override cardhaven_monday.json \
  --half-life 21 --threat-weight 0.30 --walkin-prior 0.20 \
  --pilot models/v3_generalist.onnx \
  --opponent-pilots auto \
  --optimize --tier2-verify \
  --emit-field-json runs/cardhaven_field.json
```

New capabilities surfaced in the CLI report:
- **Field Summary & Coverage Audit:** expected Monday room shares, top regulars & threat multipliers, fallback tiers used, and dropped meta share warnings.
- **Analytical Curve Card:** opening-hand & post-mulligan Lv.3, Egg-matched Lv.3, Lv.3→4→5 chain, brick rate, and searcher whiff odds (before vs. after swaps).
- **Pilot Matchup Loss-Mass & Card Telemetry Table:** highlights top 3 loss-mass matchups, play/draw gaps, turning-point turns ($\min \Delta V_t$), and underperforming / dead-in-hand cards.
- **Verified Swap Plan:** Top-3 finalists with Stage 0 (Surrogate), Stage 1 (Tier-1 `.onnx`), and optional Stage 2 (Tier-2 `320/4` MCTS + Spearman $\rho$) scores.

---

## 8. FastAPI `/deck-optimizer/*` REST Contract (`code/server/routers/deck_optimizer.py`)

Extends the existing engine-only router (`/deck-optimizer/*`, mounted at `code/server/api.py:134`) with **zero app SQLAlchemy DB/auth coupling**. Existing `GET /models`, `POST /optimize`, and `POST /evaluate` routes remain backward-compatible.

### 8.1 Endpoint Summary

| Method & Path | Mode | Purpose |
| :--- | :---: | :--- |
| `GET /deck-optimizer/stores` | Sync (TTL cached 10 min) | List/search DigiLab stores & scenes (`?q=Card+Haven&min_tournaments=2`). Returns `503` with `digilab_available: false` if DigiLab is unreachable (UI falls back to `deck_library` / custom meta). |
| `POST /deck-optimizer/meta/build` | Sync (`< 1 s`) | Build a `MetaFieldSnapshot` from DigiLab store/scene + optional `roster_override` + recency/threat/walk-in knobs. Supports `source: "digilab" \| "deck_library" \| "custom"`. |
| `POST /deck-optimizer/curve` | Sync (`< 10 ms`) | Compute exact analytical hypergeometric `CurveReport` for a deck + optional `candidate_swaps[]` returning per-swap `delta_curve`. |
| `POST /deck-optimizer/propose` | Sync (`< 500 ms`) | Run Hybrid Proposal Engine (Surrogate + Attention Policy) against a `MetaFieldSnapshot` + `CandidatePool` constraints + optional `eval_report` diagnostics + optional curve guardrails. Returns Top-$K$ ranked swap plans. |
| `POST /deck-optimizer/jobs/evaluate` | Async Job | Launch Tier-1 `DeckSimulator` evaluation (single deck or batch of finalists vs. `MetaFieldSnapshot` using `v3` Pilot + cross-profile opponents + inline $V(s_t)$ + `CardTelemetry`). Returns `{job_id, status}`. |
| `POST /deck-optimizer/jobs/verify` | Async Job | Launch Tier-2 Rust `320/4` PIMC-MCTS shootout over Base + selected finalists. Returns `{job_id, status}` resolving to `architect-fidelity-report-v1`. |
| `GET /deck-optimizer/jobs/{job_id}` | Sync Poll | Retrieve job status (`queued \| running \| completed \| failed \| cancelled`), progress (`games_completed / games_total`, `current_variant`), and typed result payload. |
| `GET /deck-optimizer/jobs/{job_id}/events` | SSE Stream | Optional Server-Sent Events stream pushing progress frames (`progress`, `variant_done`, `completed`, `error`). |
| `DELETE /deck-optimizer/jobs/{job_id}` | Sync | Cancel an active evaluation/verification job cleanly. |
| `GET /deck-optimizer/pilots` | Sync | List available local/catalog `v3` and frozen `v2` pilot models (generalists + archetype specialists) and active Architect surrogate/policy checkpoints. |

### 8.2 Key Pydantic Request / Response Schemas

```python
class RosterConfirmEntry(BaseModel):
    player_name: str
    archetype: str
    attendance_prob: float = Field(1.0, ge=0.0, le=1.0)
    deck_override: Optional[List[str]] = None

class RosterOverride(BaseModel):
    exclude_players: List[str] = Field(default_factory=list)
    confirm_players: List[RosterConfirmEntry] = Field(default_factory=list)
    archetype_weight_overrides: Dict[str, float] = Field(default_factory=dict)
    walkin_prior: Optional[float] = Field(None, ge=0.0, le=1.0)

class MetaBuildRequest(BaseModel):
    source: Literal["digilab", "deck_library", "custom"] = "digilab"
    store_id: Optional[int] = None
    store_name: Optional[str] = None
    scene_id: Optional[int] = None
    since_date: Optional[str] = None            # default: 90 days ago
    event_type: Optional[str] = None
    half_life_days: float = Field(21.0, gt=0.0)
    threat_weight: float = Field(0.30, ge=0.0, le=0.5)
    walkin_prior: float = Field(0.20, ge=0.0, le=1.0)
    exclude_archetypes: List[str] = Field(default_factory=list)
    roster_override: Optional[RosterOverride] = None
    custom_opponents: Optional[List[dict]] = None
    max_lists_per_archetype: int = Field(5, ge=1, le=20)

class CurveRequest(BaseModel):
    main_deck: List[str]
    egg_deck: List[str] = Field(default_factory=list)
    preview_swaps: List[Tuple[str, str]] = Field(default_factory=list)  # (remove_id, add_id)

class CurveMetrics(BaseModel):
    counts: Dict[str, int]                      # lv3..lv7, digimon, tamer, option, ace, egg
    p_lv3_open: float
    p_lv3_mull: float
    p_egg_matched_lv3_mull: float
    p_t1_play_mull: float
    p_brick_mull: float
    p_top_heavy_open: float
    p_lv3_and_legal_lv4_t2: float
    p_lv3_lv4_lv5_chain_t3: float
    p_option_color_live: float
    mean_searcher_hit_rate: float
    worst_searcher_whiff_rate: float
    searcher_details: List[dict]                # [{card_id, reveal_k, hits_in_deck, whiff_rate}]

class CurveGuardrails(BaseModel):
    min_lv3_count: Optional[int] = None
    max_brick_mull: Optional[float] = None
    min_egg_matched_lv3_mull: Optional[float] = None
    min_lv3_lv4_t2: Optional[float] = None

class CardConstraintDto(BaseModel):
    min_count: int = 0
    max_count: Optional[int] = None
    locked: bool = False
    locked_count: Optional[int] = None

class ProposeRequest(BaseModel):
    archetype: str
    main_deck: List[str]
    egg_deck: List[str]
    field_snapshot: dict                        # MetaFieldSnapshot
    pilot_id: str = "auto"
    surrogate_model: str = "latest"
    policy_model: Optional[str] = "latest"
    mode: Literal["hybrid", "surrogate", "policy"] = "hybrid"
    max_swaps: int = Field(6, ge=1, le=12)
    top_k: int = Field(6, ge=1, le=12)
    extra_candidates: List[str] = Field(default_factory=list)
    card_constraints: Dict[str, CardConstraintDto] = Field(default_factory=dict)
    curve_guardrails: Optional[CurveGuardrails] = None
    use_restricted_list: bool = True
    baseline_diagnostics: Optional[dict] = None # DeckEvalReport from Tier-1 eval

class ProposedSwapPlan(BaseModel):
    plan_id: str
    source: Literal["hybrid", "surrogate_beam", "attention_policy"]
    swaps: List[dict]                           # [{step, removed, added, delta_curve_summary}]
    resulting_main_deck: List[str]
    predicted_wr: float
    predicted_wr_delta: float
    predicted_uncertainty: float
    curve_after: CurveMetrics
    top_matchup_deltas: List[dict]              # [{archetype, weight, wr_before, wr_after, delta}]
    rationale_tags: List[str]                   # e.g. ["targets_high_loss_mass:Rocks", "improves_t2_curve"]

class ProposeResponse(BaseModel):
    baseline_predicted_wr: float
    baseline_curve: CurveMetrics
    plans: List[ProposedSwapPlan]
    elapsed_ms: float
```

### 8.3 Async Job Hygiene & Limits

- In-memory `ArchitectJobManager` backed by a bounded `ProcessPoolExecutor` / Rust worker subprocess (`ARCHITECT_MAX_CONCURRENT_JOBS`, default `2`), with `30 min` completed-job TTL and graceful subprocess cancellation on `DELETE`.
- **Desktop vs. Hosted Web policy:** Desktop Tauri local backend defaults to full Tier-1 + Tier-2 budgets; hosted web deployments enforce configurable caps (`ARCHITECT_MAX_TIER1_GAMES=200`, `ARCHITECT_ENABLE_TIER2=0` unless enabled for admin/pro tiers) and rate limiting via existing `SlowAPIMiddleware`.

---

## 9. Frontend DeckBuilder UI Integration (`code/frontend/src/`)

Integrates directly into [`DeckBuilderWorkbench`](file:///home/antigravity/mammalwithashell/digimon-deck-list-builder/code/frontend/src/pages/DeckBuilderPage.tsx#L144) (hidden when `embedded === true` so the pre-queue match overlay stays uncluttered).

### 9.1 New Frontend Modules

- `code/frontend/src/api/architectApi.ts` — typed client wrapping `/deck-optimizer/*` (`listStores`, `buildMetaField`, `computeCurve`, `proposeSwaps`, `startEvaluateJob`, `startVerifyJob`, `pollJob`, `cancelJob`, `listPilots`).
- `code/frontend/src/stores/architectStore.ts` — Zustand store holding active `fieldSnapshot`, `rosterOverride`, `cardConstraints` (per-card locks/min/max), `curveGuardrails`, `liveCurve`, `baselineEval`, `proposals`, `activePreviewPlanId`, and `activeJob` state (plus pre-apply deck snapshot for 1-click Undo).
- `code/frontend/src/components/deckbuilder/CurveStrip.tsx` — compact live hypergeometric curve widget inside `bld-deck`.
- `code/frontend/src/components/deckbuilder/ArchitectDrawer.tsx` — slide-over tuning workspace with three tabs (`Local Meta`, `Pilot Diagnostics`, `Proposals & Verify`).
- `code/frontend/src/components/deckbuilder/RosterOverrideModal.tsx` — quick editor for Cardhaven regulars & attendance overrides.

### 9.2 UX Flow Inside `DeckBuilderPage`

1. **Always-On Live Hypergeometric Curve Strip (`CurveStrip.tsx`):**
   - Mounted directly above `bld-deck-list` inside `bld-deck` (collapsible).
   - Calls `POST /deck-optimizer/curve` (150ms debounced on `mainDeck` / `eggDeck` edits).
   - Displays 5 scannable pills with color-coded thresholds: **Lv.3 (Mull)**, **Egg-Match Lv.3**, **Lv.3→4 T2**, **Brick %**, and **Searcher Whiff %**, with a hover popover showing per-searcher target counts and Lv.3→4→5 chain odds.
   - When a proposal is hovered/previewed, pills show inline green/red deltas (e.g., `88.4% (+3.1%)`).
2. **Inline Card Lock / Ratio Pins on `bld-row`:**
   - When `ArchitectDrawer` is open, each main-deck row in `bld-deck` reveals a compact lock toggle (`🔒`) and optional `min–max` badge (writing to `architectStore.cardConstraints`). Digi-Eggs display a fixed `EGG (LOCKED)` indicator in v2.0.
3. **`TUNE FOR META` Button in `bld-top`:**
   - Placed in `.right` of `bld-top` next to `VALIDATE`, opening `ArchitectDrawer` (480px slide-over or docked side panel so `bld-deck` remains visible for live diff preview!).
4. **`ArchitectDrawer` — 3 Focused Tabs:**
   - **Tab 1: Local Meta (Store Night)**
     - Store selector (DigiLab autocomplete, e.g. *The Card Haven*) or *Global Library* / *Custom Meta* toggle.
     - Controls: Lookback window (`30d / 60d / 90d`), Recency Half-Life, Swiss Threat Weighting slider, Walk-In Prior slider, **Edit Monday Roster** button (`RosterOverrideModal` listing detected regulars with checkboxes + archetype dropdowns).
     - Visual summary: sorted expected room share bars (split into regular share vs. walk-in share), velocity arrows (`+4.2%`), local deck-pool list count badge (`4 local lists`), and an explicit **Coverage Alert Banner** whenever any archetype fell back to Tier B/C or was dropped at Tier D.
   - **Tab 2: Pilot Diagnostics**
     - Pilot selector (`v3 Generalist`, `v3 Archetype Specialist`, etc.) + Opponent Pilot mode (`Auto Strongest` / `v3 Generalist` / `Greedy Baseline`) + Game budget (`50 / 100 / 200`).
     - **Run Pilot Eval** button triggers `POST /deck-optimizer/jobs/evaluate` with live progress bar + Cancel button.
     - Renders two compact diagnostic tables:
       - **Matchup Loss-Mass Table:** sorted by `loss_mass` ($w_j(1 - \text{WR}_j)$) descending, showing Meta %, WR, Play/Draw split, Avg Loss Turn, Opp Sec Left, $V(s_0)$, and Worst Swing Turn.
       - **Card Telemetry Table:** sorted by `dead_in_hand_rate` or `mean_dv_on_play`, showing Copies, Seen %, Play Conv %, Dead %, GIH WR $\Delta$, and $\Delta V_{\text{play}}$. Clicking a row focuses that card in `bld-preview` and highlights it in `bld-deck`.
   - **Tab 3: Proposals & Verify**
     - Controls: Max Swaps (`1–10`), Mode (`Hybrid / Surrogate / Policy`), Personal Extra Pool picker, optional Curve Guardrails toggles.
     - **Propose Swaps** calls `POST /deck-optimizer/propose` (`< 500 ms`), listing Top-$K$ ranked swap plans as cards with:
       - Exact `-Card` / `+Card` chips
       - Predicted ETWR $\Delta$ $\pm$ uncertainty
       - Curve $\Delta$ chips (Brick %, Lv.3→4 %)
       - Top 3 affected Cardhaven matchups (`Rocks +6.2%`, `Medusamon -1.1%`)
     - Action buttons on plans:
       - **Preview Diff:** overlays `-N` (red) / `+N` (green) badges and ghost rows for newly added cards directly inside `bld-deck` without mutating the deck yet.
       - **Tier-1 Sim Selected:** runs live `v3` `.onnx` paired-seed verification on Base + checked plans.
       - **Tier-2 MCTS Verify:** runs Rust `320/4` PIMC-MCTS shootout (when enabled by server config), displaying verified rank, Spearman $\rho$ confidence badge, and a warning pill if `needs_targeted_distill` triggers on a newly added tech card.
       - **Apply Plan:** commits the swaps to `useDeckBuilderStore` in one batch (marking deck dirty so user can `SAVE`) and surfaces an **Undo Applied Plan** toast.

---

## 10. Phased Implementation Roadmap & Verification Gates

Following the staged rollout order so Mondays get immediate value while laying clean foundations for the full Hybrid stack:

### Phase 1: Core Engine/Sim Seams, Curve Engine & Cardhaven Field Builder
- **Files:**
  - `code/digimon_gym/agents/architect_optimizer.py` (fix `state_dim` bug)
  - `code/digimon_gym/agents/architect_simulator.py` (cross-profile `get_board_tensor_for_profile`, `seed` kwarg + CRN paired seeds, `OpponentPilotResolver`, inline `value` capture + `critic_calibrated` guard, structured `DeckEvalReport` + `CardTelemetry`, Neyman allocation)
  - `code/digimon_gym/agents/architect_curve.py` (exact analytical hypergeometric 32-dim curve engine + `delta_curve`)
  - `code/digimon_gym/agents/architect_field.py` (DigiLab player-mixture Field Builder, recency/threat/walk-in math, manual roster override, 4-tier coverage fallback, `MetaFieldSnapshot`)
  - `code/tools/store_night.py` (wire `FieldBuilder`, `CurveMetrics`, `DeckEvalReport`, coverage report)
- **Verification Gate:**
  - Unit tests verifying exact hypergeometric formulas against Monte Carlo draws (`100k` shuffles, error `< 0.005`), egg-color legality checks, and searcher whiff math.
  - Unit tests for `FieldBuilder` (recency decay, threat weighting, manual override precedence, Tier A→B→C→D fallback, `training_gate=True` enforcement).
  - Integration test running `DeckSimulator.evaluate_deck_detailed` with a calibrated `standard_v3` `.onnx` pilot vs. a frozen `standard_lite_v2` `.onnx` opponent confirming non-null inline `avg_v0`, `CardTelemetry`, paired-seed variance reduction, and automatic suppression of inline value features when `critic_calibrated=False`.

### Phase 2: Card/Meta Encoders, Pairwise Matchup Surrogate & Surrogate Beam Search
- **Files:**
  - `code/digimon_gym/agents/architect_card_features.py` (baked `SharedCardEncoder` loader + 48-dim `ArchitectMetaTechFeatures`)
  - `code/digimon_gym/agents/architect_surrogate.py` (Cross-Attention Pairwise Matchup Surrogate ensemble + shard/cache dataset ingestion)
  - `code/digimon_gym/agents/architect_search.py` (Surrogate-Guided Beam Search + curve guardrails + Tier-1/Tier-2 verification driver wired through PR #818's `evaluate_sprt_gate_decision`)
  - `code/tools/train_architect_surrogate.py` (CLI training entrypoint with `training_gate=True`)
- **Verification Gate:**
  - Held-out matchup calibration test: Surrogate ensemble achieves Spearman $\rho \ge 0.70$ and calibrated uncertainty on unseen deck-variant panels (outperforming card-bag baselines without `architect_curve.py`).
  - End-to-end `store_night.py --optimize --tier2-verify` dry run and live Cardhaven benchmark confirming Tier-1 + Adaptive SPRT Tier-2 ranking improvement over base decklist.

### Phase 3: Meta-Conditioned Attention Swap Policy, Hindsight Meta Replay & `v3` CoTrainer
- **Files:**
  - `code/digimon_gym/agents/architect_policy.py` (`MetaAttentionSwapPolicy` reusing PR #818 `PreLNAttentionBlock` / `CrossAttentionBlock` + Dueling factorized `(cut, add, STOP)` pointer head with raw-embedding substitution residual $e_i^\top W_{\text{sub}} e_k$)
  - `code/digimon_gym/agents/architect_hmr.py` (Meta-Independent Matchup Store + Hindsight Meta Replay sampler for offline generalist prior → per-archetype specialist fine-tuning)
  - `code/digimon_gym/agents/architect_proposer.py` (Hybrid Surrogate + Policy proposal fusion)
  - `code/digimon_gym/agents/architect_training.py` (add `--arch attention_v2 --hmr --warm-start-prior` path while keeping legacy DQN path backward-compatible during migration)
  - `code/digimon_gym/agents/architect_cotraining.py` (upgrade `CoTrainer` to cheap `v3` KL-PPO specialist re-forks with `DeckPoolWrapper` over `CandidatePool`, mandatory `--calibrate-critic-only`, targeted MCTS burst on `needs_targeted_distill`, and `evaluate_sprt_gate_decision` promotion)
- **Verification Gate:**
  - Meta-sensitivity unit & behavioral test: given the exact same base deck and two opposite `MetaFieldSnapshot` rooms (e.g., wide-board effect-play room vs. tall-DP stack room), the trained `MetaAttentionSwapPolicy` proposes distinct, counter-appropriate swaps with zero retraining.
  - Variable-$N$ / variable-$K$ equivariance test: permuting opponent order produces identical Q-values (`max_abs_diff < 1e-5`); adding a brand-new unseen candidate card runs cleanly with zero shape errors.
  - `CoTrainer` integration smoke test confirming KL-PPO specialist fork → `--calibrate-critic-only` → single-graph ONNX export → SPRT gate round-trip.

### Phase 4: FastAPI `/deck-optimizer/*` v2 Endpoints & React DeckBuilder UI
- **Files:**
  - `code/server/routers/deck_optimizer.py` (v2 routes, Pydantic schemas, `ArchitectJobManager`, SSE stream, DigiLab fallback)
  - `code/frontend/src/api/architectApi.ts`, `code/frontend/src/stores/architectStore.ts`
  - `code/frontend/src/components/deckbuilder/CurveStrip.tsx`, `ArchitectDrawer.tsx`, `RosterOverrideModal.tsx`
  - `code/frontend/src/pages/DeckBuilderPage.tsx`, `DeckBuilderPage.css`
  - `code/tests/api/test_deck_optimizer_v2.py`, `code/frontend/src/pages/DeckBuilderPage.test.tsx`
- **Verification Gate:**
  - FastAPI router tests covering all sync + async job lifecycle endpoints (including cancellation, DigiLab-offline fallback, and `training_gate` remaining ungated on hosted deck tools per `test_deck_optimizer_ungated.py`).
  - Vitest / React Testing Library tests for `CurveStrip` live updates, `ArchitectDrawer` tabs, roster override editing, diff preview overlay, and Apply + Undo round-trip on `useDeckBuilderStore`.

---

## 11. Key Risks & Mitigations

| Risk | Mitigation |
| :--- | :--- |
| **Pilot–Reality Gap** (Tier-1 `.onnx` pilot misplays a subtle tech card, causing Architect to cut a card a human should play) | Pre-condition the specialist pilot via Stage -1 (`DeckPoolWrapper` flex variants over `CandidatePool`), surface `CardTelemetry.play_conversion` prominently in CLI & UI, verify finalists via Adaptive SPRT Tier-2 Rust `320/4` MCTS (`architect_fidelity_eval.py`), and trigger targeted `600`-game MCTS bursts on `needs_targeted_distill` disagreements. |
| **PPO Critic Value Inflation** (KL-PPO specialist forks inflate $V(s_t)$, skewing Tier-2 MCTS leaf evals and inline $\Delta V$ diagnostics) | Enforce the ~1-minute `--calibrate-critic-only` pass before exporting any PPO specialist `.onnx` for Architect, stamp `critic_calibrated` in ONNX metadata, and automatically disable inline value features in `DeckSimulator` if uncalibrated. |
| **Overfitting to Small Store Samples** (Cardhaven has only 10–18 players/week; one weird night could skew room weights) | Recency decay ($H = 21$d) + empirical-Bayes WR shrinkage on threat multipliers + `20%` walk-in/velocity prior + explicit manual roster override when the user knows who is attending. |
| **Surrogate Extrapolation on Novel Swaps** | Deep ensemble epistemic uncertainty penalty ($-\beta_{\text{unc}} \hat{\sigma}_j$), explicit analytical hypergeometric curve features (`architect_curve.py`), and mandatory Tier-1 paired-seed Rust simulation before declaring any swap an upgrade. |
| **DigiLab Connectivity / Missing Player Column** | `FieldBuilder` gracefully falls back to store-level recency shares if player identity is absent, and `/deck-optimizer/meta/build` falls back to `data/deck_library.json` or custom opponent lists if DigiLab is unreachable. |
| **Stale Baked `SharedCardEncoder` When Pilot Updates** | Record `pilot_model_sha256` and `card_encoder_hash` in every Surrogate and Policy checkpoint metadata; warn or trigger lightweight fine-tuning when upgrading to a new `v3` Pilot generation. |
