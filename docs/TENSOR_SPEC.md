# Game State Tensor Specification

## Physical card page allocation (migration in progress)

The coordinated `support-complete-digivolution-source-choices` migration grows
each of the 32 pending-choice rows from 96 to 128 floats. Existing offsets
0–85 remain unchanged, including the typed count-choice fields. Rust implements
the allocation below and the exported descriptors name every offset. Binding,
model and runtime requalification remains necessary before training admission.

| Offset | Meaning |
| --- | --- |
| 86 | Physical card page row present |
| 87–89 | Commit, previous page, next page or presentation refresh flags |
| 90 | Typed zone: 1 battle source, 2 breeding source, 3 security, 4 hand, 5 trash, 6 battle top |
| 91 | Zone owner relative to observer |
| 92 | Current carrier slot |
| 93 | Permitted printed registry card ID; hidden/navigation rows zero |
| 94–97 | Prompt ID, four normalized 16-bit limbs |
| 98–101 | Page generation, four limbs |
| 102–105 | Page index, four limbs |
| 106–109 | Page count, four limbs |
| 110–113 | Current source/security position, four limbs |
| 114–117 | Stable carrier identity, four limbs |
| 118 | Carrier present |
| 119 | Identity visible to this observer |
| 120 | Decline or forced unavailable-completion flag |
| 121 | Inspection-only card row, never a legal commit |
| 122–127 | Reserved zero |

Internal physical card handles never appear as policy card IDs. Row order
follows `cardChoice.rows` for owned pages, including nonselectable inspection
rows and navigation; other prompts retain `valid_action_ids` order. A row's printed
card identity must obey observer visibility; inspection permissions do not
transfer to opponents or hidden spectators. Metadata never grants legality.
The wire operations `refresh_page` and `finish_impossible` reuse navigation
flag 89 and completion flag 120 respectively; they allocate no new tensor
positions. The former rebuilds stale security presentation without game effects,
while the latter abandons an impossible operation without paying its cost or
running its success tail. The action mask distinguishes these forced recovery
operations from ordinary card commits.

The extra 1024 floats yield Rust layout sizes 9434 (`standard_lite_v2`), 9874
(`standard_lite_deck_v2`), and 44506 (`standard_full_v2`). All later sections
shift by 1024. The active feature schemas are `standard_lite_v2.4`,
`standard_lite_deck_v2.3` and `standard_full_v2.5`, with action schema version 2.
The canonical hashes below are verified against exported positions and sections.
Tensor version remains 2; action capacity remains 2192. Compact compatibility
remains engine-only. Use exported layouts rather than copied numbers
when constructing training, inference, export, or frontend contracts. Existing
weights require authentic matching contracts; stamping new metadata on old
weights cannot migrate their semantics.

The game state is encoded as a flat `float32` tensor from one player's perspective.
Card identities are integer registry indices (float-cast). The `nn.Embedding` lookup
happens inside the `CardEmbeddingExtractor` on the GPU, not in the tensor writer.

## Constants

| Constant | Value | Notes |
|---|---:|---|
| `TENSOR_SIZE` | 9874 | Engine default — `standard_lite_deck_v2`. Top-level Rust `tensor::TENSOR_SIZE` and PyO3 `digimon_engine.TENSOR_SIZE` both report this value. |
| `ACTION_SPACE_SIZE` | 2192 | Unchanged by the default-profile flip. |

`standard_compact_v1`-specific layout constants (`SLOT_SIZE = 40`, `FIELD_SLOTS = 14`, `MAX_HAND = 20`, etc.) are now reachable only via their module path: `digimon_engine::tensor_profiles::standard::v1::*` in Rust. (The Python training adapter `digimon_gym.tensor_profiles.get_tensor_profile` no longer serves `standard_compact_v1` — see the retirement note under *Tensor Profiles*.) They are no longer re-exported from the top-level `tensor` module — code that imported them from there must migrate either to the explicit module path (if it intentionally targets v1) or to `TensorSection` / `TensorSlotLayout` profile metadata (if it wants the active default).

## Tensor Profiles

The engine default pilot observation profile is **`standard_lite_deck_v2`** (current layout `9874` floats; default selected 2026-05-25 per the `flip-engine-default-to-lite-deck-v2` change). It is selected by:

- Rust: `tensor_profiles::standard::DEFAULT_PROFILE`, `tensor_profiles::default_profile()`, `observation::default_observation_profile()` — all return the same value.
- Python: `digimon_engine.DEFAULT_OBSERVATION_PROFILE` and `digimon_engine.TENSOR_PROFILE_ID` both report `"standard_lite_deck_v2"`.

`standard_lite_v2` (`9434` floats) is the lite_deck_v2 prefix without the own-original-decklist section. Callers that don't need decklist-aware observations can request it explicitly via `observation_profile="standard_lite_v2"` on `RustHeadlessGame`, `--tensor-profile standard_lite_v2` on `pilot_training`, or `profile_by_id("standard_lite_v2")` from Rust.

`standard_compact_v1` (`1375` floats) is the historical baseline profile. It remains reachable **on the Rust side** for legacy callers (parity tests, archived recordings, baseline models) via `observation_profile="standard_compact_v1"` and `profile_by_id("standard_compact_v1")`. Existing ONNX checkpoints trained against this profile are NOT loadable through the engine's default surface — they must be loaded with an explicit profile pin and an action-space-compatible inference path.

> **Retired from the training env — 2026-05-30:** Per the
> `make-training-build-legacy-free` change, the Python training adapter
> (`digimon_gym.tensor_profiles.get_tensor_profile` / `DigimonEnv`) no longer
> serves `standard_compact_v1`; requesting it raises `ValueError` naming
> `standard_lite_v2` (the training default). `DigimonEnv` is now Rust-only (the
> Python `HeadlessGame` backend was removed). The Rust `build_tensor_standard_compact_v1`
> builder above is unaffected — compact remains available on the engine side for
> offline parity use.

`standard_full_v2` (`44506` floats) is the maximally informative profile used for full-state agents; unchanged by the default flip.

### `standard_lite_v2`

> **Task S1.4:** the v2 `PERM_MAX_SOURCES` grew `11 → 12` so the tensor
> surfaces every digivolution-source slot the action space can select. The
> `SOURCE_SELECT` and `BREEDING_SOURCE_SELECT` action ranges use
> `SOURCES_PER_FIELD = 12`; previously only 11 source slots were encoded, so
> source index 11 — including a breeding-carrier's 12th source reachable via
> `BREEDING_SOURCE_SELECT` — was selectable but invisible to the agent. Each
> permanent slot grew 3 floats (`slot_size` `96 → 99`), `permanent_slots`
> `2880 → 2970`, `tensor_size` `8320 → 8410`, every section after
> `permanent_slots` shifted `+90`, and `feature_schema_version` bumped to
> `standard_lite_v2.2`. `standard_compact_v1` (`MAX_SOURCES` stays 11) is
> unchanged.

| Field | Value |
|---|---:|
| `id` | `standard_lite_v2` |
| `version` | 2 |
| `tensor_version` | 2 |
| `feature_schema_version` | `standard_lite_v2.4` |
| `tensor_size` | 9434 |
| `field_slots` | 15 |
| `slot_size` | 99 |
| `max_sources` | 12 |
| `card_id_slot_count` | 604 |
| `scalar_slot_count` | 8830 |

Top-level sections:

| Section id | Start offset | Shape | Size |
|---|---:|---:|---:|
| `global_features` | 0 | `[64]` | 64 |
| `player_summary` | 64 | `[2][32]` | 64 |
| `permanent_slots` | 128 | `[2][15][99]` | 2970 |
| `own_hand` | 3098 | `[30][32]` | 960 |
| `known_zone_cards` | 4058 | `[120][8]` | 960 |
| `decision_context` | 5018 | `[64]` | 64 |
| `pending_choice_features` | 5082 | `[32][128]` | 4096 |
| `reserved` | 9178 | `[256]` | 256 |

`standard_lite_v2` card ID positions total `604`; scalar positions total `8830`. These lists, the section table, layout hash, tensor version, and feature schema version are exported by `digimon_engine.get_observation_layout("standard_lite_v2")`.

Observation construction may reuse an engine-produced action mask through
`build_observation_tensor_with_mask`, provided the mask belongs to the exact
same immutable game state and observer. Lite-derived profiles share that mask
across their affordance features and combine source-effect inspection within
one build. No dynamic results persist across state changes. These are
implementation optimizations: tensor values, redaction, layout and schema
versions remain unchanged.

The source-kind features in pending effect-choice rows currently encode four
single categories: Digimon, Tamer, Option and Rule. The engine's compound
`DigimonAndTamer` origin has no bucket in this profile and is encoded as all
zeros, like missing source-kind metadata. This is a known observation
limitation: a policy cannot distinguish the compound origin from unknown
using those bits. The engine retains the compound type for effect resolution
and immunity, and action masks remain authoritative. This limitation also
applies to profiles that reuse these pending-choice rows. Encoding compound
membership requires a versioned observation-contract change; it must not be
silently assigned to one existing category.

> **Semantics note — 2026-10-17 (no profile version bump):** a Digimon token's
> effects now carry the Digimon source kind (§15-2-1-1, §4-21-1;
> `G-ENGINE-TOKEN-EFFECT-SOURCE-KIND-IS-RULE`), so a pending effect-choice row
> whose source is a token sets the Digimon bucket (0) where it used to set the
> Rule bucket (3). The tensor shape, offsets and layout hash are unchanged; the
> Rule bucket now means genuinely card-less processing only. Token effects are
> rare, so existing checkpoints are kept (controller ruling for Plan 4 Task 26);
> if a trained policy turns out to depend on the old meaning, the remedy is a
> versioned profile.

### `standard_lite_deck_v2`

`standard_lite_deck_v2` is the Rust engine default fair-information profile, including the composition of the player's original deck. In `DigimonEnv` and pilot training it is an explicit opt-in; their default remains `standard_lite_v2`. It reuses all `standard_lite_v2` sections and appends `own_original_decklist[55][8]` before `reserved`. Choosing it does not change `ACTION_SPACE_SIZE`, action masks, or action decoding.

The decklist section encodes the observer's original submitted deck composition only:

- Rows represent unique card IDs, not physical copy rows.
- Rows are sorted by stable card-registry index, not submitted order or shuffled order.
- Opponent decklist composition is not encoded.
- Current shuffled deck order, topdeck identity, and face-down security identity are not encoded.
- Counts are original submitted counts; this profile does not encode remaining-count inference.

| Field | Value |
|---|---:|
| `id` | `standard_lite_deck_v2` |
| `version` | 2 |
| `tensor_version` | 2 |
| `feature_schema_version` | `standard_lite_deck_v2.3` |
| `tensor_size` | 9874 |
| `field_slots` | 15 |
| `slot_size` | 99 |
| `max_sources` | 12 |
| `card_id_slot_count` | 659 |
| `scalar_slot_count` | 9215 |

Top-level sections:

| Section id | Start offset | Shape | Size |
|---|---:|---:|---:|
| `global_features` | 0 | `[64]` | 64 |
| `player_summary` | 64 | `[2][32]` | 64 |
| `permanent_slots` | 128 | `[2][15][99]` | 2970 |
| `own_hand` | 3098 | `[30][32]` | 960 |
| `known_zone_cards` | 4058 | `[120][8]` | 960 |
| `decision_context` | 5018 | `[64]` | 64 |
| `pending_choice_features` | 5082 | `[32][128]` | 4096 |
| `own_original_decklist` | 9178 | `[55][8]` | 440 |
| `reserved` | 9618 | `[256]` | 256 |

`own_original_decklist[row]` fields:

| Offset | Field |
|---:|---|
| 0 | Present flag |
| 1 | Card ID registry index |
| 2 | Original copy count divided by `4.0` |
| 3 | Main-deck flag |
| 4 | Digi-Egg flag |
| 5-7 | Reserved, currently `0.0` |

`standard_lite_deck_v2` card ID positions total `659`; scalar positions total `9215`. The 55 decklist card ID offsets are included in `card_id_positions` so `CardEmbeddingExtractor` embeds them like other card identities.

### `standard_v3`

`standard_v3` (`5890` floats, `tensor_version = 3`, `feature_schema_version = standard_v3.0`, `layout_hash = sha256:605585e672149a748e818a42808786cad3d12dbe79de01e3b3b08d695a95ef2a`) is the compact, collision-free, entity-native observation profile designed for `EntityAttentionRecurrentPolicy` and multi-fidelity Architect pilots. Compared to `standard_lite_deck_v2` (`9874`) and `standard_lite_v2` (`9434`), it cuts total size by **38–40%** (dropping redundant static card features already baked into `SharedCardEncoder`, duplicated `decision_context`, opaque 4-limb `u64` internal IDs, and `reserved` zeros) while keeping `ACTION_SPACE_SIZE = 2192` (`SCHEMA_VERSION = 2`) unchanged so `standard_v3` models spar directly against frozen legacy `standard_lite_v2` models via cross-profile seating.

| Field | Value |
|---|---:|
| `id` | `standard_v3` |
| `version` | 3 |
| `tensor_version` | 3 |
| `feature_schema_version` | `standard_v3.0` |
| `tensor_size` | 5890 |
| `field_slots` | 15 |
| `slot_size` | 92 |
| `max_sources` | 12 |
| `card_id_slot_count` | 727 |
| `scalar_slot_count` | 5163 |

Top-level sections:

| Section id | Start offset | Shape | Size | Key `v3` Additions & Compactions |
|---|---:|---|---:|---|
| `global_features` | 0 | `[48]` | 48 | Global + phase + pending summary + **13-float active combat context** (`in_combat`, attacker/defender owner & slot & effective DP, DP advantage, security checks, block/counter/alliance flags) |
| `player_summary` | 48 | `[2][28]` | 56 | 8 zone counts + **19 player-level floodgate/restriction features** (`cannot_gain_memory`, `cannot_play_digimon_by_effect`, `cannot_use_option_cards`, `cannot_activate_{on_play,when_digivolving,when_attacking,main_or_sec}`, `cannot_unsuspend_phase`, normalized `cannot_play_dp_cap / DP_NORM`, etc.) + **`floating_dp_delta / DP_NORM`** (lingering blankets like EX4-074 Ruin Mode even on empty boards) |
| `active_lingering_effects` | 104 | `[8][8]` | 64 | Up to 8 active board-wide lingering `FloatingMassModifier`s and `DynamicTriggeredGrant`s (EX4-074 ShineGreymon: Ruin Mode, BT25-059 / BT26-032 Ceresmon, EX1-068 Ice Wall!, BT25-104 Marcus Damon) with **`source_card_id`** (`[CARD_ID]`), source player, target side, DP delta, immunity/protection flag, restriction/trigger flag, and remaining turns |
| `permanent_slots` | 168 | `[2][15][92]` | 2760 | 56-float header (no `slot/14.0` index leak for strict permutation equivariance; `top_card_id`, **2 visible `linked_card_id`s**, `base_dp`/`effective_dp`/`dp_modifier_delta`, `facedown_source_count`, **`<Succession>`-aware & linked-card deduplicated OPT totals on BOTH own and opponent permanents** [e.g. BT25-077 / BT26-080 Bacchusmon], `delay_armed`, `placed_this_turn`, `turn_played_delta`, `summoning_sick`, `effective_sa_delta`, `is_current_attacker`/`is_current_defender`, 16 permanent modifier/keyword bits, `effective_level`, `is_digimon_now`, `cannot_be_blocked`, plus **8 non-Lv.3 floodgate/suppression/protection features**: `cannot_suspend`, `cannot_digivolve`, `cannot_activate_when_digivolving`, `cannot_activate_when_attacking`, `cannot_activate_other_effects` [BT10-042 / BT24-040 Venusmon], `cannot_be_attacked_or_targeted`, `removal_or_stack_protected`, `granted_triggered_count`) + `12 × 3` source entries |
| `own_hand` | 2928 | `[30][12]` | 360 | `present`, `card_id`, 4 legal mask flags, `effective_play_cost`, `min_legal_digivolve_cost`, `can_digivolve_breeding/battle`, `cost_reduction_delta`, `can_counter_or_blast` |
| `known_zone_cards` | 3288 | `[120][4]` | 480 | `present`, `card_id`, `owner_rel`, `pos_norm` (own/opp trash, own/opp face-up security, revealed) |
| `pending_choice_features` | 3768 | `[32][56]` | 1792 | Exact raw `action_id` (`5`), `source_card_id` (`7`), 12 timing buckets, 5 multi-hot `source_kind` (`DigimonAndTamer` + `DigiEgg`), 15 effect categories, compact count-choice & owned card-choice page (`page_card_id` at `55`) |
| `own_original_decklist` | 5560 | `[55][6]` | 330 | `present`, `card_id`, `original_count/4`, fair-information `remaining_unseen/4`, `in_hand/4`, `in_trash/4` |

### `standard_full_v2`

`standard_full_v2` is an opt-in experimental profile. `standard_lite_v2`
remains the training-environment default; the Rust engine default is
`standard_lite_deck_v2`. Full v2 extends
`standard_lite_v2` with `action_id_features[2192][16]`.

> **Task S1.3:** `ACTION_SPACE_SIZE` grew `2168 → 2192` (appended
> breeding-carrier source-selection sub-range). `action_id_features` has
> one row per action ID, so it gained 24 rows (`24 * 16 = 384` floats):
> `tensor_size` `43008 → 43392`, `reserved` shifted `42752 → 43136`, and
> `feature_schema_version` bumped to `standard_full_v2.2`. The
> `ACTION_SPACE_SIZE`-independent `standard_compact_v1` and `standard_lite_v2`
> profiles are unchanged in size (their action mask, delivered separately,
> grows `2168 → 2192` automatically).

> **Task S1.4:** `standard_full_v2` re-exports the `standard_lite_v2`
> layout constants, so the v2 `PERM_MAX_SOURCES` `11 → 12` bump cascades:
> `permanent_slots` grew `2880 → 2970`, every section after it shifted
> `+90` (`action_id_features` `8064 → 8154`, `reserved` `43136 → 43226`),
> `tensor_size` grew `43392 → 43482`, and `feature_schema_version` bumped
> to `standard_full_v2.3`.

| Field | Value |
|---|---:|
| `id` | `standard_full_v2` |
| `version` | 2 |
| `tensor_version` | 2 |
| `feature_schema_version` | `standard_full_v2.5` |
| `tensor_size` | 44506 |
| `card_id_slot_count` | 604 |
| `scalar_slot_count` | 43902 |

Top-level sections:

| Section id | Start offset | Shape | Size |
|---|---:|---:|---:|
| `global_features` | 0 | `[64]` | 64 |
| `player_summary` | 64 | `[2][32]` | 64 |
| `permanent_slots` | 128 | `[2][15][99]` | 2970 |
| `own_hand` | 3098 | `[30][32]` | 960 |
| `known_zone_cards` | 4058 | `[120][8]` | 960 |
| `decision_context` | 5018 | `[64]` | 64 |
| `pending_choice_features` | 5082 | `[32][128]` | 4096 |
| `action_id_features` | 9178 | `[2192][16]` | 35072 |
| `reserved` | 44250 | `[256]` | 256 |

`action_id_features[action_id]` fields:

| Offset | Field |
|---:|---|
| 0 | legal flag, equal to `get_action_mask(player)[action_id]` |
| 1 | raw action ID normalized by `ACTION_SPACE_SIZE` |
| 2 | action family bucket |
| 3 | phase bucket |
| 4 | source zone bucket |
| 5 | source index bucket |
| 6 | target zone bucket |
| 7 | target index bucket |
| 8 | source permanent slot bucket |
| 9 | target permanent slot bucket |
| 10 | count commit flag; zero outside an active chooser count prompt |
| 11 | previous count page flag; zero outside an active chooser count prompt |
| 12 | uses hand card flag |
| 13 | uses permanent flag |
| 14 | prompt/selection action flag |
| 15 | next count page flag; zero outside an active chooser count prompt |

### `standard_compact_v1`

`standard_compact_v1` is the compact compatibility and baseline profile:

| Field | Value |
|---|---:|
| `id` | `standard_compact_v1` |
| `version` | 1 |
| `tensor_size` | 1375 |
| `field_slots` | 14 |
| `slot_size` | 40 |
| `max_sources` | 11 |
| `card_id_slot_count` | 520 |
| `scalar_slot_count` | 855 |

`standard_v1` and `compact_v1` are compatibility aliases for older code and design notes. New compact-profile code and model metadata should write `standard_compact_v1`.

Canonical tensor profile definitions live under `code/digimon-engine/src/tensor_profiles/<game_mode>/<version>.rs`. `standard_lite_v2` is defined in `code/digimon-engine/src/tensor_profiles/standard/v2_lite.rs`; `standard_lite_deck_v2` is defined in `code/digimon-engine/src/tensor_profiles/standard/v2_lite_deck.rs`; `standard_full_v2` is defined in `code/digimon-engine/src/tensor_profiles/standard/v2_full.rs`; `standard_compact_v1` is defined in `code/digimon-engine/src/tensor_profiles/standard/v1.rs`. `code/digimon-engine/src/observation/tensor.rs` is the default-profile facade, re-exported as `digimon_engine::tensor`; compact-specific writers and constants remain in the explicit v1 modules.

`standard_compact_v1` owns its structured layout tables in the registry: top-level sections, slot header fields, source fields, and the source stride live together with the profile so the card-ID and scalar positions are easy to audit. These tables use named offsets defined with the profile-owned layout constants instead of magic numeric indices.

### `standard_compact_v1` Sections

| Section id | Start offset | Length | Kind |
|---|---:|---:|---|
| `global` | `OFF_GLOBAL` = 0 | `GLOBAL_SIZE` = 10 | `Scalars` |
| `my_battle` | `OFF_MY_BATTLE` = 10 | `BATTLE_SIZE` = 560 | `PermanentSlots` |
| `opponent_battle` | `OFF_OPP_BATTLE` = 570 | `BATTLE_SIZE` = 560 | `PermanentSlots` |
| `my_hand` | `OFF_MY_HAND` = 1130 | `HAND_SIZE` = 20 | `CardIds` |
| `opponent_hand` | `OFF_OPP_HAND` = 1150 | `HAND_SIZE` = 20 | `CardIds` |
| `my_trash` | `OFF_MY_TRASH` = 1170 | `TRASH_SIZE` = 45 | `CardIds` |
| `opponent_trash` | `OFF_OPP_TRASH` = 1215 | `TRASH_SIZE` = 45 | `CardIds` |
| `my_security` | `OFF_MY_SECURITY` = 1260 | `SECURITY_SIZE` = 10 | `CardIds` |
| `opponent_security` | `OFF_OPP_SECURITY` = 1270 | `SECURITY_SIZE` = 10 | `CardIds` |
| `my_breeding` | `OFF_MY_BREEDING` = 1280 | `BREEDING_SIZE` = 40 | `PermanentSlots` |
| `opponent_breeding` | `OFF_OPP_BREEDING` = 1320 | `BREEDING_SIZE` = 40 | `PermanentSlots` |
| `revealed` | `OFF_REVEALED` = 1360 | `REVEALED_SIZE` = 10 | `CardIds` |
| `selection` | `OFF_SELECTION` = 1370 | `SELECTION_SIZE` = 5 | `Scalars` |

### Permanent Slot Header Fields

| Field id | Offset | Kind |
|---|---:|---|
| `top_card_id` | `SLOT_TOP_CARD_OFFSET` = 0 | `CardId` |
| `dp` | `SLOT_DP_OFFSET` = 1 | `Scalar` |
| `suspended` | `SLOT_SUSPENDED_OFFSET` = 2 | `Scalar` |
| `opt_total` | `SLOT_OPT_TOTAL_OFFSET` = 3 | `Scalar` |
| `opt_used` | `SLOT_OPT_USED_OFFSET` = 4 | `Scalar` |
| `linked_count` | `SLOT_LINKED_COUNT_OFFSET` = 5 | `Scalar` |
| `source_count` | `SLOT_SOURCE_COUNT_OFFSET` = 6 | `Scalar` |

### Source Entry Fields

| Field id | Per-source offset | Kind |
|---|---:|---|
| `card_id` | `SOURCE_CARD_ID_OFFSET` = 0 | `CardId` |
| `opt_state` | `SOURCE_OPT_STATE_OFFSET` = 1 | `Scalar` |
| `dp_contribution` | `SOURCE_DP_CONTRIBUTION_OFFSET` = 2 | `Scalar` |

### Source Stride

| Field | Value |
|---|---:|
| `source_start` | `SLOT_SOURCE_START_OFFSET` = 7 |
| `source_entry_size` | `SOURCE_ENTRY_SIZE` = 3 |
| `max_sources` | `MAX_SOURCES` = 11 |
| `slot_header_size` | `SLOT_HEADER_SIZE` = 7 |
| `slot_size` | `SLOT_SIZE` = `SLOT_HEADER_SIZE + MAX_SOURCES * SOURCE_ENTRY_SIZE` = 40 |

Future tensor profiles must define their own profile id and version, and must include matching tests and documentation updates.

## `standard_compact_v1` Top-Level Layout

| Index Range | Size | Section |
|---|---:|---|
| `0-9` | 10 | Global data |
| `10-569` | 560 | My battle area (`14 × 40`) |
| `570-1129` | 560 | Opponent battle area (`14 × 40`) |
| `1130-1149` | 20 | My hand card IDs (`20 × 1`) |
| `1150-1169` | 20 | Opponent hand card IDs (`20 × 1`) |
| `1170-1214` | 45 | My trash card IDs (`45 × 1`) |
| `1215-1259` | 45 | Opponent trash card IDs (`45 × 1`) |
| `1260-1269` | 10 | My security card IDs (`10 × 1`, face-up only; face-down = `0.0`) |
| `1270-1279` | 10 | Opponent security card IDs (`10 × 1`, face-up only; face-down = `0.0`) |
| `1280-1319` | 40 | My breeding area (`1 × 40`) |
| `1320-1359` | 40 | Opponent breeding area (`1 × 40`) |
| `1360-1369` | 10 | Revealed card IDs (`10 × 1`) |
| `1370-1374` | 5 | Selection context |

Temporary public revelation does not flip security cards face-up. The base
security ID slots above therefore remain zero for those face-down cards, even
while public UI/events and search information sets know their identities.
Existing owned pending-choice rows expose identities when the selection's
visibility permits them. This preserves the active profile and layout contract.

## Global Data (`0-9`)

| Index | Field | Notes |
|---:|---|---|
| `0` | Turn count | `turn_count / 30.0` clamped to `1.0` |
| `1` | Phase | `GamePhase` enum value |
| `2` | Memory | `memory / 10.0`, relative to observer (`+` means observer-favored) |
| `3-9` | Reserved | `0.0` |

### GamePhase Values

| Value | Phase |
|---:|---|
| `0` | Start |
| `1` | Draw |
| `2` | Breeding |
| `3` | Main |
| `4` | End |
| `5` | SelectTarget |
| `6` | SelectMaterial |
| `7` | BlockTiming |
| `8` | CounterTiming |
| `9` | SelectTrash |
| `10` | SelectSource |
| `11` | SelectHand |
| `12` | SelectReveal |
| `13` | SelectEffectChoice |
| `14` | SelectSecurity |
| `15` | EndOfTurnAction |
| `16` | AllianceTiming |
| `17` | Mulligan |

## Permanent Slot Layout (`40` floats)

Each slot in battle area and breeding area uses this format.

### Header (`+0` to `+6`)

| Offset | Field | Notes |
|---:|---|---|
| `+0` | Top card ID | Integer registry index (0 = empty) |
| `+1` | DP | `dp / 30000.0` (normalized) |
| `+2` | Suspended | `1.0` suspended, `0.0` active |
| `+3` | OPT total | Count of OPT effects on permanent |
| `+4` | OPT used | OPT effects used this turn |
| `+5` | Linked count | Linked side cards count |
| `+6` | Source count | Digivolution stack size |

### Source Entries (`11 × 3` = `33` floats)

Start at `+7`, bottom-to-top ordering.

| Per-source Offset | Field | Notes |
|---:|---|---|
| `+0` | Source card ID | Integer registry index |
| `+1` | OPT state | `0` none/exhausted, `0..1` availability |
| `+2` | DP contribution | `dp_contribution / 30000.0` (normalized) |

## Card Identity Encoding

Card identities are encoded as integer registry indices (float-cast):

- `0` means empty/padding
- Production card indices come from stable explicit `index` values in `data/cards.json`.
  A card without one also encodes as `0`, indistinguishable from an empty slot; after an
  ingest, `python code/tools/build_registry.py --offline` assigns the next free indices,
  and `code/tests/test_cards_json_integrity.py` fails while any card lacks one
- Legacy/test card data without explicit indices uses a deterministic sorted fallback
- `CardRegistry` rejects duplicate explicit indices
- The `CardEmbeddingExtractor` contains a trainable `nn.Embedding(20000, 16)` that maps
  these integers to learned 16-float vectors on the GPU
- The embedding table is part of the model checkpoint — no external files at inference
- Warm-start: embedding weights can be initialized from autoencoder embeddings
  (`card_embeddings.npy`) for faster convergence

### Tensor Layout Metadata

Canonical tensor layout metadata lives in `code/digimon-engine/src/tensor_profiles/standard/`.
Observation layouts are exposed to Python by `digimon_engine.get_observation_layout(profile_id)`
and consumed through `digimon_gym.tensor_profiles.get_tensor_profile(profile_id)`.
The compact registry metadata remains available through `digimon_engine.get_tensor_profile()`
for `standard_compact_v1` compatibility.

The profile provides:

- `card_id_positions`: tensor indices that hold card IDs
- `scalar_positions`: tensor indices that hold scalar values
- Metadata used by `CardEmbeddingExtractor` to split observations for embedding lookup

There is no legacy Python tensor-layout fallback. Python consumers resolve layouts through the Rust/PyO3 registry.

## Selection Context (`1370-1374`)

These fields are populated only during selection phases:
`SelectTarget`, `SelectMaterial`, `SelectHand`, `SelectReveal`, `SelectEffectChoice`, `SelectSecurity`, `SelectTrash`, `SelectSource`.

Interrupt phases like `BlockTiming`, `CounterTiming`, `EndOfTurnAction`, and `AllianceTiming` do not use pending-selection context.

| Index | Field | Notes |
|---:|---|---|
| `1370` | Selection phase | Active selection phase value, else `0.0` |
| `1371` | Valid count | Number of legal selection options |
| `1372` | Selecting player | `1` or `2`, else `0` |
| `1373-1374` | Reserved | `0.0` |

## Perspective Rules

- "My" zones always appear before opponent zones
- Memory sign is observer-relative
- `get_board_state_tensor(1)` and `get_board_state_tensor(2)` produce mirrored perspectives

## Features Extractor

The `CardEmbeddingExtractor` is layout-driven. Training code passes the active observation layout, or the extractor resolves the profile from the observation shape:

1. Reads `card_id_positions`, `scalar_positions`, `tensor_size`, and layout metadata from the active profile.
2. Verifies the observation shape matches the profile tensor size and that card/scalar positions cover the tensor exactly once.
3. Looks up card IDs in `nn.Embedding(20000, 16)`.
4. Concatenates embedded card IDs with scalar positions.
5. Projects through `Linear(..., 512) + ReLU` to produce the 512-dim feature vector used by MLP or LSTM policy/value heads.

For `standard_lite_v2`, this means `572` card-ID positions embedded to `572 × 16 = 9152` floats, concatenated with `7838` scalar positions before projection. For `standard_lite_deck_v2`, this means `627` card-ID positions embedded to `627 × 16 = 10032` floats, concatenated with `8223` scalar positions before projection. For `standard_compact_v1`, the compatibility path remains `520` card-ID positions and `855` scalar positions.


## Dedicated count-choice contract

Count choices retain offsets 60–85 in the 128-wide pending-choice rows, in presentation order.
The following formerly reserved fields now have explicit meanings in all three
v2 profiles. This changes semantic layout hashes even though shapes stay fixed.
Non-count rows and non-chooser views encode zero in these fields.

| Row offset | Meaning |
|---|---|
| 60 / 61 / 62 | Commit count / previous page / next page flags |
| 63–66 | Exact declared count |
| 67–70 | Exact payable count |
| 71–74 | Zero-based page index |
| 75–78 | Page count |
| 79–82 | Physical host battle identity |
| 83 | Host relative player: +1 self, -1 opponent |
| 84 | Host field slot |
| 85 | Host present flag |
| 86–95 | Reserved, zero |

Each four-field integer uses little-endian 16-bit limbs divided by 65535.
Rounding each float times 65535 reconstructs every limb exactly, including full
u64 host identities. Declared executable DSL counts are limited to i64::MAX,
the existing Literal binding domain; real physical source-vector lengths fit
that domain. The encoder's u64 range does not imply a larger executable domain.

PyO3 `get_observation_layout` exports a `count_choice` descriptor containing
the encoding, denominator, limb count, and named row offsets. Consumers should
use this metadata rather than assuming numeric offsets. JSON DTOs transport
counts, pages, and physical identities as decimal strings to avoid JavaScript
integer rounding. The full profile additionally uses action-row fields 10, 11,
and 15 for commit, previous-page, and next-page flags respectively.

| Profile | Feature schema | Size | Layout hash |
|---|---|---:|---|
| `standard_lite_v2` | `standard_lite_v2.4` | 9434 | `sha256:b7916a3c03487daa53a7dffe87ce2ce44f8c43fa79e208726102f0f3811eee1a` |
| `standard_full_v2` | `standard_full_v2.5` | 44506 | `sha256:2fd19ee35786b40d294d8deaf5fda6f565b0731727adca8fecdfa7ae3235af65` |
| `standard_lite_deck_v2` | `standard_lite_deck_v2.3` | 9874 | `sha256:d7182574a93cc7472452c5f3d28343092613e1008ec44d3a6458d487aabfee8f` |

Tensor version remains 2 and action space remains 2192. Models with previous
same-shaped schemas are incompatible: inference, export, hosted publication,
and desktop download/use require exact equality of all six fields:
`observation_profile`, `tensor_version`, `feature_schema_version`, `tensor_size`,
`tensor_layout_hash`, and `action_space_size`. Missing metadata fails closed;
shape alone cannot identify semantics. The ONNX artifact embeds the tuple as
JSON custom metadata `digimon_contract`; the exported `.onnx.meta.json` sidecar
supplies the upload declaration, which the server compares with the artifact
and live registry. Re-export requires an authentic matching training contract;
stamping a legacy checkpoint with current metadata is not a migration.


### Model action semantic compatibility

Model training contracts require `action_schema_version` in addition to the six observation/action shape fields. Its sole authority is Rust `action::space::SCHEMA_VERSION`, exported by PyO3 as `ACTION_SCHEMA_VERSION`. Equal shapes do not imply compatible actions. Missing, malformed, or mismatched action semantics reject inference, checkpoint resume/export, publication, download and loading. Upload parsers preserve declared artifact values; they never stamp current semantics onto old weights. Legacy database rows remain null and incompatible. New training and newly initialized random exports may capture the current contract; re-export requires the authentic compatible training tuple. SCHEMA_VERSION is now 2 for owned physical card pages; old action semantics are incompatible even when ACTION_SPACE_SIZE remains 2192. Full selector and runtime qualification is still required before admitting the blocked cards.

---

### `standard_v4` (Entity-Native Combo, Trigger-Queue & Host-Link Profile)

`standard_v4` (`6450` floats, `tensor_version = 4`, `feature_schema_version = "standard_v4.0"`, `layout_hash = "sha256:8d082fef7158a0fea24fbceaf87092875ca7e388dd2ab3b075f2d97322c18dbc"`, `775` card-ID slots, `5675` scalar slots) extends `standard_v3` (`5890` floats) by `+560` floats while preserving zero `fuzz-tensor` collisions, single-pass `registry_effects` cost, strict permutation equivariance, and fair hidden-information boundaries.

| Section | Offset | Shape | Len | Notes |
|---|---:|---|---:|---|
| `global_features` | `0` | `[56]` | `56` | `v3` global/combat (`0..48`) + `effect_queue_len`, `opp_has_legal_blocker`, `opp_has_ace_candidate`, `attacker_is_direct_lethal`, `own_armed_sec_loss_reaction`, `own_armed_tamer_trash_reaction`, `own_armed_cost_reduction_count`, `own_hand_has_evo_chain` (`48..56`) |
| `player_summary` | `56` | `[2, 28]` | `56` | Same 28 per-player zone & floodgate scalars as `v3` |
| `active_lingering_effects` | `112` | `[8, 8]` | `64` | Same 8 lingering blanket/trigger rows as `v3` |
| `queued_effects` | `176` | `[8, 8]` | `64` | **New:** up to 8 queued triggers in `Game.effect_queue` (`present`, `source_card_id`, `host_top_card_id`, `controller_rel`, `is_optional`, `is_turn_player`, `timing_bucket_norm`, `queue_pos_norm`) |
| `permanent_slots` | `240` | `[2, 15, 100]` | `3000` | `v3` header (`0..56`) + 8 armed-trigger/host-link flags (`56..64`: `is_pending_source_host`, `has_queued_effect`, `opt_when_attacking_ready`, `opt_reactive_ready`, `opt_cost_reduction_ready`, `opt_end_or_start_ready`, `tamer_fuel_armed`, `has_hand_evo_followup`) + 12 sources × 3 (`64..100`) |
| `own_hand` | `3240` | `[30, 16]` | `480` | `v3` hand (`0..12`) + `effective_min_evo_cost`, `evo_discount_delta`, `has_next_level_in_hand`, `can_chain_evo_this_turn` (`12..16`) |
| `known_zone_cards` | `3720` | `[120, 4]` | `480` | Same 120 trash / face-up security / revealed rows as `v3` |
| `pending_choice_features` | `4200` | `[32, 60]` | `1920` | `v3` pending (`0..56`) + `is_accept_or_commit`, `is_decline`, `source_host_owner`, `source_host_top_card_id` (`56..60`) |
| `own_original_decklist` | `6120` | `[55, 6]` | `330` | Same 55 fair-info decklist rows as `v3` |

When `EntityAttentionTrunk` loads `standard_v4`, it automatically enables `SharedCardEncoder` `card_feature_version = 2` (`128`-dim static card features with granular timing/effect-clause tags, 48 curated meta/archetype traits, and 13 hashed-trait buckets covering all 367+ traits for Architect zero-shot generalization), while preserving `card_feature_version = 1` (`32`-dim) for all existing `standard_v3` checkpoints.
