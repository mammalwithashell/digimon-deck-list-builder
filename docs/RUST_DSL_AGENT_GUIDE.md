# Rust DSL Agent Implementation Guide

**Audience:** AI agents and humans implementing Digimon card effects through the Rust YAML DSL in `code/digimon-engine/cards/`.

This guide is the practical authoring companion to:

- [`RUST_ENGINE_API.md`](RUST_ENGINE_API.md) for the hand-written Rust `EffectContext` API.
- [`RUST_DSL_TEST_API.md`](RUST_DSL_TEST_API.md) for Rust tests around DSL-authored cards.
- [`RUST_ENGINE_GAPS.md`](RUST_ENGINE_GAPS.md), [`qa/dsl-vocab-gaps.md`](../qa/dsl-vocab-gaps.md), and [`qa/archetype-qa/engine-gaps.md`](../qa/archetype-qa/engine-gaps.md) for reusable blockers found by archetype audits.
- [`docs/superpowers/specs/2026-04-29-archetype-engine-dsl-gap-roadmap-design.md`](superpowers/specs/2026-04-29-archetype-engine-dsl-gap-roadmap-design.md) for the capability-first roadmap.

**Reference completeness is generated, not hand-maintained.** The exhaustive, always-current index of every step verb, predicate, timing, and declarative kind lives in the **[DSL Vocabulary Reference](#dsl-vocabulary-reference-generated)** at the end of this file — generated directly from the `digimon-dsl` enums by [`code/tools/dsl-doc-export/`](../code/tools/dsl-doc-export/) and kept in sync by a CI drift gate (`.github/workflows/dsl-vocab-doc-drift.yml`, the rule-27 codegen pattern). The hand-written sections below (§1–§10) are the *curated* layer: workflow, idioms, nuance, and red flags that judgment requires and the enums can't encode. When the narrative and the generated reference ever disagree, the generated reference is authoritative for *what exists*; the narrative is authoritative for *how and why*. See [`RUST_ENGINE_API.md`](RUST_ENGINE_API.md) §0 "Tracks A–K Substrate Quick Reference" for the engine-side substrate index and [`RUST_ENGINE_GAPS.md`](RUST_ENGINE_GAPS.md) for the live gap state.

The DSL exists so card behavior can be authored declaratively while preserving the no-approximations rule: every legal player choice must be surfaced through engine actions or `PendingSelection`. Do not use YAML stubs, hidden auto-picks, broad `raw_rust` bypasses, or UI-only decisions to claim a card is ready.

## 1. Agent Workflow

Before authoring a card:

1. Read the official source observation and reviewed corrections, then inspect the actual card image. Use generated `data/cards.json` only as a compatibility cross-check.
2. Check the official rule manual/glossary and the verified derivations in `docs/digimon-rules/` for keyword and timing rules.
3. Search existing YAML in `code/digimon-engine/cards/` and examples in `code/digimon-engine/cards/_examples/`.
4. Search the gap trackers for the capability, not just the card ID:
   - `rg "source selection|Delay|replacement|same-level|<card id>" docs/RUST_ENGINE_GAPS.md qa/dsl-vocab-gaps.md qa/archetype-qa`
5. Write or update a failing Rust behavioral test before changing card behavior.
6. Prefer a DSL primitive. Use hand-written Rust only when the reusable engine primitive exists but no DSL vocabulary can lower to it yet, and document that as a DSL gap.
7. Update the relevant gap tracker when a reusable blocker closes, narrows, or turns out to be card-local authoring.
8. After card YAML, DSL lowering, or shared engine edits, run `python scripts/verify --tier 2` as the default pre-commit ladder. Pass touched files with repeated `--path` when the diff is not yet applied. The script runs `impact_scope.py`, targeted side binaries, replay-golden verification, and invariant fuzz; if it reports `full_suite_required`, run or report the broader suite instead of inventing a narrower filter.

Do not expand `ACTION_SPACE_SIZE`, tensor layouts, PyO3 contracts, frontend constants, or RL wrappers as a side effect of card unlock work. If a new choice cannot fit the existing pending-selection machinery, stop and plan an action/tensor contract change.

## 2. Files and Pipeline

Production card specs live under:

```text
code/digimon-engine/cards/<set>/<CARD-ID>.yaml
```

The DSL crate lives under `code/digimon-dsl/`:

- `spec.rs`: top-level `CardSpec`.
- `clause.rs`: triggered clauses and declarative clauses.
- `step.rs`: one-key `process:` step verbs.
- `predicate.rs`: filters for cards, permanents, events, replacement context, and bindings.
- `formula.rs`: scalar formulas used by costs, DP predicates, auras, and capped selections.
- `compile.rs` and `compiled.rs`: YAML spec to compiled IR.

Runtime lowering into engine effects happens in `code/digimon-engine/src/dsl_cards/`. Tests should usually live under `code/digimon-engine/tests/cards_behavioral/<set>/<card_id>.rs`.

## 3. YAML Shape

Most card files follow this shape:

```yaml
card: BT24-031
name: Elecmon
kind: digimon
level: 4
color: [yellow]
cost: 4
dp: 4000
traits: [Beast, Olympos XII, Iliad, TS]

alt_paths:
  - kind: digivolve
    from: { level_eq: 3, trait_has: TS }
    cost: 2

effects:
  - when: on_play
    summary: "Reveal 3 and add matching cards"
    process:
      - reveal_top_deck: { of: you, count: 3, bind_as: revealed }
      - select_reveal_buckets:
          from: revealed
          no_duplicate_cards: true
          buckets:
            - bind_as: iliad_pick
              filter: { trait_has: Iliad }
              max: 1
            - bind_as: ts_pick
              filter: { trait_has: TS }
              max: 1
      - add_to_hand_from_reveal: { of: you, card: iliad_pick }
      - add_to_hand_from_reveal: { of: you, card: ts_pick }
      - place_remainder_on_deck: { of: you, position: bottom }
```

Key rules:

- `effects:` entries are either triggered clauses with `when:` or declarative clauses with `kind:`.
- `process:` is a list of one-key maps, such as `draw:`, `select_hand:`, `delete_permanent:`, or `effect_initiated_digivolve:`.
- Use `bind_as` for anything later steps must reference.
- Every step whose arguments include `optional` must explicitly write `optional: true` or `optional: false`, including each `reveal_search.buckets` entry. The loader rejects omission; clause-level optionality does not replace the step declaration. `optional: true` exposes PASS/decline where printed text says "may" or "up to".
- Source-direction `digivolve` alt paths with a level gate must declare colour intent in `from`: `color_is`, an `any_of` whose alternatives declare colours, or `any_color: true` for an intentionally colour-free circle. `any_color` is authoring metadata and adds no runtime constraint; the printed-cost guard still checks the printed circle.
- Clause scope (set on the triggered or declarative clause): `face_up` (default), `inherited` for inherited text, `both` for clauses that fire from both top-of-stack and inherited positions, `security` for face-up security cards (e.g. registered triggered effects on a revealed Option), `linked` for linked-card behavior — only when the lowering and tests prove it works for the card.

Other top-level fields used as needed: `form` and `attribute` (with `traits:` they make the card's trait line — form + attribute + type, general_rule.pdf 2-3-2-1 — which `trait_has` matches in DebugRunner as in production; `attribute` takes a list when a rule box adds one, e.g. `attribute: [Vaccine, Free]`), `ace_overflow` (negative integer, lowered to an on-leave-field hook), `identity` (X-Antibody aliases, see [`identity.rs`](../code/digimon-dsl/src/identity.rs)), `digixros_aliases`, `dual` (DUAL face metadata), `use_requirement` (Option color-satisfaction predicate), `alt_paths`. See [`spec.rs`](../code/digimon-dsl/src/spec.rs) for the complete schema; the generated JSON schema is in [`tools/dsl-schema-export/`](../code/tools/dsl-schema-export/).

## 4. Clause API

Both triggered and declarative clauses accept `text: "..."`: copy the printed
sentence verbatim, including any leading timing tags. This optional authoring
metadata records the printed span the clause implements; it has no runtime
semantics. The printed-text lint compares it with the official text sections.
It also reports `kind_mismatch`, `name_match_mismatch`, and
`trait_match_mismatch`. These checks require exactly one selection in the clause
and an eligible card-selection filter. Kind checks additionally require exactly
one card/cards noun phrase, excluding ambiguous conjunctions and references to
this/that card. Name/trait checks associate a filter token with exactly one
identical bracketed token in the printed span. Ambiguous or unsupported cases
are skipped, not guessed. `name_is` means an exact name, whereas "in its name"
requires `name_contains`; `trait_has` matches an exact trait ("with the [X]
trait"), whereas "[X] in its traits/type" requires `trait_contains`.
Keyword reminder choices are owned by the keyword implementation. The lint
also recognizes optional "by ..." payments (CR 4.3 §15-7-1), zero-floor zone
selections, zero-minimum reveal buckets and source selections, `optional_zero`,
and explicit Decline/Don't-use choice branches.
An optional "by ..." payment without a DSL decline path reports
`may_without_optional`, even if the printed text has no literal "may".
Choosing a `main_from_hand` or `main_on_field` action supplies the choice for
"by ..." payments; a separate "may" in the body still needs a DSL decline path.
Run `PYTHONPATH=code python -m tools.backfill_clause_text --output-dir <new-dir>
--write` to conservatively backfill unambiguous clauses; the tool verifies DSL
load/compile equivalence before writing and leaves ambiguous clauses untouched.

Use triggered clauses for effects that fire at a timing:

```yaml
- when: [on_play, when_digivolving]
  optional: true
  once_per_turn: true
  active_when: { your_turn: true }
  process:
    - gain_memory: 1
```

Timings authored in `when:` map 1:1 onto engine `EffectTiming`. The **complete, current list with usage and docs is in the generated [Timings table](#timings-when)**; the groupings below orient you to the common ones:

- Play / evolution / combat: `on_play`, `when_digivolving`, `when_attacking`, `on_attack`, `on_block`, `on_ally_attack`, `on_opponent_attack`, `end_of_attack`, `end_of_battle`, `on_attack_target_change`.
- Deletion / movement / state: `on_deletion`, `on_any_deletion`, `on_leave_field`, `on_enter_field_anyone`, `on_suspend`, `on_unsuspend`, `on_move`, `on_hatch`, `on_add_to_hand`.
- Digivolve observers: `on_digivolve`, `on_dna_digivolve`, `on_digixros`, `on_digivolution_card_trashed`, `on_any_digimon_played`, `on_ally_played`.
- Security observers: `on_security`, `on_security_check`, `on_check_face_up_security`, `on_lose_security`, `on_discard_security`, `on_opponent_security_removed`, `on_own_security_removed`, `on_place_security`, `on_added_to_security`, `on_option_placed`, `on_option_trashed`.
- Link (DigiLink / Appmon): `on_any_link`, `when_linked`, `when_card_linked_to_this`, `when_would_link_to_this` — use on a `scope: linked` effect; see the generated table for the exact lowering of each.
- Phases and activations: `main`, `start_of_your_turn`, `start_of_opponents_turn`, `start_of_your_main_phase`, `end_of_your_turn`, `end_of_opponents_turn`, `end_of_your_next_turn`, `end_of_opponents_next_turn`, `until_next_unsuspend`, `main_from_hand`, `main_on_field`, `main_from_trash`, `counter`, `before_pay_cost`, `before_pay_cost_observe`, `delayed`.

Use declarative clauses for persistent or registered behavior. The full set of `kind:` values is in the generated [Declarative kinds table](#declarative-kinds-kind) — including `link_condition` (a DigiLink gating clause alongside `link_requirement`). Common ones:

```yaml
# Static keyword grant.
- kind: grant_keyword
  keyword: Blocker

# Continuous aura. New in Track H: security_attack / security_attack_fn for live
# Security Attack ±N, and while_condition for install-once continuous gates
# (UntilCondition modifier — evicts on first false; does NOT re-arm).
- kind: aura
  target: { trait_has: Royal Knight }
  dp_modifier: 2000
  security_attack: 1
  while_condition:
    any_field_permanent:
      of: opponent
      kind: digimon
      is_unsuspended: false

# Cost reduction. Either flat `amount:` or a dynamic `amount_fn:` formula.
# `pay_cost:` carries an in-place cost ritual (e.g. trash N from hand).
- kind: cost_reduction
  reduction_timing: before_pay_cost
  when_playing_this: true
  condition: { security_count_lte: 3 }
  amount: 5

# Player- or target-level restriction. Use only when action-mask enforcement exists.
- kind: flood_gate
  modifier: CannotPlayDigimonByEffect
  target_player: opponent
  expiry: end_of_opponents_turn

# Static ACE overflow value (negative integer; lowered to on-leave-field hook).
- kind: ace_overflow
  value: -2

# Link Option requirement.
- kind: link_requirement
  cost: 1
  filter: { trait_has: Royal Knight }

# Registers an alt-path entry at a printed trigger (e.g. Burst, Assembly).
- kind: alt_path_registration
  trigger: on_attack
  registers: { ... }

# Declares which sources form this stack's digivolution partition
# (Decode / Partition mechanics — Track C/D).
- kind: partition
  sources:
    - trait_has: Olympos XII
  exclude_cause: [overclock]

# Escape hatch — references a hand-written Rust closure.
# File a DSL-vocab gap when you reach for this.
- kind: raw_rust
  fn: my_card_fallback
  triggers: [on_play]
```

### Replacement framework (Track B, PR #449)

`kind: replacement` is the canonical shape for would-leave / prevention effects. The body has structured fields beyond `process:`: `trigger:` (alias `timing:`), `cost:` (with `delay_self: true` for Delay self-disposition), `choose:` (player picks from hand), `outcome:` (currently `prevent`), and `then:` (typed sub-steps such as `digivolve_without_cost`).

```yaml
# Simple "prevent leaving the field" replacement.
- kind: replacement
  trigger: when_would_leave_battle_area
  optional: true
  once_per_turn: true
  active_when:
    all_of:
      - replacement_subject_is_mine: true
      - trait_has: TS
      - none_of:
          - replacement_cause: own_effect
  process:
    - trash_top_security_and_cancel_replacement: { of: you }

# Replacement that delays itself, picks an Imperialdramon-name card from hand,
# digivolves the subject onto it without cost, and prevents the deletion.
# (BT17-097 Clause B shape — see code/digimon-engine/cards/bt17/BT17-097.yaml.)
- kind: replacement
  trigger: when_would_leave_battle_area
  cost: { delay_self: true }
  choose:
    from: hand
    card_filter: { name_contains: "Imperialdramon" }
    min: 1
    max: 1
  outcome: prevent
  then:
    - digivolve_without_cost:
        target: replacement_subject   # the permanent that would leave
        card: chosen                  # the hand card bound by `choose:`
```

Replacement causes available in `active_when` predicates: `battle`, `own_effect`, `opponent_effect`, `security_check`, `cost`, `overclock` (see `ReplacementCauseSpec` in [`predicate.rs`](../code/digimon-dsl/src/predicate.rs)).

### Track I — Option Plug-In lifecycle

Track I (PRs #461 + #466, 2026-05-10) added the substrate for Option Plug-In lifecycle on the engine side: `EffectTiming::OnOptionTrashed`, `TriggerContext.option_last_field_state`, `OptionFieldState::{LinkedPlugIn, OrphanedPlugIn}`, and `Game::orphan_linked_plug_in` / `orphan_plug_in` / `relink_plug_in` helpers. See [`RUST_ENGINE_API.md`](RUST_ENGINE_API.md) §0 "Tracks A–K Substrate Quick Reference" for the engine surface.

`when: on_option_trashed` now lowers to `EffectTiming::OnOptionTrashed` (2026-05-23, `complete-rocks-archetype`) and can be used for ordinary battle-area Option trash observers. The remaining DSL gap in this area is Plug-In lifecycle construction: no DSL verb constructs an orphan/relink operation. If a card needs Plug-In orphan/relink behavior today, use a planned substrate change rather than stubbing the behavior or omitting the carrier-loss cascade.

## 5. Step API by Pattern

> **The complete, current step-verb list is the generated [Step verbs table](#step-verbs-process--extra_cost)**, grouped by family, with arg shape, usage count, a fixture card, and a `tag` flagging `unused`/`rare` vocabulary. This section is the *curated* layer: it teaches the recurring patterns and the per-verb nuance the table can't, foregrounds the verbs cards actually use, and is deliberately **not** exhaustive. Reach for a verb the table marks `unused` only with a reason — prefer the live idioms shown here.
>
> **Linking:** author with `link_cards` (`from`, `filter`, `to: self|own_digimon`, `count: { up_to|exactly: N }`, `cost: free`, optional `bind_as` to capture the linked card(s) for an `if { binding_present }` gate). The old single-card `link_card_to_self` verb was removed in `collapse-dsl-step-idioms` §4 — all its cards migrated to `link_cards`.

### Selection

Selections are the heart of agent-safe card scripting. They install a `PendingSelection`, expose legal action IDs, and bind the chosen object.

Use:

- Field permanents: `select_own_permanent`, `select_opponent_permanent`, `select_any_permanent`, `select_own_breeding_permanent`.
- Field permanent selectors support `selector:` filters such as `lowest_dp`, `highest_dp`, `lowest_play_cost`, and `highest_play_cost` to constrain the legal target set before the player chooses among ties.
- Zones: `select_hand`, `select_trash`, `select_security`, `select_union_zone`. A `select_union_zone` pick (hand ∪ trash ∪ material) records the **origin zone** of the chosen card in its `bind_as` binding, not just the card handle. Pair it with `play_union_bound_free: { binding: <name>, bind_as: <opt> }` to replay that card for free from its true zone (`play_from_hand_free` for hand, `play_from_trash` Free for trash, `play_from_materials` Free for material under the source permanent). If the `select_union_zone` is `optional`, declining still runs all mandatory tail steps.
- Reveal pools: `select_reveal`, `select_reveal_buckets`, `select_ordered_permutation`, `select_count_capped_multi`. Pair a reveal selection with `play_from_revealed_free: { of, card }` when printed text plays a chosen revealed card without paying its cost; the step consumes the reveal-pool card directly and does not fire add-to-hand observers.
- Stacks / sources: `select_own_sources`, `select_opponent_sources` (opponent-side mirror of `select_own_sources` — player-visible exact-N / up-to-N pick of digivolution-source cards across the **opponent's** battle-area stacks; same `min` / `max`, PASS-after-min, optional `filter:`, optional `target:` to restrict to one opponent permanent binding, stable cross-permanent refs, and `then:` tail; drives BT16-085's DNA branch "trash any 3 digivolution cards under your opponent's Digimon"), `select_material`, `digi_burst` (Burst-style material picks), `select_dna_pair`.
- Modal / cost shapes: `select_effect_choice` for printed modal choices, `select_opponent_dp_budget` for "delete Digimon up to DP X total". `dp_budget` accepts a literal or a formula such as `{ source_dp: {} }` for "this Digimon's DP"; `min_picks: 1` hides PASS until at least one target is selected.
- `as_selecting_player` to flip the selector to the opponent (e.g. "your opponent chooses").

Example modal branch:

```yaml
- select_effect_choice:
    labels: ["Delete", "Digivolve"]
    bind_as: mode
    prompt: "Choose 1 effect"
- if:
    condition: { equals: [mode, 0] }
    then:
      - select_opponent_permanent:
          bind_as: target
          filter: { kind: digimon }
          prompt: "Choose a Digimon to delete"
      - delete_permanent: { target: target }
```

### Zone Movement

Use these instead of mutating engine internals:

- Hand / deck / trash: `draw`, `trash_from_top`, `add_to_hand_from_deck`, `add_to_hand_from_trash`, `add_to_hand_from_security`, `trash_from_hand_by_index`, `shuffle_deck`, `return_all_trash_to_deck_bottom`, `return_trash_list_to_deck_bottom`, `move_trash_card_to_deck_top` (`{ of, card }` — move a single `select_trash`-bound card to the **top** of its owner's deck; `of` names whose trash currently holds it, the card always returns to its owner's deck; single-card deck-TOP analog of `return_trash_list_to_deck_bottom`; drives LM-030's Delay clause), `trash_opponent_hand_to_count`.
- Reveal: `reveal_top_deck`, `add_to_hand_from_reveal`, `return_to_deck_from_reveal`, `trash_from_reveal`, `place_remainder_on_deck`.
- Field: `play_from_hand`, `play_from_hand_free`, `play_from_revealed_free`, `play_from_trash`, `play_from_trash_free`, `play_union_bound_free` (play a `select_union_zone`-bound card for free from its true origin zone — see Selection note below), `play_from_security`, `play_from_materials`, `return_to_hand`, `return_to_deck`, `delete_permanent`, `delete_bound_permanents`, `schedule_delete_played_at_turn_end` (schedule a `bind_as` permanent for deletion at this turn's end — see Control flow below), `suspend`, `unsuspend`, `de_digivolve`, `hatch`, `play_token`, `bind_permanent_property` (capture a permanent's current property or a bound physical card's printed property into a literal for later predicates).
- Stack / source: `place_as_bottom_source`, `trash_top_source`, `trash_all_sources`, `select_own_sources`, `select_opponent_sources`, `trash_selected_sources`, `return_selected_sources_to_hand` (`{ source_refs }` — mirror of `trash_selected_sources` that returns each `select_own_sources`-bound digivolution-source card to its **owner's** hand instead of trash; fires no `OnDigivolutionCardTrashed` since it is a return; drives BT12-031's "By returning 1 [Imperialdramon: Dragon Mode] from this Digimon's digivolution cards to its owner's hand" alt-cost), `play_selected_sources_free`, `trash_top_n_digivolution_cards_of_each`.
- Security: `trash_top_security`, `trash_bottom_security`, `add_top_security_to_hand`, `may_add_top_security_to_hand`, `recover`, `place_on_security`, `add_this_option_to_hand`, `search_own_security_stack`, `mark_security_face_up`, `shuffle_security`, `security_place_stacked_card`, `security_place_top_stacked_card`, `bounce_self`. **`place_on_security` is the single source-polymorphic placement verb** (collapse §3): `source: { card: … } | { permanent: … } | self | self_option`, `position: top|bottom|choice`, `face_up`, plus — inside a `kind: replacement` body — a `disposition: cancel|handle|observed` (with `include_sources` for `observed`). A plain permanent placement also takes `to_owner: true` (place into the card owner's security, for an either-side target) and `bind_placed_as: <name>` (bound only on success — gate a "By placing X, Y" tail with `binding_present`; BT25-044). It folds in the former `place_self_at_security` / `place_self_option_at_security` / `place_permanent_on_security[_and_handle_replacement | _bottom_…_and_cancel_replacement | _observed]` verbs. The standalone non-placement replacement verb `trash_top_security_and_cancel_replacement` remains for replacement-flow card text — use it only inside a `kind: replacement` clause's `process:`.

`play_from_trash_free` accepts an optional `suppress_on_play: true` flag (default `false`). When set, the played Digimon's own `[On Play]` effects do **not** activate for that play event — for card text like "Any [On Play] effects on Digimon played with this effect don't activate." (BT5-106 Demonic Disaster). The suppression is scoped strictly to the just-played permanent and that single play: other permanents' On Play, and every other timing (`OnEnterFieldAnyone` / `OnAllyPlayed`), still fire normally. The flag is honored only by `play_from_trash_free`; setting it on `play_from_hand` / `play_from_trash` is a compile error.

Example search pattern:

```yaml
- reveal_top_deck: { of: you, count: 3, bind_as: revealed }
- select_reveal:
    of: you
    bind_as: pick
    filter: { trait_has: LIBERATOR }
    prompt: "Add 1 LIBERATOR card"
    optional: true
- add_to_hand_from_reveal: { of: you, card: pick }
- place_remainder_on_deck: { of: you, position: bottom }
```

The plain "reveal → add 1..N matching → bottom the rest" searcher above also has a
one-step shorthand — **`reveal_search { of, count, buckets: [{ filter, to: hand|trash|deck, max, optional }], remainder: top|bottom|choose }`** (collapse §2). It expands at runtime to exactly the reveal → bucketed-select → per-bucket move → place-remainder sequence (parks/resumes identically), so prefer it for ordinary searchers; drop to the longhand only when a later step needs the named bucket bindings.

The field/zone select verbs (`select_hand` / `select_trash` / `select_own_permanent` / `select_opponent_permanent` / …) also accept an inline **`then: [ … ]`** action-tail (collapse §1) that runs scoped to the pick — e.g. `select_trash: { …, then: [ { add_to_hand_from_trash: { card: <bind> } } ] }`. It is the data-driven equivalent of a separate following step (it is the cloneable VM's `ResumeFrame::RunTail`); reach for it when the follow-up is small and pick-scoped.

Example effect-initiated digivolve:

```yaml
- select_own_permanent:
    bind_as: base
    filter: { kind: digimon }
    prompt: "Choose a Digimon to digivolve"
    optional: true
- select_hand:
    of: you
    bind_as: evo
    filter: { trait_has: LIBERATOR }
    prompt: "Choose a card to digivolve into"
- effect_initiated_digivolve:
    target: base
    from:
      zone: hand
      of: you
      card: evo
    cost: { reduce: 3 }
```

### Modifiers, Auras, and Keywords

Use `grant_keyword` for printed static keywords:

```yaml
- kind: grant_keyword
  keyword: Raid
```

Use `add_dp_modifier`, `add_modifier`, `add_player_modifier`, and `grant_effect_immunity` inside a triggered effect:

```yaml
- add_dp_modifier:
    target: ally
    value: 3000
    expiry: end_of_turn
- grant_effect_immunity:
    target: self
    source_kind: digimon
    source_controller: opponent
    expiry: end_of_opponents_turn
```

Use `grant_narrow_opponent_effect_protection` for the narrow "can't have its DP reduced **by your opponent's effects** and isn't affected by ＜De-Digivolve＞ effects" protection bundle (BT16-055 Namakemon). It installs two genuinely opponent-effect-scoped modifiers: an `ImmuneFromDPMinus` with an opponent-only filter (only negative `ChangeDp` deltas from an opponent effect are suppressed — the controller's own DP-reduction still applies) and a `CannotBeDeDigivolved` via the passive-replacement route (`OpponentEffect` cause filter — own-side De-Digivolve still applies). Do NOT hand-roll this with `add_modifier`: a plain `add_modifier: { modifier: ImmuneFromDPMinus }` / `{ modifier: CannotBeDeDigivolved }` installs the *broad* unscoped variant and over-protects against the controller's own effects.

```yaml
- grant_narrow_opponent_effect_protection:
    target: ally
    expiry: end_of_opponents_turn
```

Use `grant_triggered_effect` (Track H, PR #467) to install a granted triggered ability on matching target permanents — DCGO `AddSkillClass.cs` analog. `target:` accepts either a predicate filter, which grants to every battle-area match, or a binding ref from a prior selection, which grants to exactly that selected permanent. The granted body fires on the carrier's matching `timing:` and carries an `expiry:`. Source attribution remains the grantor for "by [card]" checks; use `carrier` in the body for "this Digimon" reads. EX1-068 Ice Wall! is the broadcast fixture; EX10-034 is the selected-binding fixture.

Use `arm_digivolve_cost_reducer` for `[Main]` cost-reduction text that arms a future digivolve and has no field permanent to host it (an Option that resolves and trashes itself). It installs a **player-scoped**, turn-scoped ("For the turn") future-digivolve cost reducer; at the next qualifying digivolution the player is offered an accept/decline prompt, and on accept an optional `suspend_cost` prompts them to suspend 1 of their own Digimon — both surfaced through `pending_selection`. Fields: `amount` (required `i32` reduction), `single_fire` (default `false` — fire exactly once for "would next digivolve"), `target_color` (optional — gate to digivolutions whose top card includes this color; omit for any color), `suspend_cost` (default `false`). Drives BT3-103 Hidden Potential Discovered!:

```yaml
- arm_digivolve_cost_reducer:
    amount: 5
    single_fire: true
    target_color: green
    suspend_cost: true
```

Use `kind: aura` or `kind: flood_gate` only when the effect is continuous. Aura supports `dp_modifier` / `dp_modifier_fn`, the new `security_attack` / `security_attack_fn` (Track H §1), `grant_keyword`, named `modifier:` grants, and `while_condition:` for install-once UntilCondition gates. Mask-affecting keywords and restrictions must be enforced by the engine mask and decoder, not just represented in YAML.

Continuous "gains the [X] trait" text (DCGO `ChangeTraitsClass`) is an aura payload too: `grant_traits: ["Three Musketeers"]` on `kind: aura` installs a `ChangeTraits` overlay (`ModifierPayload::Traits { add, replace: false }`) on each matched permanent every declarative tick, so `trait_has` filters, alt-path trait gates and `has_trait_for_rules` see the added trait while `active_when` holds and printed traits are never removed (EX7-010 Deputymon "[Your Turn] This Digimon gains the [Three Musketeers] trait" — G-DSL-AURA-GRANT-TRAITS). It is not wired on the `while_condition` self-aura path.

### Combat

Use `battle:` for card text that says one Digimon battles another by effect. This is not an attack and must not trigger Piercing/security continuation.

```yaml
- battle:
    attacker: this
    defender: battle_target
```

Use `may_attack_now` for text that says a Digimon attacks or may attack. It preserves attack restrictions, optional decline, and normal combat windows.

`force_attack` (PR #450) is for cards that compel an attack without the may/optional shape. Both `may_attack_now` and `force_attack` route through the centralized attack flow so security checks, Piercing, Counter windows, and replacement hooks all fire as printed.

Other combat-flow process outcomes (use these only when card text says so — they are not freely composable):

- `redirect_attack_target` — re-route an in-flight attack to a different defender (e.g. Decoy / Defense Training).
- `cancel_attack` — abort the attack before damage / security.
- `open_counter_window` — explicit Counter timing window.
- `end_attack: true|false` — conclude the attack flow (`true` to skip remaining security checks).
- `refire_effect` (PR #463) — re-fire a queued cross-card effect when valid effects remain (BT24-102 Homeros pattern). The lower-level `EffectContext::refire_target_effect` is documented in [`RUST_ENGINE_API.md`](RUST_ENGINE_API.md).

### Replacement-flow outcomes

These step verbs are only legal inside a `kind: replacement` clause's `process:`:

- `cancel_replacement` — fully prevent the would-leave/zone-move.
- `handle_replacement` — accept the outcome (no-op terminator).
- `redirect_replacement` — redirect to an alternate subject (e.g. Decoy redirects deletion).
- `substitute_replacement` — substitute a different card for the subject (e.g. Fragment).

### Control flow

`if` (with `condition` / `then` / `else`), `for_each`, `per_selected`, `optional`, `schedule_delayed` (delayed sub-process), `schedule_delete_played_at_turn_end`, `place_self_as_delay_option` (resolve this Option onto field as a Delay), and `link_to_own_digimon` (Link Option attachment). See [`step.rs`](../code/digimon-dsl/src/step.rs) for argument shapes.

`schedule_delete_played_at_turn_end: { binding: <name> }` — for card text "At turn end, delete the Digimon this effect played." `binding` must name a `bind_as` from a preceding free-play step (`play_union_bound_free`, `play_from_hand_free`, `play_token`, …). The deletion is keyed to the played permanent's stable provenance identity, so it hits the right permanent even after battle-area indices shift, and is a silent no-op if that permanent already left the battle area (or the optional play was declined). Drained in `end_turn` after the `EndOfYourTurn` observers, as the controller's own effect. Canonical fixtures: EX11-022 Karakurumon, EX11-061 Mirai Kinosaki.

Optional `at` field selects the turn boundary:
- `at: your_turn` (default, matches the behaviour above — omit for EX11-022 / EX11-061 style).
- `at: opponents_turn` — deletion fires at the end of the **opponent's** turn instead (`rotate_turn_player` drain, after `EndOfOpponentsTurn` observers). Used for card text "At the end of your opponent's turn, delete that token." Canonical fixture: P-165 ShoeShoemon.

## 6. Predicate and Formula API

Predicates are AND-joined by default:

```yaml
filter:
  kind: digimon
  trait_has: Reptile
  dp_lte: 4000
```

Use compounds for alternatives:

```yaml
filter:
  any_of:
    - trait_has: Mineral
    - trait_has: Rock
```

The complete predicate list (145, with arg shapes, usage, and docs) is the generated [Predicates table](#predicates-filter--condition--active_when). The families below highlight the ones with non-obvious semantics worth reading before you reach for them:

- Identity: `kind`, `level_eq`, `level_eq_binding`, `level_lte`, `level_gte`, `color_is`, `color_only`, `color_matches_any_field_digimon`, `color_matches_binding`, `trait_has`, `form_is`, `attribute_is`, `name_is`, `name_contains`, `name_in`, `card_number_is`, `play_cost_lte`, `can_digivolve_from_source` (route onto the effect's SOURCE permanent), `can_digivolve_onto: <binding>` (route onto a BOUND permanent — the target a preceding `select_own_permanent { bind_as }` picked; DCGO `CanPlayCardTargetFrame(selectedPermanent.PermanentFrame, …)`; BT25-092).
- Permanent state: `dp_eq`, `dp_lte`, `dp_gte`, `is_suspended`, `is_unsuspended`, `materials_count_lte`, `materials_count_gte`, `stack_size_lte`, `stack_size_gte`, `has_keyword`, `has_inherited` (nested predicate), `of_permanent`, `has_digivolve_candidate: { of, zone: [hand|trash|reveal], filter, cost? }` (some matching card owned by `of` in the listed zones can digivolve onto THIS permanent; `cost` adds payment feasibility and omission preserves route-only behavior — DCGO's per-permanent `CanDigivolveDigimon` gate for "1 of your Digimon may digivolve into a card in the hand or trash"; pair with `can_digivolve_onto` on the result pick; BT25-092).

For an effect that pays an evolution cost, use
`can_digivolve_onto_with_cost: { target: source, cost: printed }` in its candidate
filter and activation condition. `target` may also name a selected permanent;
`cost` uses the same printed/free/reduce/fixed forms as the evolution step.
The predicate checks whether at least one legal route can be paid, including
legal optional cost reducers, without spending memory, cards, or once-per-turn
uses. The actual evolution still exposes its route and payment choices.
For "digivolve into [X] ... ignoring level" (`effect_initiated_digivolve {
ignore_level: true }`), add `ignore_level: true` to the leaf: it then searches
the level-waived routes (a printed circle of the target's colour at any level,
or a level-stripped alt-path; DCGO `IgnoreRequirement.Level`), never the
route-only `can_digivolve_onto`, which honours the level. The compile pass adds
`{ target, cost: <the step's cost>, ignore_level: true }` itself when the pick
authors no candidate leaf (EX13-071; G-DSL-CAN-DIGIVOLVE-ONTO-IGNORE-LEVEL).
Inside a `cost_reduction` it adds the route-only
`can_digivolve_onto_ignoring_level: <target>` instead (no payment check). A host
pick for such a digivolve takes `has_digivolve_candidate { ..., ignore_level:
true }`. An authored candidate leaf must agree with the digivolve's waiver: a
level-honouring leaf on an `ignore_level` pick, or a level-waiving leaf on a
normal pick, is a compile error.
Every PAID effect digivolve (any cost but `free` / a fixed `0`) gets the payment
checked on its card pick: the compile pass adds
`can_digivolve_onto_with_cost { target, cost: <the step's cost> }` (with the
step's `ignore_level`, or `ignore_requirements: true` for a fixed-cost
"ignoring digivolution requirements" digivolve, EX13-074 / P-092) unless the
pick authored a cost leaf, keeping any authored route-only leaf in conjunction.
A card whose cost can't be paid can't be digivolved (CR 4.3 1-3-11-1, 8-1-2-6),
so offering it is a dead choice. You do not need to author it; an authored
`ignore_requirements: true` leaf on a requirement-keeping digivolve is a
compile error. G-DSL-PAID-DIGIVOLVE-PICK-PAYMENT.
A host pick's `has_digivolve_candidate` and an activation gate that counts
route-only candidates onto the effect's own `source` stay ROUTE-ONLY: the compile
pass adds no `cost` to them. DCGO's host and gate probes check the route alone
(`CanPlayCardTargetFrame` honours `PayCost` only for an empty frame,
CardSource.cs:1150-1161; host probes pass `payCost: false`, e.g. LM_027.cs:42,
BT25_092.cs:109), and CR 4.3 1-3-2 lets a player choose a host whose candidate
can't be paid (1-3-11-1 forbids declaring the CARD, which the card pick checks).
A card that wants a payment-aware host pick authors `cost` on the leaf
(AD1-022, BT21-082, EX5-070); a host binding feeding digivolves with different
costs or waivers is a compile error (G-DSL-PAID-DIGIVOLVE-HOST-PICK-ROUTE-ONLY).
"Ignoring digivolution requirements" host picks take
`has_digivolve_candidate { ..., ignore_requirements: true }` (BT22-013: no route
is needed, only the prohibitions (`CannotDigivolve`, `CannotDigivolveDigimonByEffect`; BT8-059's
"players can't ignore digivolution requirements" is not modelled yet,
G-ENGINE-CANNOT-IGNORE-DIGIVOLUTION-REQUIREMENTS) and, with a `cost`, the
payment; exclusive with `ignore_level`;
G-DSL-HAS-DIGIVOLVE-CANDIDATE-IGNORE-REQUIREMENTS).
Use the same optional `cost` in `has_digivolve_candidate` to restrict a host
pick to hosts with a payable result. Its `reveal` zone scans the shared revealed
pool and checks each physical card's owner. Neither cost-aware predicate is
allowed inside a `cost_reduction` clause (including the `cost_assignment` alias):
its affordability probe evaluates reducers and could recursively invoke itself.
This restriction also applies to free or zero costs. Route-only probes remain
available in reducer conditions.
Keep the predicate's cost equal to the following evolution step's cost. The
older `can_digivolve_onto` remains a route check, so existing free effects do not
lose candidates merely because their printed cost is unaffordable. Cost
formulas read the effect's source and bindings, not the candidate host's source
context. Only declarative formulas are supported; raw-Rust callbacks do not
share the required read-only evaluation contract. This predicate cannot refer
to local bindings or result-dependent cost
formulas inside a post-payment plural replacement filter.
- Source-relative (resolves against `ctx.source_card` / `ctx.source_permanent`): `source_is_tamer`, `source_name_contains`, `source_permanent_trait_has`, `source_is_unsuspended` (PR #472 — checks the source permanent's suspension state from a triggered clause), `self_digivolution_contains_name`, `rules_text_contains` (string — case-insensitive substring match against the subject (or `source_permanent`) permanent's printed rules text: `effect_text + inherited_text + security_text` of its top card; in an inherited `active_when` gate the subject resolves to the carrier Digimon; card driver: BT16-055 Namakemon "[All Turns] While this Digimon has [Pulsemon] in its text, it gets +1000 DP"; PUPPETS-G025).
- Context / global: `your_turn`, `opponents_turn`, `all_turns`, `memory_lte`, `memory_gte`, `security_count_lte`, `security_count_gte`, `can_hatch`, `in_breeding`, `on_field`, `dna_origin`.
- Event payloads (PR #451 event-payload contract — only valid inside event-driven triggers): `event_target_kind`, `event_target_trait_has`, `event_target_owner`, `event_target_is_player`, `event_target_was_self`, `event_permanent_is_source`, `event_host_permanent_is_source`, `event_is_effect_initiated`, `event_card_trait_has`, `event_card_name_contains`, `event_card_color_only` (list — subset semantics: true when **every** color of the triggering event card is in the given set; pair with `event_card_color_count` to express exact multi-color constraints, e.g. "2-color black/yellow only"; PUPPETS-G023), `event_card_color_has` (list — intersection semantics: true when the triggering event card has **at least one** of the listed colors; sibling of `event_card_color_only` and **not** a faithful substitute for it; drives BT16-085's "when a blue or green Digimon digivolves" gate — a multi-color card including blue or green qualifies), `event_card_color_count` (integer — true when the triggering event card has exactly N distinct colors; PUPPETS-G023), `event_cause`, `attacker_trait_has`, `attack_target_change_reason`, `host_permanent_trait_has`, `trashed_source_trait_has`, `trashed_source_card_id_is`.
- Replacement payloads (Track B, only valid inside `kind: replacement` clauses): `replacement_cause`, `replacement_source_is_opponent`, `replacement_subject_is_mine`.
- Bindings: `not_in_binding`, `binding_owner`, `binding_exists`, `binding_present`, `binding_absent`, `equals`, `not_equals`.
- Effect-history rollups (used to gate follow-on clauses, e.g. "if you returned a card by this effect"): `effect_suspended_any_own_digimon`, `effect_suspended_any_opponent_digimon` (opponent-side sibling — true when a prior step of the current effect suspended one of the controller's **opponent's** Digimon; drives BT16-025 Paildramon's "If this effect didn't suspend, unsuspend this Digimon"), `effect_returned_any_card` (bare bool, alias `any_returned_card`), `returned_card_matching` (nested card-filter — filtered variant of `effect_returned_any_card`: true when ≥1 card returned by a preceding return / zone-move step in the same effect satisfies the inner predicate, evaluated as a `Card` subject against the per-effect `returned_to_deck` result log; distinct field name from the `any_returned_card` alias so the two never collide; drives BT17-077's "If this effect returned a white level 7 card, gain 3 memory"), `effect_deleted_any_own_digimon`, `effect_deleted_any_opponent_digimon`, `effect_played_any_digimon`, `effect_digivolved_any_digimon`, `effect_added_any_card_to_hand`.
- Aggregates / existentials: `level_matches_aggregate`, `count_lte`, `count_gte`, `any_permanent`, `any_field_permanent`, `no_permanent`, `all_permanents`, `has_alt_path`.

### Formula-valued thresholds (PR #470)

Numeric threshold predicates accept either a literal `i32` or a `{ formula: ... }` block. The fields that resolve through the `DpConstraint` parser are: `level_lte`, `level_gte`, `dp_eq`, `dp_lte`, `dp_gte`, `play_cost_lte`, `stack_size_lte`, `stack_size_gte`, `materials_count_lte`, `materials_count_gte`, `memory_lte`, `memory_gte`, `security_count_lte`, `security_count_gte`, `CountAggregate.n`. Both literal and formula forms parse:

```yaml
# Literal threshold.
filter: { dp_lte: 5000 }

# Formula threshold — "DP ≤ (7000 + 2000 per 10 cards in shared trash)".
filter:
  dp_lte:
    formula:
      base: 7000
      per:
        shared_trash_count: { bucket: 10 }
      delta: 2000
```

This is what makes selections like "delete opponent Digimon with DP ≤ (shared trash count × 1000)" expressible without hand-written Rust (BT15-096, BT21-102 are the canonical fixtures).

### Uniform comparator (preferred — unify-dsl-scalar-and-comparators §2)

The per-metric `_eq`/`_lte`/`_gte` flat keys above are the *legacy* surface. The canonical form is a single uniform comparator field per metric — `dp`, `level`, `play_cost`, `stack_size`, `materials_count`, `security_count`, `event_target_dp`, `event_target_level` — taking a `Comparator { op: eq | gte | lte, value: <FormulaSpec> }`, as one map or a list (a list is AND-joined, so it expresses a range):

```yaml
# single comparator
filter: { dp: { op: lte, value: 5000 } }

# range (gte AND lte)
filter: { dp: [{ op: gte, value: 3000 }, { op: lte, value: 8000 }] }

# eq is available for EVERY metric (the legacy surface lacked it on
# play_cost / stack_size / materials_count / security_count):
filter: { play_cost: { op: eq, value: 3 } }

# `value` is a FormulaSpec — literal or formula, same as the legacy form:
filter: { dp: { op: lte, value: { source_dp: {} } } }
```

The comparator value resolves **read-safely** at eval (no game mutation), so it is valid in action-mask and search contexts. The legacy flat keys (`dp_lte: N`, `level_eq: N`, …) still parse and lower to the **identical** compiled form, so existing cards need no change — but **don't set both** the canonical field and a legacy flat key for the same metric on one predicate: the canonical comparator overrides the matching legacy op at compile time (a lint to reject the ambiguity outright is planned). One exception: `level` / `event_target_level` `eq` is literal-only (the compiled slot is a `u8`); a formula `eq` on those is a compile error (`lte`/`gte` stay formula-capable).

### Formula vocabulary

`FormulaSpec` (in [`formula.rs`](../code/digimon-dsl/src/formula.rs)) supports:

- `Literal` — bare `i32`.
- `BasePerDelta` — `{ base, per, bucket?, delta }`.
- `binding_dp: <name>` / `binding_play_cost: <name>` — read DP / printed cost from a bound permanent or card.
- `source_stack_dp_sum: { target, filter? }` — sum DP across a permanent's digivolution stack.
- Compound forms: `floor_div: [a, b]`, `max: [a, b, …]`, `min: [a, b, …]`, `raw_rust: "<fn_name>"`.
- `aggregate:` — either bare `AggregateSelector` (lowest_dp / highest_dp / lowest_level / highest_level) or `{ selector, scope: <PlayerRef> }` for cross-player scoping.

`PerSelector` variants used inside `BasePerDelta.per`: `material_count`, `stack_size`, `ally_count`, `suspended_count: { of }`, `digivolution_color_count`, `same_level_pairs_in_sources`, `shared_trash_count: { bucket? }`, `card_count_in_zone: { zone, of, filter? }`, `distinct_colors_count: { zone, of, filter? }`.

Examples:

```yaml
amount_fn:
  base: 0
  per:
    card_count_in_zone:
      zone: battle_area
      of: opponent
      filter: { kind: digimon }
  delta: -1
```

```yaml
amount_fn:
  source_stack_dp_sum:
    target: self
    filter: { trait_has: Iliad }
```

```yaml
amount_fn:
  floor_div:
    - { base: 0, per: ally_count, delta: 1 }
    - 2
```

When a predicate or formula parses but does not have proven runtime enforcement, keep the card test ignored or marked partial and file a gap. A parsed YAML field is not proof of faithful behavior.

## 7. Common Archetype Patterns

These patterns recur across the archetype DSL gap files and should guide implementation choices.

### Reveal and Search

Used by Medusamon, TS Olympos, Red Hybrid, DNA Omnimon, Rocks, and generic rookies.

Preferred shape:

- `reveal_top_deck`
- `select_reveal` or `select_reveal_buckets`
- `add_to_hand_from_reveal`
- `place_remainder_on_deck`

Use `select_reveal_buckets` when one reveal pool feeds multiple printed categories and the same revealed card cannot satisfy both categories.

### Source Stack Costs and Rocks-Style Source Selection

Used heavily by Rocks and by Decode/Partition-like mechanics.

Preferred shape:

- `select_own_sources` for cross-permanent source picks.
- `select_material` for a single known stack.
- `trash_selected_sources`, `play_selected_sources_free`, or `place_as_bottom_source` for the selected refs.
- Event predicates such as `trashed_source_trait_has` and `host_permanent_trait_has` for observers.

Never scan trash after the fact to infer which source was trashed. The event payload must carry the exact source and host.

### Event Observers

Used by Medusamon security-removed effects, Rocks source-trash observers, Royal Knights breeding/option observers, Puppets event-gated Delay, and hand-resident DNA Omnimon observers.

Preferred shape:

- Use the exact timing token: `on_opponent_security_removed`, `on_digivolve`, `on_move`, `on_digivolution_card_trashed`, `on_option_placed`, `on_any_deletion`.
- Gate with event predicates, not board-state guesses.
- Bind `target: event_target` only when tests prove the lowering maps to the event subject instead of the observer.

### Replacement and Prevention

Used by TS Olympos, Puppets, BG Imperial, DNA Omnimon, Armor Purge, Fragment, Scapegoat, Decode, and Partition.

Preferred shape:

- `kind: replacement`
- `active_when` over replacement subject, source, and cause.
- Cost selections inside `process` or cost-specific bodies.
- `cancel_replacement`, `redirect_replacement`, `substitute_replacement`, or a specialized canceling step.

Do not implement prevention by undoing a zone move after it happened.

### Options, Delay, Plug-In, Link, and Training

Used by Scrambles, Memory Boosts, Training cards, Royal Knights options, Puppets event-gated Delay, Link/Plug-In cards, and security self-disposition.

Preferred shape:

- `kind: delay` for Delay effects with explicit `trigger` and `process`.
  - Standard printed `<Delay>` ("By trashing this card after the placing turn,
    activate the effect below") uses **`trigger: delayed`** — a player-visible
    `[Main]`-phase activation action. The Option parks on the battle area and
    its controller chooses, on any later main phase, to trash it (the
    activation cost) to run the body. It never auto-fires; the choice surfaces
    through the `FIELD_EFFECT` action range, and the placing turn is gated out
    (RULES_CONTEXT 16-16). Standard Memory Boost / Training / Scramble Options
    take this trigger.
  - `trigger: start_of_your_turn` / `end_of_your_turn` and event triggers
    (`on_suspend`, …) remain engine-scheduled auto-fire Delay timings used by
    start/end-of-turn and event-gated Delay bodies.
- `place_self_as_delay_option` when the main effect places the resolving Option.
- `add_this_option_to_hand` when a security Option moves itself to hand.
- `kind: flood_gate` for color/use-requirement bypasses only when action-mask enforcement exists.

If the card needs linked-card scope, re-linking, or Plug-In-specific state and the lowering is not proven, mark it as a DSL or engine gap.

### Effect Digivolve, DNA, and Alt Paths

Used by DNA Omnimon, BG Imperial, Royal Knights, Chaos Control, Red Hybrid, and Training/Scramble cards.

Preferred shape:

- `alt_paths` for printed alternate digivolution, DNA, DigiXros, Assembly, Burst, or activated digivolve entry paths.
- `effect_initiated_digivolve` for card effects that choose a base and an evolution card.
- `effect_initiated_dna_digivolve` only where tests prove the material sources match the printed card.
- `select_dna_pair` for player-visible material choices.

Do not fake an effect digivolve with raw stack mutation. Battle-area evolution
uses the standard digivolve events and When Digivolving queue. Breeding evolution
draws its bonus card but does not activate ordinary digivolution effects.

For a hand-partner DNA effect, keep the result, field material and hand material
as three player-visible selections. Each filter can use `dna_hand_candidate`
to admit only complete legal, payable triples. Use `role: result` on the first
hand selection, `role: field` with the prior `result` binding on the field
selection, and `role: partner` with both `result` and `field` bindings on the
final hand selection. `field_filter` and `partner_filter` restrict the other
materials; repeat the same restrictions across stages. Physical result and
partner must be distinct cards in the controller's hand.

```yaml
# Within the final select_hand filter, after binding result and field:
dna_hand_candidate:
  role: partner
  result: dna_result
  field: dna_field_material
  field_filter: { kind: digimon, level_eq: 6 }
  cost: printed
```

The consuming `effect_initiated_dna_digivolve_hand_partner` must use the same
`cost` and `ignore_requirements` policy. Printed cost remains tied to the chosen
recipe; distinct legal material orders stay explicit even when their costs
match. Cost-aware predicates cannot occur inside cost-reduction clauses and
cannot use raw-Rust cost formulas. Their payment checks operate on clones.

**Activation gate on an alt-path (Phase 1, 2026-05-15).** When a printed alt-path is conditional on game state beyond the source filter and extra-cost ritual — e.g. "[Hand] [Main] **If you have [Owen Dreadnought]**, by placing 1 [Dimetromon] …, [Elizamon] digivolves into this card" — use `condition:` on the alt-path. It evaluates after the source filter and before the extra-cost flow, with the source permanent as `PredicateSubject`. Currently consumed by the Digivolve route only (not yet by DigiXros / BurstDigivolve / Assembly / AppFusion — file a gap entry if you need them).

```yaml
alt_paths:
  - kind: activated_digivolve
    condition:
      any_permanent:
        of: you
        zone: [battle_area]
        kind: tamer
        name_contains: "Owen Dreadnought"
    from: { name_contains: "Elizamon" }
    cost: 3
    ignore_requirements: true
    extra_cost:
      - select_trash:
          of: you
          bind_as: source
          filter: { name_contains: "Dimetromon" }
      - place_as_bottom_source:
          source: source
          target: { binding: activated_digivolve_target }
```

### Auras, Flood Gates, and Keywords

Used by nearly every archetype.

Preferred shape:

- `kind: grant_keyword` for printed keywords.
- `kind: aura` for continuous DP, Security Attack, keyword, or modifier effects.
- `kind: flood_gate` for player or target restrictions.
- Formula fields for dynamic values.

Every legality-changing aura or keyword must be checked in masks and execution validation.

### Tokens and Card Data

Used by Puppets, Medusamon, and many archetypes that create named tokens.

Preferred shape:

- Tokens should be real card definitions with `CardData` and effects.
- `play_token` should reference a registered token name.
- Token On Deletion behavior belongs on the token card, not in every creator.

### Security Icons: Pink `{Security}` vs Blue `[Security]`

Printed cards carry two different security icons, and they are different mechanics.
The icon **colour** decides which one — not the word:

| Printed icon | What it means | Official DB text | DSL shape |
|---|---|---|---|
| **Pink `{Security}`** | Active while the card sits **face up** in the security stack (rule 15-14-5). Never active face down. | `{Security} [End of Opponent's Turn] Play this card …` inside the main effect box. Older printings spell it `[Security] [All Turns] …` (a timing bracket right after it) inside the effect box — ST20-15, ST21-15, EX8-068/069/071, BT19-100. (`[Security] [On Deletion] …` — an EVENT timing after it, BT26-075 — is a blue security effect sharing its body with that trigger, not pink.) | `scope: security` + the printed timing (`when: end_of_your_turn`, `end_of_opponents_turn`, …) for a triggered effect; `kind: aura, scope: security` for `[All Turns]` / `[Your Turn]` continuous effects. |
| **Blue `[Security]`** | The ordinary security effect: activates when the card is flipped during a security check. | Its own "Security Effect" section: `[Security] Play this card without paying the cost.` | `when: on_security` (on an Option, the existing `scope: inherited` idiom, e.g. BT25-096). |

Worked examples: BT26-082 Ravemon (pink turn-boundary play), BT24-094 / BT21-095
(pink auras), ST20-15 (older `[Security] [All Turns]` spelling), BT26-091 (blue).

Rules of thumb:

- **Don't gate pink effects on face-up yourself.** The engine does it: the triggered
  path (`enqueue_from_security_stack_card`) and the aura walk
  (`tick_declarative_effects`) both skip face-down security cards
  (G-ENGINE-SECURITY-ICON-REQUIRES-FACE-UP). Tests must stage the card face up
  (`game.players[p].face_up_security.insert(card_index)`); a face-down negative test
  is cheap and worth having.
- **Authoring a pink effect as `when: on_security` is the classic mistake** — it
  would then fire on a security *check* instead of while face up. The reverse
  (a blue effect as `scope: security`) makes it fire from a face-up stack card.
- "When effects trash this card from the security stack, …" has **no icon**; it is
  `scope: security` + `when: on_discard_security` and is exempt from the check below.
- DCGO agrees: security-resident scripts gate on `IsExistInSecurity(card)` whose
  default `isFlipped: false` means **face up**. (`IsExistInSecurity(card, false)` does
  NOT mean "either face" — BT24-094's comment once said so.)

**Enforced.** `digimon_dsl::security_icon_lint` cross-checks every spec against
`data/card_official.json`: `scope: security` needs a printed pink icon, a printed
pink icon needs a `scope: security` clause, and `when: on_security` needs a printed
blue icon. It runs in CI as `tests/dsl/security_icon_lint.rs`
(`cargo test -p digimon-engine --test dsl -- security_icon`) and locally via
`cargo run -p dsl-lint -- code/digimon-engine/cards --printed data/card_official.json`.

## 8. Gap Filing Rules

Use capability-centric language:

- Good: "Cross-permanent source selection with exact/up-to-N counts."
- Bad: "Implement EX10-032."

File the gap in the right place:

- `docs/RUST_ENGINE_GAPS.md`: engine cannot faithfully expose or execute the behavior.
- `qa/dsl-vocab-gaps.md`: engine primitive exists, but YAML cannot express or lower it.
- `qa/archetype-qa/engine-gaps.md`: legacy/Python-lane or cross-reference gap surfaced by QA.
- Per-archetype docs under `qa/archetype-qa/dsl/`: source documents and readiness notes.

Each gap should include:

- Printed effect text.
- Missing reusable primitive.
- Existing engine API it should lower to, if any.
- Suggested YAML shape.
- First card/archetype that surfaced it.
- Current status: open, partial, resolved, or covered by existing primitive.

## 9. Testing Checklist

For each DSL card implementation:

- Parser/compile coverage: YAML parses and compiles through the embedded pack.
- Structural assertions: clause count, timing, scope, optionality, OPT flags.
- Positive behavior: the printed effect changes the game state as expected.
- Negative behavior: conditions, filters, and absence of legal targets suppress prompts.
- Mask behavior: player-visible choices appear as pending selections and illegal choices are absent.
- Optionality: PASS/decline is legal when printed text says "may" or "up to".
- Expiry: modifiers clear at the printed timing.
- Event payload: observer effects use the actual event subject/card/source, not a board scan.
- Tracker hygiene: any remaining omitted clause is documented as a precise gap.

Use targeted commands while iterating:

```powershell
cargo test --manifest-path code\digimon-engine\Cargo.toml --test dsl -- <pattern> --nocapture
cargo test --manifest-path code\digimon-engine\Cargo.toml --test cards_behavioral -- <card_id_or_module> --nocapture
```

Run broader suites when shared DSL, action-mask, selection, or engine primitives change.

## 10. Red Flags

Stop and file or resolve a gap when you see:

- A `raw_rust` function that only hides a missing reusable DSL verb.
- A `process: []` placeholder on production YAML.
- A selection where the printed text gives the player a choice but YAML auto-picks.
- A predicate that parses but has no runtime test proving it filters the mask.
- A clause that mutates `ctx.game` internals instead of using `EffectContext` or DSL lowering.
- A card marked ready while some printed text is omitted because "it rarely matters."
- A change that would require new action IDs or tensor fields but does not update `ACTION_SPEC.md`, `TENSOR_SPEC.md`, PyO3 exports, RL wrappers, and frontend constants together.

Faithful DSL work is slower than stubbing, but it leaves the engine teachable. That matters for both human gameplay and RL agents.

## Hand costs, scoped protection, and optional search tails

A card that reduces its own digivolution cost while in hand uses
`kind: cost_reduction` with `when_digivolving_this: true`. This differs from
play-only `when_playing_this`; both flags cannot be set together. The engine
checks the incoming physical card, hand origin and cost kind, and retains
reduction prohibitions and real payment. Use `cost_target_permanent` to inspect
the actual evolution base, rather than a neighboring permanent or the incoming
card. For example, JetSilphymon's condition is:

```yaml
- kind: cost_reduction
  when_digivolving_this: true
  condition:
    cost_target_permanent:
      kind: digimon
      source_count: {filter: {kind: tamer}, at_least: 1}
  amount: 2
```

For temporary effect-cause protection, `add_modifier` accepts
`opponent_only: true`. It applies the existing OpponentEffect cause filter to
the protected permanent, including filter targets and continuous floating
modifiers. The default remains cause-agnostic. The compiler rejects the flag
for modifiers whose consult does not honor effect causes; do not use it for
DP changes or battle-only protection.

An optional `select_security` normally aborts its continuation on PASS.
`continue_on_decline: true` is an explicit opt-in for text such as Lobomon's
mandatory final shuffle. It requires `optional: true` and `cost: false` and is
rejected on other zone selectors. The accepted selection's `then` body is
skipped on decline/no candidates; following unconditional process steps run
once. The selection binding is cleared, including when a name was reused.
Keep add/recovery rewards in the accepted branch or gate them on actual results:

```yaml
- select_security:
    of: you
    optional: true
    continue_on_decline: true
    bind_as: chosen
    filter: {trait_has: Hybrid}
    prompt: Add 1 Hybrid card
    then:
      - add_to_hand_from_security: {of: you, card: chosen}
- shuffle_security: {of: you}
```

`select_zone_cards` supports `distinct_by` across one hand/trash union. Color
mode uses the existing injective printed-color matching; each multicolor card
represents one color. Name mode retains existing primary-name equality.
Required floors count unique encodable physical cards, and distinct picks with
a budget only offer prefixes with a feasible completion. Choices still belong
to the player; feasibility calculations never select the cards for them.

`security_place_top_stacked_card` (and `security_place_top_card`) accepts
`bind_success_as` for a literal 0/1 receipt after replacement resolution.
A cost-gated reward must check that receipt; an attempted move is insufficient.
Use `to_owner: true` when the text leaves destination player unspecified
(CR 3-1-3-8). A suspended Digimon may become a Tamer when its top leaves;
lexical permanent-identity pins preserve that carrier across pending choices
and field compaction without targeting a replacement in its former slot.
These additions use pack format 0.30.0; rebuild external compiled packs.
Pack format 0.31.0 extends `security_place_stacked_card` with the same
`bind_success_as` and `to_owner` opt-ins. Its receipt correlates the selected
physical card, verifies current membership in the carrier and reports actual
completed security movement. Cancellation, custom handling and redirection
outside security report zero. Reusing a result name overwrites its old value,
including invalid-source attempts. Rebuild external packs for the new fields.

`select_count_capped_multi` accepts the full u8 count bound (including formulas).
The historical ten-pick clamp/assertion was removed; each successive choice
still uses the existing zone action geometry. A count bound does not make
unaddressable source indices selectable.

Separate whole-effect "you may" from optional processing after activation.
BT17-020 and BT18-094 inherited clauses are reviewed Q1818 folded-may cases:
passing their first pick preserves OPT. BT18-088 instead uses
`optional: true` plus `outer_prompt: true` before its optional attack processing.
Declining activation preserves OPT; accepting it spends OPT even if the attack
is declined or impossible (CR 15-14-1-4, 16-16-3; Q3046). Do not hide this legal
no-op activation behind a clause-level `can_attack` condition. The shared target
enumerator prohibits nested declarations, while end-turn keyword activation
retains a separate potential-target query for deferred offers.

For a printed native Tamer evolution circle or named Tamer recipe, put
`kind: tamer` at the root of the `from` predicate, with any color alternatives
nested below it. The native-route guard reads this explicit root field. A
printed permission that treats a Tamer as a Digimon is different: use the
appropriate `source_treated_as` profile and `_from_hand` suffix when printed.
Preserve separate native/treated route choices even when their costs match.
Load real runtime CardData in representative tests, because treated routes
also depend on printed evolution-circle metadata.

For the BT27 ruling that the base digivolves **as a Tamer**, author the
explicitly priced route as:

```yaml
alt_paths:
  - kind: digivolve
    from: { kind: tamer, trait_has: "Kurata's Army" }
    source_treated_as: tamer
    cost: 2
```

This route stacks, draws, and fires `[When Digivolving]` / digivolution
triggers normally, while bypassing Digimon-only digivolution prohibitions and
Digimon-only digivolution cost discounts. It leaves legacy named Tamer and
treated-as-Digimon routes unchanged. To use it in an effect, select a
Tamer and a matching card from hand or trash with `has_digivolve_candidate` /
`can_digivolve_onto_with_cost`, then use `effect_initiated_digivolve` with the
bound target and card and the printed adjustment (`{ reduce: 2 }` or `free`).
Do not set `ignore_requirements: true`; the printed route must still match.

<!-- BEGIN GENERATED:dsl-vocab -->
<!-- vocab-structural-sha: 8fe7aabc54d483f444e5d18ed6cb4a57eb4b70652736f3dd64fcc55b8f70cc8b -->
<!-- DO NOT EDIT BY HAND. Generated by code/tools/dsl-doc-export/emit_markdown.py
     from the digimon-dsl enums. Regenerate with:
       cargo run -q -p dsl-schema-export | python code/tools/dsl-doc-export/emit_markdown.py
     CI gate: .github/workflows/dsl-vocab-doc-drift.yml (rule 27 pattern). -->

## DSL Vocabulary Reference (generated)

Complete, enum-derived index of every authoring primitive: **204 step verbs**, **270 predicates**, **68 timings**, **14 declarative kinds**. `uses` = card YAMLs referencing the key; `tag` flags `unused` (0 uses) or `rare` (1–2) vocabulary; `fixture` is a real card to open.

### Step verbs (`process:` / `extra_cost:`)

#### Combat — 10 (1 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `battle` | `BattleArgs` | 15 |  | `bt17/BT17-095.yaml` |  |
| `cancel_attack` | `EmptyArgs` | 2 | rare | `bt21/BT21-060.yaml` |  |
| `end_attack` | `bool` | 6 |  | `bt13/BT13-088.yaml` |  |
| `force_attack` | `ForceAttackArgs` | 30 |  | `bt12/BT12-107.yaml` |  |
| `may_attack_now` | `MayAttackNowArgs` | 77 |  | `ad1/AD1-004.yaml` |  |
| `open_counter_window` | `EmptyArgs` | 0 | unused | — |  |
| `redirect_attack_target` | `RedirectAttackTargetArgs` | 30 |  | `ad1/AD1-012.yaml` |  |
| `refire_card_effect` | `RefireCardEffectArgs` | 5 |  | `bt10/BT10-112.yaml` | Activate a timing-filtered effect printed on a CARD OBJECT (not a battle-area permanent's top card) — the foreign-card refire variant (BT15-102 Apocalymon: "activate 1 [On Play] effect on that card as an effect of this Digimon"). The `card` binding is a `CardHandle` (typically bound by `place_as_bottom_source.bind_placed_as`), and the card must currently be a digivolution source of this effect's carrier permanent. The chosen effect runs with the CARRIER as "this Digimon" (DCGO `EffectList_ForCard(timing, card)` — the foreign card's effect bodies are constructed against the carrier's card), one EffectChoice surfaces when the card has >1 eligible effect, and the pick is mandatory (DCGO `canNoSelect: () => false`). |
| `refire_effect` | `RefireEffectArgs` | 23 |  | `bt11/BT11-029.yaml` |  |
| `refund_opt` | `EmptyArgs` | 103 |  | `ad1/AD1-024.yaml` | Refund this clause's once-per-turn use (DCGO `ActivateClass.RemoveUse()` — "if nothing executed, the per-turn use is not consumed"). Place it under a final `if:` whose condition detects the nothing-executed case (typically `binding_absent` over every pick the body could make). Only meaningful inside a `once_per_turn`/`max_per_turn` triggered clause; a no-op elsewhere. G-OPT-REFUND-ON-DECLINE. |

#### Control flow — 8 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `activation_cost` | `ActivationCostArgs` | 144 |  | `ad1/AD1-019.yaml` |  |
| `for_each` | `ForEachStep` | 53 |  | `_examples/BT13-007.yaml` |  |
| `if` | `IfStep` | 906 |  | `_examples/BT17-015.yaml` |  |
| `optional` | `OptionalStep` | 1862 |  | `_examples/BT11-042.yaml` |  |
| `per_selected` | `PerSelectedStep` | 112 |  | `_examples/BT18-019.yaml` |  |
| `place_self_as_delay_option` | `EmptyArgs` | 105 |  | `bt10/BT10-097.yaml` |  |
| `schedule_delayed` | `ScheduleDelayedStep` | 10 |  | `bt1/BT1-021.yaml` |  |
| `schedule_delete_played_at_turn_end` | `ScheduleDeletePlayedAtTurnEndArgs` | 12 |  | `bt23/BT23-017.yaml` | PUPPETS-G003 — schedule the bound permanent for deletion at turn end. |

#### DigiXros — 5 (2 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `add_digixros_cost_delta` | `DigixrosCostDeltaArgs` | 0 | unused | — |  |
| `add_digixros_wildcard_to_pending_transaction` | `DigixrosWildcardArgs` | 0 | unused | — |  |
| `allow_digixros_material_zone` | `AllowDigixrosMaterialZoneArgs` | 9 |  | `_examples/BT12-112.yaml` |  |
| `preattach_digixros_material` | `PreattachDigixrosMaterialArgs` | 3 |  | `_examples/BT12-112.yaml` |  |
| `register_digixros_wildcard_for_turn` | `DigixrosWildcardArgs` | 1 | rare | `bt10/BT10-111.yaml` |  |

#### Effect digivolve / DNA — 5 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `effect_initiated_digivolve` | `EffectDigivolveArgs` | 257 |  | `_examples/BT17-015.yaml` |  |
| `effect_initiated_dna_digivolve` | `EffectDnaDigivolveArgs` | 17 |  | `ad1/AD1-009.yaml` |  |
| `effect_initiated_dna_digivolve_hand_partner` | `EffectDnaDigivolveHandPartnerArgs` | 2 | rare | `_examples/EX6-072.yaml` |  |
| `effect_initiated_dna_digivolve_trash_partner` | `EffectDnaDigivolveTrashPartnerArgs` | 3 |  | `bt18/BT18-015.yaml` | DNA digivolve where one material is a battle-area permanent (`target`) and the other is a card in the controller's TRASH (`trash_partner`); the merged permanent is topped with `from_hand` (the result card, from hand). BT18-015 / BT18-073 `[On Deletion]` shape. Lowers to `EffectContext::effect_initiated_dna_digivolve_trash_partner` (G-ENGINE-DNA-TRASH-MATERIAL). G-DSL-DNA-TRASH-PARTNER. |
| `may_dna_digivolve_now` | `MayDnaDigivolveNowArgs` | 23 |  | `bt12/BT12-021.yaml` | G-DSL-EOT-DNA-INLINE — surface the printed `[End of Your Turn] This Digimon and any of your other Digimon may DNA digivolve into a Digimon card in the hand` flow AS A PLAYER CHOICE AT TRIGGER FIRE, rather than registering an alt-path action for a later turn. Used by BT12-021, BT12-047, BT17-007, BT17-019, BT22-008, BT22-017. See the `CompiledStep::MayDnaDigivolveNow` docstring for the full contract. |

#### Field mutation — 11 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `bind_permanent_property` | `BindPermanentProperty` | 8 |  | `bt17/BT17-078.yaml` |  |
| `de_digivolve` | `DeDigivolveArgs` | 115 |  | `ad1/AD1-009.yaml` |  |
| `delete_bound_permanents` | `DeleteBoundPermanentsArgs` | 20 |  | `ad1/AD1-008.yaml` |  |
| `delete_permanent` | `TargetArg` | 375 |  | `_examples/BT17-015.yaml` |  |
| `hatch` | `PlayerArg` | 8 |  | `bt1/BT1-089.yaml` |  |
| `pay_breeding_deletion` | `TargetArg` | 2 | rare | `bt27/BT27-075.yaml` | Delete a selected breeding-area Digimon as a required payment. |
| `return_to_deck` | `ReturnPermanentArgs` | 68 |  | `_examples/BT12-112.yaml` |  |
| `return_to_hand` | `TargetArg` | 60 |  | `_examples/BT13-060.yaml` |  |
| `suspend` | `SuspendArgs` | 212 |  | `_examples/BT13-060.yaml` |  |
| `trash_breeding_permanent` | `TrashBreedingPermanentArgs` | 1 | rare | `bt13/BT13-112.yaml` |  |
| `unsuspend` | `TargetArg` | 174 |  | `ad1/AD1-006.yaml` |  |

#### Hand / Deck / Trash — 15 (2 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `add_to_hand_from_deck` | `HandleMoveArgs` | 0 | unused | — |  |
| `add_to_hand_from_trash` | `HandleMoveArgs` | 69 |  | `_examples/EX6-072.yaml` |  |
| `draw` | `DrawArgs` | 326 |  | `_examples/TST_DNA_TRIGGER.yaml` |  |
| `move_from_breeding` | `MoveFromBreedingArgs` | 4 |  | `bt1/BT1-089.yaml` | Move the specified player's eligible breeding-area Digimon to the battle area through the effect-initiated engine path. Pair with `select_own_breeding_permanent optional: true` when printed text says "you may move..." so the accept/decline choice stays visible. |
| `move_trash_card_to_deck_top` | `MoveTrashCardToDeckTopArgs` | 8 |  | `bt18/BT18-019.yaml` |  |
| `recover` | `DrawArgs` | 59 |  | `_examples/BT11-042.yaml` |  |
| `return_all_to_deck` | `ReturnAllToDeckArgs` | 3 |  | `bt20/BT20-045.yaml` |  |
| `return_all_to_hand` | `DeleteAllPermanentsArgs` | 3 |  | `bt24/BT24-091.yaml` |  |
| `return_all_trash_to_deck_bottom` | `PlayerArg` | 1 | rare | `bt17/BT17-077.yaml` |  |
| `return_trash_list_to_deck_bottom` | `ReturnTrashListToDeckBottomArgs` | 37 |  | `bt13/BT13-028.yaml` |  |
| `shuffle_deck` | `PlayerArg` | 0 | unused | — |  |
| `shuffle_hand` | `PlayerArg` | 2 | rare | `bt13/BT13-033.yaml` | Shuffle `of`'s hand, destroying every observer's knowledge of hand positions. Precedes a pick "without looking" from an opponent's hand so the chosen indices carry no information (DCGO `RandomUtility.ShuffledDeckCards(Enemy.HandCards)` before its face-down `SelectCardEffect`). Driver BT13-033. G-DSL-BLIND-OPP-HAND-PLACE (blind-pick half). |
| `trash_from_hand_by_index` | `IndexedMoveArgs` | 202 |  | `ad1/AD1-002.yaml` |  |
| `trash_from_top` | `TrashFromTopArgs` | 30 |  | `bt14/BT14-099.yaml` |  |
| `trash_opponent_hand_to_count` | `TrashOpponentHandToCountArgs` | 5 |  | `bt19/BT19-075.yaml` |  |

#### Link / AppFuse — 6 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `app_fuse` | `AppFuseArgs` | 5 |  | `bt21/BT21-084.yaml` | `app_fuse:` — effect-initiated App Fuse (see [`AppFuseArgs`]). |
| `link_cards` | `LinkCardsArgs` | 24 |  | `_examples/EX11-027.yaml` | Gap 2 — link 1..N chosen cards from a set of source zones onto a Digimon host, without paying a link cost. Drives BT25-060 Rebootmon / BT25-075 Vulcanusmon / BT25-089 Kazuki & Itsuki. The authoring verb over the engine's `link_chosen_card_into_host` primitive: per pick it presents a zone-choice prompt (when ≥2 source zones have candidates — DCGO ST22_12 parity), a single-zone card select, then (for `to: own_digimon`) a host select, then attaches the card and fires `OnLink`. |
| `link_to_own_digimon` | `LinkToOwnDigimonArgs` | 9 |  | `bt24/BT24-091.yaml` |  |
| `reduce_link_cost` | `ReduceLinkCostArgs` | 2 | rare | `bt25/BT25-004.yaml` | Gap 5 — reduce the cost of the link about to resolve in the active `WhenWouldLink` window by `amount`. Authoring verb over the engine's `reduce_pending_link_cost` primitive; the body of a host-side `when: when_would_link_to_this` reducer clause (BT25-004 / BT25-045). |
| `relink_self_to_own_digimon` | `RelinkSelfToOwnDigimonArgs` | 1 | rare | `_examples/EX11-027.yaml` | `relink_self_to_own_digimon:` — move the effect's own standing permanent to become a link card on a chosen OTHER own Digimon (EX11-027 "link this Digimon to 1 of your other Digimon"). Over `absorb_standing_digimon_as_link`. |
| `trash_link_card_of_own_digimon` | `TrashLinkCardOfOwnDigimonArgs` | 1 | rare | `bt25/BT25-073.yaml` | G-DSL-LINK-TRASH-AS-COST (BT25-073 Dragomon) — the ACTIVATION-cost sibling of the replacement-only `cost: { trash_own_link_card: true }`. Picks one of `of`'s Digimon that carries ≥1 link card (first selection), then one of ITS link cards (second selection), trashes it (firing `OnLinkedCardTrashed`), and runs the step's tail ONLY if the trash happened (no-approximations cost gate). When no own Digimon has a link card the cost is unpayable → the clause's remaining steps are skipped (`TailAlreadyRan`). DCGO `BT25_073.cs`: `SelectPermanentEffect` (`!HasNoLinkCards`) → `SelectCardEffect Root.LinkedCards` → `TrashLinkCardsAndProcessAccordingToResult` → `successProcess`. |

#### Memory — 3 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `gain_memory` | `FormulaSpec` | 363 |  | `_examples/BT11-042.yaml` |  |
| `lose_memory` | `FormulaSpec` | 42 |  | `bt1/BT1-021.yaml` |  |
| `set_memory` | `FormulaSpec` | 69 |  | `bt1/BT1-085.yaml` |  |

#### Modifier / Keyword — 12 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `add_dp_modifier` | `AddDpModifierArgs` | 283 |  | `ad1/AD1-015.yaml` |  |
| `add_modifier` | `AddModifierArgs` | 223 |  | `_examples/BT13-060.yaml` |  |
| `add_player_modifier` | `AddPlayerModifierArgs` | 16 |  | `bt1/BT1-113.yaml` |  |
| `arm_digivolve_cost_reducer` | `ArmDigivolveCostReducerArgs` | 4 |  | `bt1/BT1-109.yaml` | G-COST-REDUCE-ALLY-DIGIVOLVE — install a player-scoped one-shot future-digivolve cost reducer. Used by BT3-103 Hidden Potential Discovered!'s `[Main]` clause: "For the turn, when one of your green Digimon would next digivolve, by suspending 1 of your Digimon, reduce the digivolution cost by 5." The reducer fires at the next qualifying digivolution; if `suspend_cost` is set the player is prompted to suspend 1 of their own Digimon (a player-visible cost). |
| `grant_effect_immunity` | `GrantEffectImmunityArgs` | 37 |  | `ad1/AD1-009.yaml` |  |
| `grant_keyword` | `GrantKeywordArgs` | 232 |  | `_examples/BT11-042.yaml` |  |
| `grant_keyword_continuous` | `GrantKeywordContinuousArgs` | 4 |  | `bt13/BT13-112.yaml` | CONTINUOUS mass keyword grant — "all of your [TS] trait Digimon gain <Blocker> ... until your opponent's turn ends" (BT26-101 Cross Arts; DCGO `GainBlockerPlayerEffect`, a player effect re-evaluated over its permanent condition). Installs a source-independent floating descriptor re-applied to the live `targets` set every declarative tick, so a matching Digimon that enters during the window gains the keyword too — the keyword sibling of `add_modifier { continuous: true }`. G-DSL-CONTINUOUS-MASS-KEYWORD-GRANT. |
| `grant_keyword_to_all_played` | `GrantKeywordToAllPlayedArgs` | 1 | rare | `bt20/BT20-098.yaml` |  |
| `grant_narrow_opponent_effect_protection` | `GrantNarrowOpponentEffectProtectionArgs` | 5 |  | `bt11/BT11-069.yaml` | PUPPETS-G024 — install the narrow opponent-effect protection bundle (ImmuneFromDPMinus opponent-scoped + CannotBeDeDigivolved opponent-scoped). For text like BT16-055's "can't have its DP reduced by your opponent's effects and isn't affected by ＜De-Digivolve＞ effects". |
| `grant_stack_protection_from_opponent_effects` | `GrantNarrowOpponentEffectProtectionArgs` | 2 | rare | `bt26/BT26-029.yaml` | G-DSL-STACK-PROTECTION-FROM-OPPONENT-EFFECTS (BT26-029) — "your opponent's effects can't trash any of its stacked cards, or return them to hands or decks": opponent-scoped ImmuneFromStackTrashing + CannotBeDeDigivolved + CannotBeReturnedToHand + CannotBeReturnedToDeck. |
| `grant_stack_trash_immunity_from_opponent_effects` | `GrantNarrowOpponentEffectProtectionArgs` | 2 | rare | `bt26/BT26-085.yaml` | G-DSL-STACK-TRASH-IMMUNITY-FROM-OPPONENT-EFFECTS (BT26-085 Giant Slayer) — "your opponent's effects can't ... trash its stacked cards" ONLY (no return-to-hand/deck clause): opponent-scoped ImmuneFromStackTrashing + CannotBeDeDigivolved (de-digivolve trashes the top stacked cards — official Q&A). |
| `grant_triggered_effect` | `GrantTriggeredEffectArgs` | 36 |  | `bt1/BT1-104.yaml` | Track H §3 — install a granted triggered effect on each permanent matching `target`. The granted body fires on the carrier's matching `timing` (DCGO `AddSkillClass.cs` analog). EX1-068 Ice Wall! is the canonical fixture. |

#### Other — 26 (1 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `add_this_option_to_hand` | `EmptyArgs` | 65 |  | `_examples/EX6-072.yaml` |  |
| `bounce_self` | `EmptyArgs` | 0 | unused | — |  |
| `cancel_all_matching_leaves` | `CancelAllMatchingLeavesArgs` | 2 | rare | `ex10/EX10-055.yaml` |  |
| `delete_all_permanents` | `DeleteAllPermanentsArgs` | 29 |  | `bt1/BT1-084.yaml` | `delete_all_permanents: { over: <predicate> }` — delete EVERY battle-area permanent matching `over` SIMULTANEOUSLY through the engine's batched deletion flow (`Game::delete_permanents_batch`, rule 25) — the printed "Delete all ..." shape (DCGO `DestroyPermanentsClass` over a pre-scanned list). Unlike `for_each` + `delete_permanent`, the matches are scanned ONCE up front and leave the field as one batch, so `[On Deletion]` / "when another Digimon is deleted" observers see a single simultaneous deletion rather than a sequence. Effect-immune permanents (`can_affect_permanent`) are skipped. Driver BT6-105 Gewalt Schwärmer "[Main] Delete all Digimon with play costs of 7 or less." G-DSL-DELETE-ALL-PERMANENTS. |
| `delete_for_cost_reduction` | `DeleteForCostReductionArgs` | 4 |  | `bt13/BT13-103.yaml` | `delete_for_cost_reduction: { target: <binding> }` — delete AS A COST and reduce the in-flight cost by a fixed amount or the deleted permanent's printed play cost. `G-ENGINE-COST-REDUCTION-INTERACTIVE-DELETE-COST` (BT13-103). |
| `delete_one_per_opponent_color` | `DeleteOnePerOpponentColorArgs` | 1 | rare | `ex9/EX9-074.yaml` | G-DSL-DELETE-ONE-PER-DISTINCT-OPPONENT-COLOR — per-color mandatory pick + batch delete (EX9-074 Kimeramon Branch B). |
| `delete_permanents` | `DeletePermanentsArgs` | 8 |  | `bt15/BT15-081.yaml` | `delete_permanents: { targets: [<binding>, ...] }` — delete several SEPARATELY-bound single permanents SIMULTANEOUSLY through the batched deletion flow (`Game::delete_permanents_batch`, rule 25). For the printed "Delete 1 X, 1 Y, and 1 Z" shape, where each pick is its own selection but the deletion is one event (DCGO: picks accumulated into one list, then a single `DestroyPermanentsClass(list).Destroy()`). Unset bindings (an arm that self-skipped) are ignored; duplicates are deleted once; effect-immune permanents are skipped. Driver EX7-071 Hurricane Screw Shot. G-DSL-DELETE-PERMANENTS-BATCH. |
| `move_breeding_self_and_cancel_all_matching_leaves` | `CancelAllMatchingLeavesArgs` | 1 | rare | `bt18/BT18-086.yaml` |  |
| `move_self_option_under_permanent` | `MoveSelfOptionUnderPermanentArgs` | 2 | rare | `st23/ST23-15.yaml` | Relocate THIS effect's source Option (an in-battle-area field Option) face-down under a chosen own permanent — a new Option-lifecycle exit distinct from trashing. Fires neither `OnOptionTrashed` nor `OnDigivolutionCardTrashed`. Drives ST23-15 e-Pulse / ST24-15 DNA Charge "By placing this card from the battle area face down under any of your [BEATBREAK]/[DATA SQUAD] trait Tamers, …". G-MOVE-SELF-OPTION-UNDER-PERMANENT. |
| `place_deck_top_under` | `PlaceDeckTopUnderArgs` | 4 |  | `bt27/BT27-094.yaml` | Move the top cards of a deck together to the bottom of a permanent's stack. |
| `place_remainder_on_deck` | `PlaceRemainderArgs` | 196 |  | `_examples/EX11-027.yaml` |  |
| `place_self_under_permanent` | `PlaceSelfUnderPermanentArgs` | 7 |  | `bt20/BT20-099.yaml` | Place THIS effect's source Option as the bottom digivolution card of a chosen own permanent — the "[Main] … Then, place this card as the bottom digivolution card of 1 of your … Digimon" tail on P-180 / EX7-070 / EX7-071. Unlike `move_self_option_under_permanent` (which requires a live field-Option `source_permanent`), this composes with the standard Option [Main]-play path by claiming the in-flight `pending_option`, so the subsequent `dispose_option` finds nothing and the card is seated (FACE-UP by default) instead of trashed. Lowers to `EffectContext::place_self_under_permanent`. G-OPTION-PLACE-SELF-UNDER-PERMANENT-DSL. |
| `raw_rust` | `RawRustStep` | 2 | rare | `_examples/AD1-025.yaml` |  |
| `repeat_effect_choice` | `RepeatEffectChoiceArgs` | 6 |  | `bt2/BT2-041.yaml` |  |
| `return_hand_list_to_deck` | `ReturnTrashListToDeckBottomArgs` | 2 | rare | `bt13/BT13-033.yaml` | Move a card-list binding of HAND cards (e.g. from `select_count_capped_multi { zone: hand }`) out of `of`'s hand to the bottom (default) or top of each card's OWNER's deck. A return, not a trash: no `OnDiscardHand`. Each moved card is recorded in the `returned_to_deck` result log (`effect_returned_any_card`). Hand sibling of `return_trash_list_to_deck_bottom`. Driver BT13-033 ("returning them to the bottom of the deck so that 8 remain"). G-DSL-BLIND-OPP-HAND-PLACE (hand -> deck half). |
| `return_selected_materials_to_deck` | `ReturnSelectedMaterialsArgs` | 1 | rare | `ex6/EX6-073.yaml` |  |
| `return_self_from_trash_to_deck` | `ReturnSelfFromTrashArgs` | 2 | rare | `bt12/BT12-110.yaml` |  |
| `return_union_bound_to_deck` | `ReturnUnionBoundToDeckArgs` | 6 |  | `bt26/BT26-009.yaml` | G-DSL-RETURN-UNION-BOUND-TO-DECK (EX7-043 Tankmon "By returning 3 cards with the [Three Musketeers] trait from your hand or trash to the top of the deck"). Return a `select_union_zone`-bound card from its TRUE origin zone (hand, trash, or a carrier's digivolution sources) to the top or bottom of its OWNER's deck. A return, not a trash — fires no `OnDiscardHand` / `OnDigivolutionCardTrashed`. Sibling of `trash_union_bound` / `play_union_bound_free`. Each call moves ONE card, so a "return N" cost is authored as N sequential union picks, each immediately returned — the pick order IS the deck order (the last card returned to `top` ends up on top), so every ordering DCGO's "specify the order" prompt can reach is reachable here too. |
| `schedule_delete_all_played_at_turn_end` | `ScheduleDeleteAllPlayedArgs` | 1 | rare | `ex10/EX10-061.yaml` |  |
| `suspend_and_cancel_all_matching_leaves` | `SuspendAllPreventionArgs` | 6 |  | `bt20/BT20-027.yaml` | Pay one actual suspension, then prevent all matching members of this event. |
| `trash_field_option` | `TargetArg` | 1 | rare | `bt27/BT27-034.yaml` |  |
| `trash_hand_list` | `TrashHandListArgs` | 1 | rare | `ex12/EX12-033.yaml` |  |
| `trash_option_from_own_stacks` | `TrashOptionFromOwnStacksArgs` | 1 | rare | `bt25/BT25-085.yaml` | Trash-Option-from-{digivolution\|link}-cards ACTIVATION cost (BT25-085 BeelStarmon): pick one of `of`'s Digimon whose digivolution cards OR link cards carry ≥1 Option, then one such Option, and trash it — the correct observer fires per zone (`OnDigivolutionCardTrashed` for a digivolution source, `OnLinkedCardTrashed` for a link card). The tail runs only if a card was trashed. When no own Digimon has an Option in its digivolution/link cards the cost is unpayable → the clause's remaining steps are skipped (`TailAlreadyRan`). DCGO `BT25_085.cs`: `SelectPermanentEffect(PermanentWithTrashableCard)` → `SelectCardEffect Mode.Discard` over `permanent.DigivolutionOrLinkCards.Any(IsOption)`. The union-of-sources sibling of `TrashLinkCardOfOwnDigimon`. |
| `trash_selected_materials` | `TrashSelectedMaterialsArgs` | 3 |  | `bt9/BT9-012.yaml` | Trash each `select_materials`-bound card (a card-list binding) from `target`'s digivolution cards. Card-list sibling of `TrashSelectedSources` (which takes `select_own_sources` source refs); pairs with `select_materials` so per-pick constraints (`uniqueness`, `same_by`) apply. Each trash fires `OnDigivolutionCardTrashed` and honors `ImmuneFromStackTrashing`. G-ENGINE-SAME-LEVEL-SOURCE-PAIR- SELECTION (EX13-016 Omnimon "by trashing 2 same-level cards from its digivolution cards"). |
| `trash_top_n_digivolution_cards_of_each` | `TrashTopNDigivolutionCardsOfEachArgs` | 3 |  | `bt12/BT12-028.yaml` |  |
| `trash_union_bound` | `UnionBoundArgs` | 10 |  | `bt21/BT21-054.yaml` | Trash a `select_union_zone`-bound card from its true origin zone. Used for costs that can be paid by trashing a card from hand or from one of your Digimon's digivolution cards. |

#### Play / zone-in — 15 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `play_cards_free` | `PlayCardsFreeArgs` | 10 |  | `ad1/AD1-015.yaml` |  |
| `play_from_hand` | `PlayFromHandArgs` | 32 |  | `ad1/AD1-019.yaml` |  |
| `play_from_hand_free` | `PlayFromHandFreeArgs` | 177 |  | `bt10/BT10-018.yaml` |  |
| `play_from_materials` | `PlayFromMaterialsArgs` | 54 |  | `_examples/BT20-083.yaml` |  |
| `play_from_trash` | `PlayFromHandArgs` | 11 |  | `bt19/BT19-099.yaml` |  |
| `play_from_trash_free` | `PlayFromHandArgs` | 113 |  | `_examples/BT18-019.yaml` |  |
| `play_or_use_from_hand` | `PlayOrUseFromHandArgs` | 22 |  | `bt25/BT25-041.yaml` | Unified "play OR use 1 card from hand" — inspects the bound hand card's kind and routes Digimon/Tamer → play and Option → use (a DUAL card surfaces a "Play as Digimon / Use as Option" face choice). The card is bound by an upstream `select_hand` step. `G-PLAY-OR-USE-FROM-HAND`. |
| `play_self_from_hand` | `PlaySelfFromHandArgs` | 4 |  | `ex10/EX10-012.yaml` |  |
| `play_to_breeding_from_hand` | `PlayToBreedingFromHandArgs` | 4 |  | `bt20/BT20-015.yaml` |  |
| `play_to_breeding_from_trash` | `PlayToBreedingFromTrashArgs` | 5 |  | `bt18/BT18-101.yaml` | Play the selected TRASH Digimon into its owner's empty breeding area (no cost, no `[On Play]`; EX10-009 Creepymon's `[When Attacking]`). |
| `play_token` | `PlayTokenArgs` | 30 |  | `bt16/BT16-052.yaml` |  |
| `play_union_bound_free` | `PlayUnionBoundFreeArgs` | 90 |  | `ad1/AD1-002.yaml` | PUPPETS-G014 — play a `select_union_zone`-bound card for free from its true origin zone (hand, trash, or material), recovered from the binding. |
| `use_option_bound` | `UseOptionBoundArgs` | 17 |  | `bt17/BT17-035.yaml` | Use a `select_union_zone{hand,trash}`-bound Option from its true origin zone, applying `cost` to its printed use cost (omitted = free). Driver BT21-062 "use 1 [Ragnarok Cannon] from your hand or trash without paying the cost". `G-DSL-USE-OPTION-FROM-SOURCES`. |
| `use_option_from_hand` | `UseOptionFromHandArgs` | 12 |  | `bt19/BT19-040.yaml` |  |
| `use_option_from_trash` | `UseOptionFromTrashArgs` | 6 |  | `bt25/BT25-083.yaml` | Effect-driven Option USE from the controller's trash with a cost delta (Gap 2, `G-DSL-USE-OPTION-FROM-SOURCES`). Trash analogue of `use_option_from_hand`. |

#### Replacement-flow — 5 (3 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `cancel_replacement` | `EmptyArgs` | 71 |  | `ad1/AD1-023.yaml` |  |
| `handle_replacement` | `EmptyArgs` | 0 | unused | — |  |
| `redirect_replacement` | `RedirectReplacementArgs` | 0 | unused | — |  |
| `substitute_replacement` | `SubstituteReplacementArgs` | 2 | rare | `bt11/BT11-082.yaml` |  |
| `trash_breeding_self_and_cancel_replacement` | `EmptyArgs` | 0 | unused | — |  |

#### Reveal — 11 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `add_to_hand_from_reveal` | `HandleMoveArgs` | 204 |  | `_examples/EX11-027.yaml` |  |
| `choose_from_reveal` | `ChooseFromRevealArgs` | 12 |  | `bt11/BT11-089.yaml` | Phase 2 Track E (2026-05-17): pick one card from the current reveal pool and route it to a single typed destination. Ergonomic combo of `select_reveal` + `{add_to_hand_from_reveal,return_to_deck_from_reveal, place_as_bottom_source}`. Pair with `order_remainder` for the "reveal N, choose 1 to hand/source, place rest top-or-bottom in any order" pattern that recurs across Rocks searchers and general training effects. |
| `order_remainder` | `OrderRemainderArgs` | 13 |  | `bt11/BT11-089.yaml` | Phase 2 Track E (2026-05-17): place all remaining revealed cards onto the controller's deck. Unlike `place_remainder_on_deck`, the destination (top vs bottom) can itself be a player choice when the printed text reads "top or bottom" (P-167 et al). Always surfaces the `select_ordered_permutation` ordering selection per Working Rule §17. |
| `play_from_revealed_free` | `PlayFromRevealedFreeArgs` | 30 |  | `bt10/BT10-097.yaml` |  |
| `return_to_deck_from_reveal` | `ReturnToDeckArgs` | 4 |  | `_examples/BT18-019.yaml` |  |
| `reveal_search` | `RevealSearchArgs` | 21 |  | `bt1/BT1-048.yaml` | collapse-dsl-step-idioms §2 — the reveal-search idiom as one composite verb. Lowers to the existing sequence (reveal_top_deck → a single `select_reveal_buckets` over all buckets → per-bucket reveal-move → place_remainder_on_deck); each bucket is an RL-visible pick honoring its `optional`. Cross-bucket de-dup is always on (a revealed card lands in at most one bucket). See `RevealSearchArgs`. |
| `reveal_top_deck` | `RevealArgs` | 251 |  | `_examples/BT13-007.yaml` |  |
| `select_reveal` | `SelectZoneArgs` | 84 |  | `_examples/EX11-027.yaml` |  |
| `select_reveal_buckets` | `SelectRevealBucketsArgs` | 150 |  | `bt1/BT1-010.yaml` |  |
| `trash_from_reveal` | `HandleMoveArgs` | 37 |  | `bt10/BT10-061.yaml` |  |
| `use_option_from_revealed` | `UseOptionFromRevealedArgs` | 3 |  | `bt26/BT26-084.yaml` | Use an Option previously picked from the game-level reveal pool by a `select_reveal` step, applying `cost` to its printed use cost (omitted = free), preserving the full Option lifecycle. `card` names the reveal-pool binding. Driver EX7-048 "reveal top 6, use 1 [Three Musketeers] Option among them free"; the remaining revealed cards are handled by the enclosing reveal step. `G-DSL-USE-OPTION-FROM-SOURCES`. |

#### Security — 24 (1 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `add_bottom_security_to_hand` | `PlayerArg` | 15 |  | `bt21/BT21-095.yaml` |  |
| `add_to_hand_from_security` | `HandleMoveArgs` | 3 |  | `_examples/BT11-042.yaml` |  |
| `add_top_face_down_security_to_hand` | `PlayerArg` | 3 |  | `ex11/EX11-025.yaml` | "Add your top FACE-DOWN security card to the hand" (EX11-025 FunBeemon): the first face-down card from the top of the stack — face-up cards (CR 3-7-4, 15-14-5) are skipped, not taken. No-op when every security card is face up or the stack is empty. Distinct from `add_top_security_to_hand`, which takes the top card whatever its orientation. YAML: `add_top_face_down_security_to_hand: { of: you }`. G-DSL-ADD-TOP-FACE-DOWN-SECURITY-TO-HAND. |
| `add_top_security_to_hand` | `PlayerArg` | 29 |  | `ad1/AD1-023.yaml` |  |
| `flip_security_face_up` | `PlayerArg` | 6 |  | `bt20/BT20-055.yaml` |  |
| `flip_top_face_up_security_face_down` | `PlayerArg` | 1 | rare | `bt23/BT23-045.yaml` |  |
| `flip_top_face_up_security_face_down_and_cancel_replacement` | `PlayerArg` | 2 | rare | `bt23/BT23-043.yaml` |  |
| `mark_security_face_up` | `MarkSecurityArgs` | 0 | unused | — |  |
| `may_add_top_security_to_hand` | `MayAddTopSecurityArgs` | 5 |  | `bt15/BT15-034.yaml` |  |
| `place_on_security` | `PlaceOnSecurityArgs` | 77 |  | `_examples/BT18-102.yaml` |  |
| `play_from_security` | `PlayFromSecurityArgs` | 270 |  | `ad1/AD1-019.yaml` |  |
| `play_security_card` | `PlaySecurityCardArgs` | 6 |  | `bt13/BT13-012.yaml` | Play a specific bound card FROM the security stack without paying its cost. The `card` binding is a `CardHandle` (typically produced by a prior `select_security` step). G-PLAY-SELECTED-SECURITY-CARD. Used by BT13-012 ("you may play 1 red or yellow Tamer card among it without paying its cost"). |
| `return_selected_security_to_deck` | `ReturnToDeckArgs` | 1 | rare | `lm/LM-020.yaml` | Move a specific bound card FROM a player's security stack to that player's deck (top or bottom; Digi-Eggs route to the digitama deck). The `card` binding is a `CardHandle` (typically from a prior `select_security` step). G-DSL-RETURN-SELECTED-SECURITY-TO-DECK. Used by LM-020 Quantumon ("place 1 card among them on top of your opponent's deck"). YAML: `return_selected_security_to_deck: { of, card, position }`. |
| `return_top_security_to_deck` | `ReturnTopSecurityToDeckArgs` | 3 |  | `bt26/BT26-016.yaml` | Move the TOP card of a player's security stack to that player's deck (top or bottom). "By returning your top security card to the bottom of the deck" (BT26-016 Chronomon: Holy Mode). Fires the security-removed observers and, as an effect deck add, `on_add_to_deck`. No-op on an empty stack. YAML: `return_top_security_to_deck: { of, position }`. G-DSL-RETURN-TOP-SECURITY-TO-DECK. |
| `reveal_security` | `PlayerArg` | 1 | rare | `lm/LM-020.yaml` | Publicly reveal the complete security stack without moving or flipping its cards. |
| `search_own_security_stack` | `SearchOwnSecurityStackArgs` | 6 |  | `_examples/BT11-042.yaml` |  |
| `security_place_top_card` | `SecurityPlaceTopStackedCardArgs` | 2 | rare | `bt26/BT26-033.yaml` | G-DSL-SECURITY-PLACE-VISIBLE-TOP-CARD (BT26-033 Jupitermon) — place the carrier's VISIBLE top card ("this Digimon's top stacked card") into security, leaving the rest of its stack on the field (the next card becomes the top). No-op unless the carrier has ≥1 digivolution card. Distinct from `security_place_top_stacked_card`, which moves the card just BELOW the top (`card_sources[len - 2]`). |
| `select_security` | `SelectZoneArgs` | 8 |  | `bt19/BT19-053.yaml` |  |
| `shuffle_security` | `PlayerArg` | 7 |  | `_examples/BT11-042.yaml` |  |
| `trash_bottom_security` | `PlayerArg` | 6 |  | `ad1/AD1-017.yaml` |  |
| `trash_selected_security` | `HandleMoveArgs` | 3 |  | `bt24/BT24-018.yaml` | Trash a specific bound card FROM a player's security stack. The `card` binding is a `CardHandle` (typically produced by a prior `select_security` step). G-TRASH-SELECTED-SECURITY. Used by BT24-018 ("You may trash any 1 of your opponent's security cards"). |
| `trash_self_from_security_and_cancel_replacement` | `EmptyArgs` | 1 | rare | `st22/ST22-10.yaml` |  |
| `trash_top_security` | `TrashTopSecurityArgs` | 133 |  | `_examples/BT17-015.yaml` |  |
| `trash_top_security_and_cancel_replacement` | `TrashTopSecurityPreventionArgs` | 10 |  | `bt18/BT18-030.yaml` |  |

#### Selection — 18 (1 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `as_selecting_player` | `AsSelectingPlayerArgs` | 28 |  | `bt13/BT13-082.yaml` |  |
| `digi_burst` | `DigiBurstArgs` | 16 |  | `bt4/BT4-012.yaml` |  |
| `select_any_permanent` | `SelectFieldArgs` | 60 |  | `bt10/BT10-069.yaml` |  |
| `select_count_capped_multi` | `SelectCountCappedArgs` | 94 |  | `_examples/BT18-019.yaml` |  |
| `select_dna_pair` | `SelectDnaPairArgs` | 15 |  | `ad1/AD1-009.yaml` |  |
| `select_effect_choice` | `SelectEffectChoiceArgs` | 137 |  | `_examples/BT17-015.yaml` |  |
| `select_hand` | `SelectZoneArgs` | 672 |  | `_examples/BT17-015.yaml` |  |
| `select_material` | `SelectMaterialArgs` | 50 |  | `ad1/AD1-006.yaml` |  |
| `select_materials` | `SelectMaterialsArgs` | 15 |  | `_examples/BT20-083.yaml` |  |
| `select_opponent_dp_budget` | `SelectOpponentDpBudgetArgs` | 9 |  | `ad1/AD1-008.yaml` |  |
| `select_opponent_permanent` | `SelectFieldArgs` | 808 |  | `_examples/BT12-112.yaml` |  |
| `select_opponent_play_cost_budget` | `SelectOpponentPlayCostBudgetArgs` | 7 |  | `bt11/BT11-107.yaml` |  |
| `select_ordered_permutation` | `SelectPermutationArgs` | 0 | unused | — |  |
| `select_own_breeding_permanent` | `SelectOwnBreedingPermanentArgs` | 19 |  | `_examples/BT20-083.yaml` |  |
| `select_own_permanent` | `SelectFieldArgs` | 541 |  | `_examples/BT12-112.yaml` |  |
| `select_trash` | `SelectZoneArgs` | 263 |  | `_examples/BT18-019.yaml` |  |
| `select_union_zone` | `SelectUnionArgs` | 165 |  | `ad1/AD1-002.yaml` |  |
| `select_zone_cards` | `SelectZoneCardsArgs` | 33 |  | `ad1/AD1-007.yaml` |  |

#### Stack / Source — 23 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `pay_source_prefix` | `PaySourcePrefixArgs` | 1 | rare | `ex2/EX2-055.yaml` |  |
| `place_as_bottom_source` | `PlaceAsBottomSourceArgs` | 149 |  | `_examples/BT13-007.yaml` |  |
| `place_as_top_source` | `PlaceAsTopSourceArgs` | 9 |  | `ad1/AD1-007.yaml` | G-DSL-PLACE-AS-TOP-SOURCE (resolved 2026-07-05): place a card as `target`'s TOP digivolution source — inserted directly beneath the active top card (DCGO `Permanent.AddDigivolutionCardsTop`, which `Insert(1, …)`s into its top-first `cardSources`). The permanent's top card / identity is unchanged (placing a digivolution card never changes what the permanent IS). Sibling of `place_as_bottom_source` with the same args shape. Consumers: EX9-074 Kimeramon ("as this Digimon's top digivolution card"), BT13-088 Belphemon: Sleep Mode ("on top of this Digimon's digivolution cards"). |
| `place_cards_as_bottom_sources` | `PlaceCardsAsBottomSourcesArgs` | 23 |  | `ad1/AD1-007.yaml` |  |
| `place_cards_as_top_sources` | `PlaceCardsAsTopSourcesArgs` | 1 | rare | `ex12/EX12-018.yaml` | G-DSL-PLACE-CARDS-AS-TOP-SOURCES (2026-11-13): place every card of a card-list binding on `target` as its TOP digivolution cards in one placement, the list's FIRST card topmost (CR 4.3 3-1-3-3 / 3-1-3-4: placed at the same time, in the order the player chose; DCGO EX12_018.cs reverses its picks before `AddDigivolutionCardsTop`). Top sibling of `place_cards_as_bottom_sources`. Consumer: EX12-018 Siriusmon ("up to 2 ... from your hand or trash as this Digimon's top or bottom digivolution cards"). |
| `place_top_source_as_bottom` | `TargetArg` | 7 |  | `bt22/BT22-043.yaml` | Phase 2 Track F (2026-05-17): move `target`'s top stacked card (the digivolution source immediately beneath the active top card) to the bottom of its own stack. Closes G-DSL-PLACE-TOP-SOURCE-AS-BOTTOM (BT23-008 / BT23-018-shape "place top stacked card as bottom" costs). Per the no-approximations policy this is a deterministic source pick — the printed text identifies a singular top source, so no `select_material` choice is exposed. |
| `play_or_use_from_sources` | `PlayOrUseFromSourcesArgs` | 1 | rare | `ex12/EX12-077.yaml` | Unified source-origin play/use of a selected digivolution source. |
| `play_selected_sources_free` | `TrashSelectedSourcesArgs` | 7 |  | `bt10/BT10-066.yaml` |  |
| `return_all_sources_to_deck` | `ReturnAllSourcesToDeckArgs` | 1 | rare | `ex13/EX13-076.yaml` | Return ALL of a permanent's digivolution cards to the deck (EX13-076). See [`ReturnAllSourcesToDeckArgs`]. |
| `return_selected_sources_to_deck` | `ReturnSelectedSourcesToDeckArgs` | 6 |  | `bt11/BT11-062.yaml` | G-RETURN-SELECTED-SOURCE-TO-DECK-BOTTOM (2026-06-14) — deck-routing sibling of `ReturnSelectedSourcesToHand`. Return each `select_own_sources`-bound digivolution source card to its owner's deck (`position: top \| bottom`). Like the to-hand verb this is a return, NOT a trash, so it fires no `OnDigivolutionCardTrashed`. Closes BT13-075 Alphamon's would-leave self-protection cost (return 1 [X Antibody]/[Royal Knight] source to the BOTTOM OF YOUR DECK to prevent leaving). |
| `return_selected_sources_to_hand` | `TrashSelectedSourcesArgs` | 8 |  | `bt1/BT1-084.yaml` | G-DSL-COST-RETURN-SELF-DIGI-CARD-BY-NAME (2026-05-21) — return each `select_own_sources`-bound digivolution source card to its owner's hand. Mirrors `TrashSelectedSources` but routes the source `Card` to the owner's hand instead of trash; fires no `OnDigivolutionCardTrashed` (this is a return, not a trash). Closes BT12-031's Imperialdramon: Dragon Mode alt-cost. |
| `return_top_stacked_to_deck` | `ReturnTopStackedToDeckArgs` | 1 | rare | `bt26/BT26-060.yaml` |  |
| `security_place_stacked_card` | `SecurityPlaceStackedCardArgs` | 4 |  | `bt18/BT18-042.yaml` |  |
| `security_place_top_stacked_card` | `SecurityPlaceTopStackedCardArgs` | 7 |  | `bt20/BT20-055.yaml` |  |
| `select_opponent_sources` | `SelectOpponentSourcesArgs` | 29 |  | `bt16/BT16-085.yaml` |  |
| `select_own_sources` | `SelectOwnSourcesArgs` | 52 |  | `_examples/BT18-102.yaml` |  |
| `trash_all_sources` | `TargetArg` | 6 |  | `bt1/BT1-099.yaml` |  |
| `trash_bottom_sources` | `TrashBottomSourcesArgs` | 35 |  | `bd02/BD02-03.yaml` |  |
| `trash_selected_sources` | `TrashSelectedSourcesArgs` | 30 |  | `bt16/BT16-085.yaml` |  |
| `trash_selected_sources_as_cost` | `TrashSelectedSourcesCostArgs` | 24 |  | `bt27/BT27-034.yaml` | Explicit source-trash payment: full successful removal is required for the tail. |
| `trash_top_source` | `TargetArg` | 11 |  | `_examples/BT13-060.yaml` |  |
| `trash_top_stacked_sources` | `TrashTopStackedSourcesArgs` | 12 |  | `bt13/BT13-030.yaml` |  |
| `use_option_from_sources` | `UseOptionFromSourcesArgs` | 2 | rare | `st22/ST22-04.yaml` | Use an Option from a permanent's digivolution stack (a `select_own_sources` binding), applying `cost` to its printed use cost (omitted = free). `card` names the source-refs binding. Driver BT25-085 "use 1 [Three Musketeers]/[TS] Option from your hand or this Digimon's digivolution cards free" (the digivolution-cards origin — the engine `OptionSource::Source` fork resolves both `card_sources` and `linked_cards`). `G-DSL-USE-OPTION-FROM-SOURCES`. |

#### Under-Tamer source — 7 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `move_matching_sources_under_tamer` | `MoveMatchingSourcesUnderTamerArgs` | 1 | rare | `bt21/BT21-092.yaml` |  |
| `place_selected_card_under_tamer` | `PlaceSelectedCardUnderTamerArgs` | 35 |  | `bt10/BT10-072.yaml` |  |
| `place_selected_sources_under_tamer` | `PlaceSelectedSourcesUnderTamerArgs` | 1 | rare | `bt21/BT21-027.yaml` |  |
| `play_under_tamer_source` | `PlayUnderTamerSourceArgs` | 7 |  | `bt19/BT19-014.yaml` |  |
| `select_under_tamer_sources` | `SelectOwnSourcesArgs` | 13 |  | `bt10/BT10-093.yaml` |  |
| `trash_bottom_face_down_source_under_tamer` | `TrashBottomFaceDownSourceUnderTamerArgs` | 35 |  | `bt25/BT25-027.yaml` |  |
| `trash_bottom_face_down_sources_under_tamers` | `TrashBottomFaceDownSourcesUnderTamersArgs` | 18 |  | `bt25/BT25-035.yaml` | G-TRASH-N-BOTTOM-FACE-DOWN-UNDER-TAMER (2026-06-15) — the multi-count / multi-Tamer sibling of `TrashBottomFaceDownSourceUnderTamer`. Pays a `count`-total bottom-face-down trash cost distributed across the controller's Tamers: each card is one real `select_own_permanent` pick over your Tamers (a Tamer stays eligible while it has more face-down cards under it than picks; each pick takes its lowest face-down card, face-up cards below it stay) — so "2 from one Tamer" and "1 from each of two Tamers" are both reachable, every pick surfaced (no auto-resolve). After the last pick the chosen cards are trashed together as ONE event, so each "when effects trash cards from under ..." observer triggers once (§15-5-2). When fewer than `count` face-down sources exist across all Tamers the cost is unpayable and the clause's remaining steps are skipped (`TailAlreadyRan`). Drives BT25-035 Cougarmon's "by trashing 2 bottom face-down cards from under any of your Tamers" cost. |

### Predicates (`filter:` / `condition:` / `active_when:`)

#### Aggregate / existential — 17 (2 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `all_permanents` | `ExistentialPredicate?` | 0 | unused | — |  |
| `any_field_permanent` | `ExistentialPredicate?` | 101 |  | `bt12/BT12-029.yaml` |  |
| `any_permanent` | `ExistentialPredicate?` | 515 |  | `_examples/BT11-042.yaml` |  |
| `color_matches_any_field_digimon` | `PlayerRefSelector?` | 1 | rare | `p/P-206.yaml` |  |
| `count_gte` | `CountAggregate?` | 410 |  | `_examples/EX11-027.yaml` |  |
| `count_lte` | `CountAggregate?` | 100 |  | `bt1/BT1-046.yaml` |  |
| `digixros_count_gte` | `i32?` | 1 | rare | `bt10/BT10-066.yaml` | True iff this play/trigger used at least `N` DigiXros materials (BT10-066). |
| `distinct_named_count_gte` | `DistinctNamedCountPredicate?` | 2 | rare | `bt21/BT21-010.yaml` | True when the observer's battle-area permanents matching `filter` include at least `n` DISTINCT (synth-identity-aware) card names. A no-subject global predicate â€” does not inspect the candidate. Modeled on `distinct_tamer_colors_gte`, but keyed on distinct card names among a filtered permanent set rather than distinct Tamer colors. Driver: BT21-040 â€” "you have 3 or more [Hero] trait Tamers with different names". G-DSL-DISTINCT-NAMED-PERMANENT-COUNT. |
| `has_alt_path` | `str?` | 9 |  | `bt10/BT10-087.yaml` |  |
| `level_matches_aggregate` | `LevelAggregatePredicate?` | 35 |  | `ad1/AD1-012.yaml` |  |
| `link_card_count` | `SourceCountPredicate?` | 2 | rare | `bt25/BT25-085.yaml` | Permanent-subject predicate â€” the LINK-CARD sibling of `source_count`. True when the candidate carries at least `at_least` **link cards** (`Permanent.linked_cards`, the cards plugged in sideways via ï¼œLinkï¼ž) matching the nested `filter`. Drives BT25-085 BeelStarmon's activation gate "By trashing 1 Option card from any of your Digimon's digivolution cards OR LINK CARDS" (DCGO `permanent.DigivolutionOrLinkCards.Any(IsOption)` = `source_count` OR `link_card_count`). Breeding-area permanents carry no link cards, so the leaf is false there for `at_least â‰¥ 1`. G-DSL-LINK-CARD-COUNT-FILTERED. |
| `materials_count` | `MetricComparators?` | 0 | unused | — |  |
| `materials_count_gte` | `DpConstraint?` | 36 |  | `ad1/AD1-007.yaml` |  |
| `materials_count_lte` | `DpConstraint?` | 43 |  | `ad1/AD1-025.yaml` |  |
| `materials_count_matches_aggregate` | `MaterialCountAggregatePredicate?` | 3 |  | `bt24/BT24-030.yaml` |  |
| `no_permanent` | `ExistentialPredicate?` | 37 |  | `bt12/BT12-016.yaml` |  |
| `own_source_stack_color_count_gte` | `i32?` | 2 | rare | `ex12/EX12-076.yaml` | True when the effect CARRIER's NON-FLIPPED digivolution-source color set has at least N distinct colors. A no-subject, carrier-scoped global predicate â€” it does NOT inspect the candidate, it reads `ctx.source_permanent` and applies the SAME shared extraction as `color_matches_own_source_stack` (`non_flipped_source_colors`: sources beneath the top card, face-down/flipped excluded, deduplicated). The YAML-reachable numeric branch discriminant for EX9-074 Kimeramon: "If this Digimon has 6 or more colors in its digivolution cards, instead delete 1 of each of your opponent's Digimon with different colors" â€” `if: { condition: { own_source_stack_color_count_gte: 6 }, â€¦ }`. Mirrors DCGO `DigivolutionCards.Filter(!IsFlipped) .SelectMany(CardColors).Distinct().Count >= N`. G-DSL-OWN-SOURCE-STACK-COLOR-COUNT-THRESHOLD (driver EX9-074). |

#### Binding — 11 (1 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `binding_absent` | `str?` | 37 |  | `ad1/AD1-024.yaml` |  |
| `binding_card_kind` | `BindingCardKindPredicate?` | 7 |  | `bt26/BT26-084.yaml` | True when the card bound to `binding` has the given card category. Resolves the named card binding (e.g. from `reveal_top_deck { bind_as }`) and compares its printed kind. Used by LM-020 Quantumon to test whether the revealed opponent deck-top matches the declared category. |
| `binding_count_eq` | `BindingCountPredicate?` | 32 |  | `bt10/BT10-066.yaml` | True when the named list-typed binding (a `source_refs`, permanent-list or card-list binding produced by a multi-select / `select_own_sources` step) holds exactly `n` entries. Used by EX4-073 clause C's "if you trashed 3 cards" tail. A scalar / single binding counts as 1; a missing binding counts as 0. G-DSL-BINDING-COUNT-EQ. |
| `binding_exists` | `str?` | 16 |  | `ad1/AD1-024.yaml` |  |
| `binding_owner` | `BindingOwnerPredicate?` | 2 | rare | `ex7/EX7-010.yaml` |  |
| `binding_present` | `str?` | 491 |  | `ad1/AD1-001.yaml` |  |
| `cost_target` | `PredicateSpec?` | 36 |  | `bt11/BT11-036.yaml` | BeforePayCost target card predicate. When present, the inner predicate is evaluated against the card whose cost is currently being computed (`cost_target_card` on the effect read context), treated as a `Card` subject. Fails when no cost target is active (i.e., outside `BeforePayCost` cost-calc dispatch). Use the full card-shape vocabulary inside: `trait_has`, `color_is`, `name_contains`, `level_eq`/`_lte`/`_gte`, `kind`, etc. Example: a cost-reduction clause that fires only when the card being digivolved into has the [Free] trait: ```yaml active_when: your_turn: true cost_target: { trait_has: Free } ``` G-BEFORE-PAY-COST-DIGIVOLVE-TARGET (Phase 2 Track H closure). |
| `equals` | `[]?` | 153 |  | `_examples/BT17-015.yaml` |  |
| `is_source` | `bool?` | 96 |  | `ad1/AD1-003.yaml` | `is_source: true` â€” the subject permanent must BE the effect's source permanent (the mirror of `other: true`). Use it to filter a select down to "this Digimon" â€” e.g. DCGO's standalone "Will you unsuspend this card?" prompt becomes an optional `select_own_permanent` with `is_source: true`, exposing the Yes/No to the RL action space. |
| `not_equals` | `[]?` | 0 | unused | — |  |
| `not_in_binding` | `str?` | 15 |  | `bt15/BT15-101.yaml` |  |

#### Compound / structural — 7 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `all_of` | `[PredicateSpec]` | 1693 |  | `_examples/BT11-042.yaml` |  |
| `any_of` | `[PredicateSpec]` | 997 |  | `_examples/BT11-042.yaml` |  |
| `none_of` | `[PredicateSpec]` | 132 |  | `ad1/AD1-003.yaml` |  |
| `not` | `PredicateSpec?` | 110 |  | `ad1/AD1-017.yaml` |  |
| `other` | `bool?` | 69 |  | `ad1/AD1-012.yaml` |  |
| `owner` | `PlayerRef?` | 134 |  | `_examples/BT11-042.yaml` |  |
| `zone` | `[Zone]` | 1145 |  | `_examples/BT11-042.yaml` |  |

#### Context / global — 26 (4 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `all_turns` | `bool?` | 349 |  | `ad1/AD1-001.yaml` |  |
| `can_gain_memory` | `bool?` | 1 | rare | `bt10/BT10-057.yaml` | Game-level gate: the effect's controller can gain memory from THIS effect right now (DCGO `Owner.CanAddMemory(activateClass)`) — no `CannotGainMemoryByEffect`, no `CannotGainMemoryExceptFromTamers` unless the source is a Tamer, no `CannotAddMemory` on their permanents. Use it for printed text conditioned on the memory the effect gains ("If this effect gains 2 or more memory, ..."): under a restriction the effect gains none. Driver BT10-057 BloomLordmon. G-DSL-CAN-GAIN-MEMORY. |
| `can_hatch` | `PlayerRef?` | 5 |  | `bt1/BT1-089.yaml` |  |
| `dna_origin` | `bool?` | 30 |  | `_examples/BT18-019.yaml` |  |
| `face_up_security_count_gte` | `DpConstraint?` | 3 |  | `bt18/BT18-052.yaml` | True when the observer's face-up security-card count is at least this threshold. Face-up state lives in `Player.face_up_security`. |
| `face_up_security_count_lte` | `DpConstraint?` | 11 |  | `bt21/BT21-095.yaml` | True when the observer's face-up security-card count is at most this threshold. Face-up state lives in `Player.face_up_security`. |
| `in_breeding` | `bool?` | 13 |  | `_examples/BT13-007.yaml` |  |
| `is_face_up_security` | `bool?` | 4 |  | `bt19/BT19-053.yaml` | Card-subject predicate: true iff the card is currently face-up in any security stack (BT19-053, BT19-084, P-216). |
| `memory_gte` | `DpConstraint?` | 5 |  | `bt1/BT1-054.yaml` |  |
| `memory_lte` | `DpConstraint?` | 87 |  | `bt1/BT1-085.yaml` |  |
| `no_face_up_security_named` | `FaceUpSecurityNamedPredicate?` | 8 |  | `ex10/EX10-012.yaml` | True when the named player has NO face-up security card matching the given identity filter. Face-up state lives in `Player.face_up_security` (a `card_index` index set), which is unreachable from any other predicate leaf â€” security cards are raw `Card`s, not `Permanent`s, so `any_permanent { zone: [security] }` cannot see them and has no face-up discriminator. Models card text of the form "While you have no face-up [Name] security cards, ...". G-PRED-NO-FACE-UP-SECURITY-NAMED. |
| `on_field` | `bool?` | 2 | rare | `bt21/BT21-093.yaml` |  |
| `opponent_face_up_security_count_gte` | `DpConstraint?` | 0 | unused | — |  |
| `opponent_face_up_security_count_lte` | `DpConstraint?` | 0 | unused | — |  |
| `opponent_security_count_gte` | `DpConstraint?` | 9 |  | `bt17/BT17-028.yaml` |  |
| `opponent_security_count_lte` | `DpConstraint?` | 3 |  | `bt21/BT21-024.yaml` |  |
| `opponents_turn` | `bool?` | 105 |  | `_examples/BT11-042.yaml` |  |
| `own_memory_gte` | `DpConstraint?` | 5 |  | `bt1/BT1-018.yaml` |  |
| `own_memory_lte` | `DpConstraint?` | 8 |  | `bt17/BT17-016.yaml` | Memory from the perspective of the predicate's CONTROLLER (the effect's owner), unlike `memory_lte`/`memory_gte` which compare the raw turn-player-perspective gauge. "While you have 0 or less memory" (EX8-073 / BT17-016 immunity) is `own_memory_lte: 0` â€” true when the controller's signed memory (the gauge when it is their turn, the negated gauge otherwise) is at or below the bound. G-DSL-OWN-MEMORY-PREDICATE. |
| `security_count` | `MetricComparators?` | 2 | rare | `bt16/BT16-033.yaml` |  |
| `security_count_gte` | `DpConstraint?` | 54 |  | `ad1/AD1-017.yaml` |  |
| `security_count_lte` | `DpConstraint?` | 46 |  | `_examples/BT20-083.yaml` |  |
| `total_security_count_eq` | `DpConstraint?` | 0 | unused | — |  |
| `total_security_count_gte` | `DpConstraint?` | 0 | unused | — |  |
| `total_security_count_lte` | `DpConstraint?` | 7 |  | `bt13/BT13-034.yaml` | True when the SUM of both players' security-stack card counts (the controller's + the opponent's) is at most / at least / equal to this threshold. Gates BT13-106 Odin's Breath's "[Then], if there're 6 or fewer total cards in both players' security stacks, â€¦" clause. DCGO `card.Owner.SecurityCards.Count + card.Owner.Enemy.SecurityCards.Count <= 6`. G-DSL-TOTAL-SECURITY-COUNT-PREDICATE (driver BT13-106). |
| `your_turn` | `bool?` | 656 |  | `_examples/BT11-042.yaml` |  |

#### Effect-history — 15 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `effect_added_any_card_to_hand` | `bool?` | 3 |  | `bt18/BT18-037.yaml` |  |
| `effect_deleted_any_opponent_digimon` | `bool?` | 29 |  | `bt12/BT12-016.yaml` |  |
| `effect_deleted_any_opponent_permanent` | `bool?` | 4 |  | `bt18/BT18-082.yaml` | Permanent-agnostic twin of `effect_deleted_any_opponent_digimon`: true iff this effect deleted ANY opponent permanent (Digimon OR Tamer). Unlocks EX6-054, EX10-052, EX10-060, BT18-082. |
| `effect_deleted_any_own_digimon` | `bool?` | 16 |  | `bt11/BT11-077.yaml` |  |
| `effect_deleted_opponent_digimon_dp_gte` | `DpConstraint?` | 1 | rare | `ex4/EX4-065.yaml` | True iff at least one OPPONENT Digimon deleted by THIS effect had pre-removal effective DP `>= N`. The DP-threshold sibling of `effect_deleted_any_opponent_digimon`; reads the per-deletion DP snapshot recorded in the effect-result log (the carrier is in trash by the time a rider evaluates, so the snapshot is the only faithful DP source). Driver: EX4-065 Trident Gaia ("If a Digimon with 13000 DP or more is deleted by this effect, trash the opponent's top security card"). G-HIGHEST-DP-DELETE-WITH-EFFECT-PAYLOAD. |
| `effect_digivolved_any_digimon` | `bool?` | 12 |  | `bt17/BT17-022.yaml` |  |
| `effect_flipped_security` | `bool?` | 2 | rare | `bt23/BT23-045.yaml` |  |
| `effect_played_any_digimon` | `bool?` | 3 |  | `bt13/BT13-012.yaml` |  |
| `effect_returned_any_card` | `bool?` | 18 |  | `bt11/BT11-033.yaml` |  |
| `effect_suspended_any_opponent_digimon` | `bool?` | 1 | rare | `bt16/BT16-025.yaml` | Opponent-side sibling of `effect_suspended_any_own_digimon`. True when the current effect's result log records a suspend of any of the controller's OPPONENT's Digimon. Used by BT16-025 Paildramon clause 2 ("If this effect didn't suspend, unsuspend this Digimon"). G-DSL-EFFECT-SUSPENDED-RESULT. |
| `effect_suspended_any_own_digimon` | `bool?` | 9 |  | `bt10/BT10-048.yaml` |  |
| `effect_text_contains` | `str?` | 11 |  | `_examples/EX11-027.yaml` | Case-insensitive substring scan against the candidate card's printed text â€” `effect_text`, `inherited_text`, and `security_text` concatenated. Distinct from `name_contains`, which only scans `card_name`. Used by BT22-017's bucket 1 ("1 card with [Omnimon] in its text"). DCGO `source.HasText(s)`. G-DSL-PREDICATE-TEXT-CONTAINS. |
| `effect_trashed_any_hand_card` | `bool?` | 5 |  | `bt15/BT15-100.yaml` | True when the current effect's result log records at least one card trashed FROM A HAND by a preceding `trash_from_hand_by_index` (or a hand-origin `trash_union_bound`) step in the SAME effect. Bare-bool sibling of `effect_returned_any_card`. G-DSL-EFFECT-TRASHED-HAND-CARD. |
| `effect_trashed_any_source` | `bool?` | 1 | rare | `ex7/EX7-067.yaml` | True iff this effect trashed >=1 digivolution source card (EX7-067). |
| `returned_card_matching` | `PredicateSpec?` | 1 | rare | `bt17/BT17-077.yaml` | Filtered variant of `effect_returned_any_card`. True when at least one card moved by a preceding return / zone-move step in the SAME effect satisfies the inner card-shape predicate. The inner predicate is evaluated as a `Card` subject against each returned card identity in the per-effect result log (`returned_to_deck`). Distinct field name from the bare-bool `any_returned_card` alias so the two never collide. Example: `returned_card_matching: { color_is: white, level_eq: 7 }`. G-ANY-RETURNED-CARD-PREDICATE â€” driver BT17-077 clause 1c. |

#### Event payload — 63 (5 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `event_add_to_hand_player` | `PlayerRef?` | 9 |  | `bt11/BT11-033.yaml` | For `OnAddToHand` observers: the player whose hand gained cards (`TriggerContext.affected_player`) must match this player-ref, resolved relative to the observer (`you` / `opponent`). See G-ON-ADD-TO-HAND-OBSERVER. |
| `event_added_card_any` | `PredicateSpec?` | 10 |  | `bt10/BT10-093.yaml` | For `on_add_digivolution_cards` observers: the batch of cards an effect just placed into the host's digivolution cards must contain AT LEAST ONE card matching the inner card predicate (`trait_has`, `kind`, `name_contains`, `in_text_contains`, â€¦). Mirrors DCGO `CanTriggerOnAddDigivolutionCard`'s `cardCondition` (`CardSources.Count(cardCondition) >= 1`). Fails outside that timing (no added-card batch on the trigger context). Example â€” EX7-005 Kapurimon "when effects place Option cards with the [Three Musketeers] trait in this Digimon's digivolution cards": `event_added_card_any: { kind: option, trait_has: Three Musketeers }`. G-ENGINE-ON-ADD-DIGIVOLUTION-CARDS. |
| `event_batch_card_trait_has` | `str?` | 1 | rare | `bt21/BT21-094.yaml` | ANY card of the event's moved-card batch has this trait -- the batch sibling of `event_card_trait_has` (which reads the single `event_card`, set only for a one-card batch). A top-stack trash event carries every card one <De-Digivolve> instance trashed at the same time (CR 4.3 16-12-5), and DCGO's `CanTriggerWhenTopCardTrashed` fires when ANY of them satisfies the card condition. BT21-094 ("When the top stacked card of any of your [Armor Form] trait Digimon is trashed"). G-DSL-EVENT-BATCH-CARD-TRAIT-HAS. |
| `event_battle_deleter` | `PredicateSpec?` | 13 |  | `bt12/BT12-055.yaml` | For `on_ally_won_battle` (EndOfBattle) observers: the battle's combatant whose opponent was actually deleted must match this predicate. Uses immutable comparison-time identity even when the deleter also died. A live observing source is still required. Use event_battle_surviving_deleter when printed text additionally requires the deleter to survive. Q7339 explicitly permits a different surviving host to observe a dead ally. |
| `event_battle_surviving_deleter` | `PredicateSpec?` | 2 | rare | `bt3/BT3-094.yaml` | Actual battle deleter that was still the same Digimon when the battle resolved after deletion replacements. Identity is captured at comparison. |
| `event_card_color_count` | `i32?` | 1 | rare | `bt13/BT13-101.yaml` | True when the triggering event card has exactly N distinct colors. Pair with `event_card_color_only` to express "exactly 2-color black/yellow". PUPPETS-G023. |
| `event_card_color_has` | `[ColorSpec]?` | 11 |  | `bt1/BT1-053.yaml` | True when the triggering event card has AT LEAST ONE of the listed colors (intersection / "has" semantics). Sibling of `event_card_color_only` (subset semantics â€” not a faithful substitute). Used by BT16-085's "when a blue or green Digimon digivolves" trigger gate. G-EVENT-CARD-COLOR-IS. |
| `event_card_color_only` | `[ColorSpec]?` | 1 | rare | `bt13/BT13-101.yaml` | True when every color of the triggering event card is within the given set. Used to gate observers on "the just-played card is black/yellow only" without listing individual card names. Mirrors `color_only` but operates on the event payload rather than the predicate subject. PUPPETS-G023. |
| `event_card_face_up_in_security` | `bool?` | 2 | rare | `bt23/BT23-083.yaml` | The captured event card is currently FACE UP in its security stack (`true`) or face down (`false`) — the placement-event gate for "when face-up [X] trait cards are placed in your security stack" (EX11-003 Puroromon). Reads the security owner's `face_up_security` set for the event card; unsatisfied outside a security-placement trigger. G-PRED-EVENT-CARD-FACE-UP-IN-SECURITY. |
| `event_card_in_text_contains` | `str?` | 0 | unused | — | Event-side analogue of the static `in_text_contains` â€” the BROAD whole-card "[X] in its text" scan (DCGO `CardSource.HasText`) applied to the triggering event card. Unlike `event_card_text_contains` (printed text only) this also scans the event card's NAME, aliases, and TRAITS, so an observer on "when you play a Digimon with [Knightmon]/[Lucemon] in its text" matches a trait-only card. Consumer: AD1-018 LordKnightmon. G-DSL-EVENT-CARD-IN-TEXT-CONTAINS. |
| `event_card_kind` | `CardKind?` | 19 |  | `bt1/BT1-053.yaml` | Kind of the captured event card, even after its permanent leaves play. |
| `event_card_level_eq` | `i32?` | 1 | rare | `bt1/BT1-053.yaml` |  |
| `event_card_level_gte` | `DpConstraint?` | 0 | unused | — |  |
| `event_card_name_contains` | `str?` | 23 |  | `ad1/AD1-001.yaml` |  |
| `event_card_name_is` | `str?` | 13 |  | `bt11/BT11-083.yaml` | Exact printed name or rule-granted name of the captured event card. Independent of the current permanent slot/top; never a substring match. |
| `event_card_text_contains` | `str?` | 1 | rare | `ad1/AD1-018.yaml` | Case-insensitive substring scan against the triggering event card's PRINTED text (effect / inherited / security). Sibling of `event_card_name_contains` (which matches the NAME) and the event-side analogue of the static `effect_text_contains`. Gates observers on "when you play a card with <X> in its text". G-DSL-EVENT-CARD-TEXT-CONTAINS. |
| `event_card_trait_has` | `str?` | 18 |  | `_examples/BT13-007.yaml` |  |
| `event_card_use_cost_gte` | `i32?` | 5 |  | `bt17/BT17-031.yaml` | Event-card use/play cost `>= N` (e.g. `on_use_option`: BT19-034, BT19-040, BT19-083, BT17-031, EX2-019). |
| `event_cause` | `EventCauseSpec?` | 23 |  | `bd02/BD02-01.yaml` |  |
| `event_cause_card_number_is` | `str?` | 1 | rare | `ex2/EX2-039.yaml` | True iff the causing effect's source card has this exact card ID (EX2-039). |
| `event_cause_is_digimon` | `bool?` | 1 | rare | `bt15/BT15-083.yaml` |  |
| `event_caused_by_own_effect` | `bool?` | 16 |  | `bt10/BT10-080.yaml` | For `on_discard_hand` observers: true when the causing effect belongs to the OBSERVER ("when one of YOUR effects trashes a card in your hand", ST16-14 Matt Ishida). Compares `discard_cause_controller` to the observer's controller. G-ENGINE-ON-DISCARD-HAND. |
| `event_discard_player` | `PlayerRef?` | 20 |  | `bt24/BT24-007.yaml` | For `on_discard_hand` observers: the player whose HAND was trashed (`TriggerContext.discard_hand_player`) must match this player-ref ("your hand is trashed from" â‡’ `you`). G-ENGINE-ON-DISCARD-HAND. |
| `event_discarded_card_any` | `PredicateSpec?` | 2 | rare | `bt24/BT24-007.yaml` | For `on_discard_hand` observers: the batch of cards the causing effect just trashed from the event player's hand must contain AT LEAST ONE card matching the inner card predicate. Mirrors DCGO `CanTriggerOnTrashHand(hashtable, null, cardCondition)` over `DiscardedCards`. BT24-007 Tsunomon "When level 4 or higher Digimon cards with the [Demon] or [Titan] trait are trashed from your hand": `event_discarded_card_any: { kind: digimon, level_gte: 4, â€¦ }`. Fails outside that timing. G-ENGINE-DISCARDED-HAND-CARDS. |
| `event_host_is_own_digimon` | `bool?` | 1 | rare | `ex10/EX10-070.yaml` | Link/source-trash observer gate: true when the trashing event's host permanent (located by its top card, `TriggerContext.event_host_card`) is a **Digimon owned by the observer** still standing in the battle area â€” "your Digimon's link cards" (EX10-070; DCGO `CanTriggerOnTrashLinkedCard(IsPermanentExistsOnOwnerBattleAreaDigimon)`). G-DSL-ON-LINK-CARD-TRASHED-DELAY. |
| `event_host_is_own_tamer` | `bool?` | 9 |  | `bt25/BT25-029.yaml` | `OnDigivolutionCardTrashed` observer gate: true when the trashing event's host permanent is a **Tamer owned by the observer** â€” i.e. "effects trash cards from under YOUR Tamers". Distinct from `event_host_permanent_is_source` (host == this exact permanent): this matches ANY of the controller's Tamers, which is what a Digimon-borne "trash from under your Tamers" observer needs (ST24-11 Rosemon clause 2, BT25-029 MirageGaogamon clause 2; DCGO `CanTriggerOnTrashDigivolutionCard(IsPermanentExistsOnOwnerBattleAreaTamer)`). |
| `event_host_permanent_is_source` | `bool?` | 31 |  | `bt10/BT10-093.yaml` | True when the triggering event's host permanent is this effect's source permanent. Used by OnDigivolutionCardTrashed observers that care about "this Digimon's digivolution cards" rather than any own stack. |
| `event_is_effect_initiated` | `bool?` | 34 |  | `ad1/AD1-024.yaml` |  |
| `event_permanent_is_source` | `bool?` | 120 |  | `ad1/AD1-021.yaml` |  |
| `event_played_from_trash` | `bool?` | 1 | rare | `bt4/BT4-087.yaml` | True when the played permanent entered the battle area from its owner's trash (e.g. BT4-087 Anubismon). |
| `event_target_color_any_of` | `[ColorSpec]?` | 35 |  | `bt11/BT11-027.yaml` | Match when the *event target* permanent's printed color set intersects this list â€” i.e. the digivolving / played / deleted / suspended permanent on the triggered-effect read context has at least one of the listed colors. Sibling of `event_target_kind` / `event_target_trait_has`, using the same `event_target_card` resolver. Used by BT13-012's inherited clause ("when one of your red or yellow Tamers becomes suspended"). G-EVENT-TARGET-COLOR. |
| `event_target_color_count_gte` | `i32?` | 1 | rare | `bt8/BT8-088.yaml` | True iff the event target permanent has at least `N` synthesized rules colors (BT8-088). |
| `event_target_digivolved_from_kind` | `CardKind?` | 1 | rare | `bt7/BT7-081.yaml` | Observer-side "digivolved FROM" kind gate for `on_digivolve` clauses: true when the card the event-target permanent digivolved from (the card directly under its new top card) has the given card category. Needed because a Tamer that digivolves becomes a Digimon permanent, so `event_target_kind` (the resulting top card) cannot say "one of your Tamers digivolves". Mirrors DCGO's `evoRoots.Any(IsTamer)` (`GetDigivolutionRootsFromEnterFieldHashtable`). Reads the live stack: a DNA digivolution's roots below the merged material are not distinguished. Driver: BT7-081 Bokomon. G-DSL-EVENT-TARGET-DIGIVOLVED-FROM-KIND. |
| `event_target_dp` | `MetricComparators?` | 0 | unused | — | Canonical uniform comparator for the trigger EVENT card's DP (unify-dsl-scalar-and-comparators Â§2 Stage A). Same single\|list shape as `dp`, lowered byte-identically into `event_target_dp_eq`/`_lte`/`_gte`. Legacy `event_target_dp_{eq,lte,gte}` keys still parse. |
| `event_target_dp_eq` | `DpConstraint?` | 1 | rare | `bt11/BT11-074.yaml` | Match the event target's effective DP. Deletion events read the deleted-object snapshot captured immediately before removal. |
| `event_target_dp_gte` | `DpConstraint?` | 1 | rare | `bt25/BT25-016.yaml` |  |
| `event_target_dp_lte` | `DpConstraint?` | 2 | rare | `st3/ST3-01.yaml` |  |
| `event_target_had_source_matching` | `PredicateSpec?` | 1 | rare | `bt7/BT7-080.yaml` | True iff the deleted event permanent had >=1 digivolution source matching this card predicate immediately before removal (BT7-080). |
| `event_target_has_digivolution_cards` | `bool?` | 2 | rare | `bt2/BT2-083.yaml` | Deletion-subject source-count gate. True when the event-target permanent has at least one digivolution card (a non-empty source stack below the top). For a deletion event, reads the PRE-REMOVAL source count from the rule-25 deletion snapshot (`source_count_just_before`); for a live event target, reads the permanent's current `card_sources` stack. Driver: EX1-066 â€” "When one of your level 5 or higher Digimon **with a digivolution card** is deleted, â€¦". G-DSL-EVENT-TARGET-SOURCE-COUNT. |
| `event_target_has_inherited` | `bool?` | 2 | rare | `bt18/BT18-031.yaml` | True when the event-target permanent's top card has inherited effects (non-empty printed inherited text) â€” DCGO `permanent.TopCard.HasInheritedEffect`. Event-target sibling of the `has_inherited: {}` card/permanent leaf. Driver: BT21-091 Spirit Evolution! "When any of your Tamers with inherited effects are played". G-DSL-EVENT-TARGET-HAS-INHERITED. |
| `event_target_has_keyword` | `str?` | 1 | rare | `bt16/BT16-005.yaml` | True iff the event permanent (or its pre-deletion snapshot) had the named keyword (e.g. `"Blocker"`, BT16-005). |
| `event_target_has_same_level_source` | `bool?` | 1 | rare | `bt22/BT22-093.yaml` | Observer-side gate for `on_digivolve` clauses: true when the event Digimon (the permanent that just digivolved) has a FACE-UP digivolution card whose level equals the event Digimon's own current level (its new top card's level). Face-down digivolution cards are never counted -- a face-down card under another card has no characteristics (CR 4.3 4-7-9). Mirrors DCGO `permanent.DigivolutionCards.Filter(x => x.HasLevel && x.Level == permanent.Level).Count >= 1`. Driver: BT22-093 Ami Aiba ("if it has a digivolution card with the same level as the digivolved Digimon"). G-DSL-EVENT-TARGET-HAS-SAME-LEVEL-SOURCE. |
| `event_target_in_text_contains` | `str?` | 14 |  | `bt20/BT20-023.yaml` | Broad whole-card "[X] in its text" scan (DCGO `CardSource.HasText`) applied to the event target â€” name + aliases + traits + text. This is the event-target sibling of `in_text_contains`, used by EX12-066's Hiro-style attack observer. |
| `event_target_is_player` | `bool?` | 14 |  | `bt1/BT1-001.yaml` |  |
| `event_target_is_source` | `bool?` | 29 |  | `ad1/AD1-022.yaml` |  |
| `event_target_kind` | `CardKind?` | 285 |  | `ad1/AD1-014.yaml` |  |
| `event_target_level` | `MetricComparators?` | 1 | rare | `ex5/EX5-060.yaml` |  |
| `event_target_level_eq` | `i32?` | 2 | rare | `bt8/BT8-094.yaml` | Match the event-target permanent's printed level. Works for live event targets (played/digivolved/moved/suspended permanents) and deleted-object snapshots. G-EVENT-TARGET-LEVEL-LTE. |
| `event_target_level_gte` | `DpConstraint?` | 8 |  | `bt17/BT17-053.yaml` |  |
| `event_target_level_lte` | `DpConstraint?` | 2 | rare | `bt4/BT4-060.yaml` |  |
| `event_target_materials_count_lte` | `DpConstraint?` | 1 | rare | `ed01/ED01-02.yaml` | Match the event-target permanent's digivolution-card count (excluding top card) against a ceiling (`<= N` or dynamic formula such as `source_materials_count`). Reads the pre-removal count from the deletion snapshot on deletion events, or the live `card_sources.len().saturating_sub(1)` otherwise. |
| `event_target_name_contains` | `str?` | 26 |  | `_examples/BT11-042.yaml` | Case-insensitive substring scan against the *event target* permanent's card name â€” i.e. the digivolving / played / deleted permanent carried on the triggered-effect read context. Used by EX4-061's clause 2 ("if that Digimon has [Greymon] in its name"). Sibling of `event_target_trait_has` / `event_target_kind`. G-EVENT-TARGET-NAME-CONTAINS. |
| `event_target_name_matches_source` | `bool?` | 2 | rare | `bt2/BT2-053.yaml` | True when the event target permanent shares >=1 card name with the effect source (carrier) permanent's top card (e.g. BT2-053 Keramon / BT2-059 Kurisarimon: "When you play another Digimon with the same name as this Digimon"). |
| `event_target_owner` | `PlayerRef?` | 339 |  | `_examples/BT11-042.yaml` |  |
| `event_target_same_level_as_previous` | `bool?` | 1 | rare | `bt9/BT9-092.yaml` |  |
| `event_target_stack_same_level_count_gte` | `i32?` | 1 | rare | `bt22/BT22-102.yaml` | Observer-side twin of `self_stack_same_level_count_gte` evaluated on the event target permanent (BT22-102). |
| `event_target_stack_size_gte` | `i32?` | 0 | unused | — | Deletion-subject source-count threshold. True when the event-target permanent's digivolution-stack size (top card + sources) is at least `N`. Reads the PRE-REMOVAL count from the rule-25 deletion snapshot for a deletion event, or the live `card_sources` length otherwise. The count includes the top card, so a lone card is stack size 1. Companion of `event_target_has_digivolution_cards`. G-DSL-EVENT-TARGET-SOURCE-COUNT. |
| `event_target_trait_contains` | `str?` | 4 |  | `bt11/BT11-089.yaml` | Substring / root-trait sibling of `event_target_trait_has`. Matches when ANY of the event-target permanent's traits CONTAINS this token (case-insensitive substring) â€” the observer-side analogue of the static `trait_contains` leaf. Tolerant of pluralization / compound traits: the token `Beast` matches `Beast`, `Beasts`, `Sea Beast`, etc. Works for live event targets AND deletion-object snapshots. Driver: BT11-089 â€” "when an effect plays any of your red Digimon with [Avian], [Bird], [Beast], [Animal] or [Sovereign] â€¦ in any of their traits" (official Q&A: "regardless of other words or pluralizations"). G-DSL-EVENT-TARGET-TRAIT-CONTAINS. |
| `event_target_trait_has` | `str?` | 78 |  | `ad1/AD1-019.yaml` |  |
| `event_target_was_self` | `bool?` | 0 | unused | — |  |
| `event_winner_is_source` | `bool?` | 13 |  | `bt20/BT20-042.yaml` | For `on_ally_won_battle` observers: the battle winner is (`true`) / is not (`false`) the effect's own carrier permanent â€” the carrier-scoped "When THIS Digimon wins a battle". Unlike the `on_any_deletion` + `source_deleted_battle_opponent` idiom (which needs a live attack to resolve the battle opponent), this reads `TriggerContext.battle_winner`, so it also fires for effect-initiated battles ("this Digimon may battle 1 of your opponent's Digimon" â€” EX13-045 Examon). Never matches on a tie. G-DSL-BATTLE-WINNER-IS-SOURCE. |
| `event_winner_owner` | `PlayerRef?` | 1 | rare | `bt25/BT25-020.yaml` | For `on_ally_won_battle` observers: the battle WINNER's controller must match this player-ref, resolved relative to the observer (`you` / `opponent`). Reads `TriggerContext.battle_winner`. Never matches on a tie (no winner). G-DSL-BATTLE-WINNER-BOARDWIDE. |
| `event_winner_trait_has` | `str?` | 1 | rare | `bt25/BT25-020.yaml` | For `on_ally_won_battle` observers: the battle winner's top card must carry this trait (case-insensitive). G-DSL-BATTLE-WINNER-BOARDWIDE. |

#### Identity / state — 107 (5 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `affordable_with_cost` | `CostDelta?` | 55 |  | `ad1/AD1-019.yaml` | Card-subject leaf, the general form of `affordable_with_cost_reduce` (G-DSL-AFFORDABLE-WITH-COST): the card's owner can pay the cost the consuming play / use verb will charge, written with the SAME `CostDelta` the verb carries — `{reduce: N}`, a formula `{reduce: <formula>}` (evaluated with the effect's bindings, exactly as the verb evaluates it), a literal fixed cost, `free` or `printed`. The base cost is the play cost of a Digimon / Tamer and the effective use cost of an Option or a DUAL (a DUAL is used, never played: CR 4.3 4-6-2). True when `memory - cost` stays at or above the memory floor. Mirrors DCGO `CanPlayAsNewPermanent(card, payCost: true, ..., fixedCost: cost)` (AD1_019.cs:56) and `Owner.MaxMemoryCost >= GetCostItself - reduce` (BT26_090.cs:61) in the pick filter, so a card the verb can't pay for is never offered (CR 4.3 1-3-2: an impossible action is not carried out). The "before paying" reducers the payment would take are credited (CR 4.3 1-3-11-2/3, G-DSL-AFFORDABLE-WITH-COST-REDUCER-CREDIT): the card's own mandatory one ("when this card would be played, reduce the cost") and the optional "by X, reduce the cost" ones whose X can be paid, as DCGO's `PayingCost(checkAvailability: true)` does; none on a `free` delta or a fixed Option use. Note that a bare negative integer is a fixed cost (`cost_delta: -5` is a fixed cost of 0), not a reduction. |
| `affordable_with_cost_reduce` | `i32?` | 6 |  | `bt17/BT17-020.yaml` | Card-subject leaf: the controller can afford to play (Digimon/Tamer) or use (Option) this card right now with its cost reduced by N â€” i.e. `own memory - max(0, cost - N) >= the memory floor`. Mirrors DCGO `CanPlayAsNewPermanent(payCost: true, fixedCost: cost - N)` / Option-use affordability in a "play or use 1 ... with the cost reduced by N" pick filter (BT26-084 Copipemon), so an unpayable card is never offered. A DUAL card is priced at its Option use cost (it is used, never played: CR 4.3 4-6-2, its Digimon face has no play cost). |
| `any_color` | `bool` | 711 |  | `_examples/BT13-060.yaml` | Intentional colour-free gate. Authoring metadata; imposes no constraint. |
| `attack_target_change_reason` | `str?` | 1 | rare | `st5/ST5-14.yaml` |  |
| `attack_target_matches` | `PredicateSpec?` | 4 |  | `bt2/BT2-112.yaml` | Evaluates the nested permanent predicate against the current attack's target Digimon (`rctx.attack_target() == Some(AttackTarget::Digimon(h))`). False when attacking a player or outside an attack. Drives BT2-112 BlackWarGreymon ("When you attack your opponent's Digimon with the highest DP"). |
| `attacker_trait_has` | `str?` | 2 | rare | `bt21/BT21-025.yaml` |  |
| `attacking_by_execute` | `bool?` | 1 | rare | `ex11/EX11-068.yaml` | True iff the active attack was declared via `<Execute>` (EX11-068). |
| `attribute_is` | `str?` | 5 |  | `bt16/BT16-077.yaml` | The subject has this trait, named for the Attribute line it is printed on ("[Free] trait"). Matches exactly like `trait_has` (`ChangeTraits` overlays included): an attribute is a trait (general_rule.pdf 2-3-2-1). Driver: BT16-077 / EX3-008. |
| `binding_card_color` | `BindingCardColorPredicate?` | 3 |  | `bt1/BT1-087.yaml` | True when the card bound to `binding` shares â‰¥1 printed color with the `color_is` set (printed-color-set intersection). Sibling of `binding_card_kind` â€” resolves a named card binding (e.g. from a `reveal`/`add_to_hand` step's `bind_as`) and tests its `CardData.colors`. Fails closed when the binding is unset or the card can't be resolved. Driver: BT1-087 â€” "add 1 revealed security card to hand; if THAT card is yellow, trigger <Recovery +1>". G-DSL-BINDING-CARD-COLOR. |
| `binding_card_name_is` | `BindingCardNamePredicate?` | 1 | rare | `bt21/BT21-087.yaml` | True when the card bound to `binding` has the given name (exact, case-insensitive), effective-name aware â€” the printed `card_name` and every static `also_treated_as` identity alias are compared. Sibling of `binding_card_kind`. Fails closed when the binding is unset or unresolvable. Driver: BT21-087 â€” "play 1 [Vemmon] â€¦" gating a bound revealed card by name. G-DSL-BINDING-CARD-NAME-EQUALS. |
| `can_attack` | `CanAttackPredicate?` | 39 |  | `ad1/AD1-004.yaml` | Permanent-subject leaf: the permanent can attack right now via an effect-granted attack â€” i.e. the engine would offer at least one legal attack target for `may_attack_now` with the same `targets` / `without_suspending` / `ignore_summoning_sickness` options (suspended / can't-suspend, summoning sickness vs <Rush>, `CannotAttack`, Raid / `CanAttackUnsuspended` / `CannotAttackTarget` target legality). DCGO `Permanent.CanAttack(cardEffect, withoutTap)` â€” the `canTargetCondition` every "1 of your Digimon may attack" pick uses (EX12_014.cs, BT24_037.cs, BT25_016.cs, â€¦), so an unable-to-attack Digimon is never offered and an all-ineligible board shows no prompt. G-DSL-CAN-ATTACK-PREDICATE. |
| `can_change_orientation` | `bool?` | 29 |  | `bd02/BD02-08.yaml` | Permanent-subject leaf: the permanent can change orientation â€” a suspended one can unsuspend (no `CannotUnsuspend`), an unsuspended one can suspend (no `CannotSuspend`). DCGO `Permanent.CanChangeOrientation` (`IsSuspended ? CanUnsuspend : CanSuspend`). Driver EX13-023 UlforceVeedramon "1 of your Digimon may change orientation". |
| `can_digivolve_from_source` | `bool?` | 29 |  | `bt13/BT13-013.yaml` |  |
| `can_digivolve_into_source_card` | `bool?` | 1 | rare | `st17/ST17-13.yaml` | Battle-area permanent can legally digivolve into the exact effect-source card. |
| `can_digivolve_onto` | `str?` | 57 |  | `ad1/AD1-011.yaml` | Card-subject leaf â€” the BINDING-TARGETED sibling of `can_digivolve_from_source`. True when the candidate card has at least one normal-digivolve route (printed evo circles, DSL alt-digivolve paths, `CanOnlyDigivolveInto` gate honoured; App Fusion excluded) onto the permanent bound under this name â€” e.g. the Digimon a preceding `select_own_permanent { bind_as: target }` picked. Mirrors DCGO `cardSource.CanPlayCardTargetFrame(selectedPermanent.PermanentFrame, â€¦)` so a "1 of your Digimon may digivolve into a card in the hand or trash" pick offers exactly the cards the commit would accept. False when the binding is absent or no longer a battle-area permanent. G-DSL-DIGIVOLVE-FROM-UNION-WITH-SOURCE-TRASH-COST (BT25-092). The magic name `source` resolves to the effect's own carrier permanent ("THIS Digimon may digivolve into ..."), with no `bind_as` needed. G-DSL-CAN-DIGIVOLVE-ONTO-SOURCE (EX13-055 / EX13-057). `replacement_subject` names the permanent a replacement effect is about (the Digimon that would be deleted), inside a replacement's `choose.card_filter` ("By digivolving that Digimon into ...", BT17-097; DCGO BT17_097.cs:137 `CanPlayCardTargetFrame(permanent.PermanentFrame, ...)`). G-DSL-CAN-DIGIVOLVE-ONTO-REPLACEMENT-SUBJECT. |
| `can_digivolve_onto_ignoring_level` | `str?` | 0 | unused | — | Route-only sibling of `can_digivolve_onto` that waives ONLY the target's level, matching a consuming `effect_initiated_digivolve { ignore_level: true }` (DCGO `CanPlayCardTargetFrame(..., IgnoreRequirement.Level)`, EX13_071.cs:357-361; ruling Q7449): a printed circle of the target's colour at any level, or an alt-path with its level leaves dropped. No payment check: prefer `can_digivolve_onto_with_cost { ..., ignore_level: true }`, and use this only where that payment probe is forbidden (inside a `cost_reduction` clause). Same target names as `can_digivolve_onto`. G-DSL-CAN-DIGIVOLVE-ONTO-IGNORE-LEVEL-ROUTE-ONLY. |
| `can_digivolve_onto_with_cost` | `DigivolveCostPredicate?` | 113 |  | `ad1/AD1-001.yaml` | Opt-in complete payment check for a physical result card. Unlike the route-only leaf above, searches legal reducer choices using the cost declared by the consuming effect (printed, free, fixed or reduced). |
| `can_move_from_breeding_by_effect` | `bool?` | 3 |  | `bt1/BT1-089.yaml` | Existing breeding-permanent subject only. True if its owner can move it to battle by effect; false if that existing permanent cannot move. Non-breeding subjects and an empty breeding slot match neither value. |
| `can_play_from_effect_without_cost` | `bool?` | 384 |  | `ad1/AD1-002.yaml` | Whether this physical candidate can be played free into its owner's battle area by the effect controller. Checks the owner's field capacity and the causing controller's effect-play prohibition independently. Zone-aware: a Digimon / Tamer / DUAL in its owner's trash fails while that player can't play Digimon or Tamers from the trash (`CannotPlayFromTrash`, BT23-014), the same refusal the trash-origin play makes, so a hand-or-trash union pick (`select_union_zone`) offers a trash card only when the play from the trash can happen. G-DSL-PLAY-CANDIDATE-ORIGIN-ZONE. |
| `can_play_or_use_from_effect` | `bool?` | 42 |  | `bt17/BT17-035.yaml` | Card-subject leaf for "play or use 1 ... card from your hand" picks (G-DSL-PLAY-OR-USE-CANDIDATE-LEGALITY, ST24-06 RizeGreymon). True when the effect controller could actually play or use the physical card by an effect right now: a Digimon / Tamer must pass the same check as `can_play_from_effect_without_cost` (a play cost — so never a Digi-Egg, CR 4.3 7-1-1 — a free battle-area slot, and no play prohibition); an Option (or a DUAL, which is used, never played) must be usable: no "can't use Option cards" lock, and its colour requirement / `<Use Req.>` met even though no cost is paid (CR 4.3 4-22; Q1500, Q2785). Mirrors DCGO `(IsOption && !CanNotPlayThisOption) \|\| (HasPlayCost && CanPlayAsNewPermanent(...))`. It does not check memory affordability: pair it with `affordable_with_cost` (or `affordable_with_cost_reduce`) for a cost-paying play. Zone-aware like `can_play_from_effect_without_cost` for the play arm only: a trash Digimon / Tamer fails under `CannotPlayFromTrash`; an Option (or DUAL) use from the trash does not, since using is not playing (CR 4.3 7-1-1 vs 9-1-1). |
| `can_play_to_breeding_from_hand` | `bool?` | 4 |  | `bt20/BT20-015.yaml` | Candidate is a physical hand Digimon/Dual whose owner's breeding is empty; checks the effect controller's play prohibition, not battle-area capacity. |
| `can_play_to_breeding_from_trash` | `bool?` | 5 |  | `bt18/BT18-101.yaml` | Candidate is a physical trash Digimon/Dual whose owner's breeding is empty; checks the effect controller's play prohibitions (incl. the trash-play lock), not battle-area capacity. EX10-009 Creepymon. |
| `can_unsuspend` | `bool?` | 11 |  | `bt12/BT12-029.yaml` | Permanent-subject leaf: unsuspending is not prohibited, independently of current orientation. Already-unsuspended targets remain selectable. Unlike can_change_orientation, this never consults CannotSuspend. |
| `card_in_zone` | `[Zone]` | 3 |  | `bt12/BT12-089.yaml` | Card-subject location gate: the subject CARD currently lies in one of these zones. `zone` is only enforced on permanent subjects (and the reveal overlay), so a multi-zone `select_zone_cards` could not say "[Growlmon] from your trash" without also matching a [Growlmon] on the field. A battle-area stack's TOP card is `battle_area`; the cards under it are `material`. Empty = no constraint. G-DSL-CARD-IN-ZONE. |
| `card_number_is` | `str?` | 58 |  | `bt13/BT13-083.yaml` |  |
| `color_is` | `ColorSpec?` | 1369 |  | `_examples/BT11-042.yaml` |  |
| `color_matches_binding` | `str?` | 1 | rare | `p/P-156.yaml` |  |
| `color_matches_own_source_stack` | `SourceStackScope?` | 1 | rare | `ex9/EX9-074.yaml` | True when the candidate card shares â‰¥1 color with the effect CARRIER's NON-FLIPPED digivolution-source color set (the colors printed on the carrier's face-up digivolution cards, excluding the carrier's own top card). Mirrors DCGO `EX9_074.cs`: `card.PermanentOfThisCard().DigivolutionCards.Filter(!IsFlipped) .SelectMany(CardColors).Distinct()`. Authored as `color_matches_own_source_stack: { of: self }` â€” `of: self` marks the carrier (the effect's `source_permanent`); the scope is fixed there (there is no "opponent's source stack" reading in the printed corpus). The candidate side is kind-aware exactly like `color_matches_binding`. G-DSL-COLOR-MATCHES-OWN-SOURCE-STACK. Driver: EX9-074 Kimeramon. |
| `color_matches_returned_card` | `bool?` | 1 | rare | `ex10/EX10-068.yaml` | True when the candidate card shares â‰¥1 color with ANY card recorded in this effect's `returned_to_deck` result log (the cards a preceding `return_trash_list_to_deck_bottom` / `return_all_trash_to_deck_bottom` moved). The returned card never becomes a permanent, so it cannot be a permanent binding â€” this leaf reads the result log directly rather than a binding name. Candidate side is kind-aware exactly like `color_matches_binding`. G-RETURNED-CARD-COLOR-BINDING (driver EX10-068). |
| `color_only` | `[ColorSpec]?` | 7 |  | `ex12/EX12-017.yaml` |  |
| `controller_can_add_security` | `bool?` | 16 |  | `bt14/BT14-038.yaml` | Global leaf: the resolving effect's controller may add security by effect. Independent of source-card ownership and selection override. |
| `cost_target_from_hand` | `bool?` | 24 |  | `bt14/BT14-046.yaml` | Subject-free cost-calc leaf: true when the card whose cost is being computed comes FROM THE HAND (`EffectReadContext.cost_target_from_hand`). Gates "digivolves into â€¦ from the hand" reducers so an effect-driven digivolve from trash / sources / reveal is not reduced (DCGO `IsExistOnHand`, BT5-092). Always false outside cost-calc dispatch. G-DSL-COST-TARGET-FROM-HAND. |
| `cost_target_permanent` | `PredicateSpec?` | 7 |  | `bt21/BT21-020.yaml` | Match at least one actual permanent being digivolved during cost calculation (including a breeding-area base). False outside evolution cost dispatch. Unlike `cost_target`, this reads the existing base. |
| `digimon_attacked_this_turn` | `PlayerRef?` | 2 | rare | `st5/ST5-04.yaml` | True when the referenced player has attacked with at least one Digimon during the current turn. Supports normal `not` / `none_of` negation for printed text such as "if your opponent didn't attack with a Digimon this turn". |
| `digivolved_from_trash` | `bool?` | 1 | rare | `bt10/BT10-080.yaml` | True iff the triggering digivolution originated from the trash (BT10-080). |
| `digivolved_this_turn` | `PlayerRef?` | 1 | rare | `bt1/BT1-007.yaml` | True when the referenced player has digivolved in the battle area at least once during the current turn (per Q870, breeding-area digivolutions do not count; per Q871, effect-initiated battle-area digivolutions do). Drives BT1-007 Tanemon. |
| `distinct_colors_gte` | `DistinctColorsCountPredicate?` | 2 | rare | `st20/ST20-03.yaml` | True when the observer's battle-area permanents matching `filter` collectively carry at least `n` DISTINCT colors. A no-subject global predicate - does not inspect the candidate. Filtered generalisation of `distinct_tamer_colors_gte` (which counts every Tamer). Driver: ST20-03 / ST21-08 — "If your Tamers with the [ADVENTURE] trait have 3 or more total colors" (`filter: { kind: tamer, trait_has: ADVENTURE }`). G-DSL-DISTINCT-FILTERED-COLORS. |
| `distinct_tamer_colors_gte` | `i32?` | 5 |  | `bt21/BT21-061.yaml` | True when the observer's Tamers (battle-area Tamer permanents) collectively have at least N distinct colors. A no-subject global predicate â€” does not inspect the candidate. Used by ST20-10's warp-into-WarGreymon alt-path condition ("your Tamers have 3 or more total colors"). G-DSL-DISTINCT-TAMER-COLORS. |
| `dna_field_pair` | `DnaFieldPairPredicate?` | 16 |  | `ad1/AD1-009.yaml` | Two-field DNA feasibility for `select_hand` + `select_dna_pair` + `effect_initiated_dna_digivolve` ("2 of your Digimon may DNA digivolve into X in the hand"). DCGO `CanPlayJogress(true)` / `CanJogressFromTargetPermanents`. G-DSL-DNA-FIELD-PAIR-CANDIDATE. |
| `dna_hand_candidate` | `DnaHandCandidatePredicate?` | 1 | rare | `_examples/EX6-072.yaml` | A result, field or hand-material pick with at least one complete, payable hand-partner DNA declaration. Prior picks are physical bindings. |
| `dna_trash_candidate` | `DnaHandCandidatePredicate?` | 3 |  | `bt18/BT18-015.yaml` | The field + TRASH sibling of `dna_hand_candidate`, for `effect_initiated_dna_digivolve_trash_partner` ("1 of your [X] in play and 1 [Y] in the trash may DNA digivolve into [Z] in the hand", BT18-015 / BT18-073). Same stages and fields: `result` (a hand card with at least one own battle-area Digimon + own trash card pair that satisfies one of its printed DNA requirements, unless `ignore_requirements`, at a payable `cost`), `field` (an own Digimon with such a trash partner for the bound `result`), `partner` (a trash card that completes the bound `result` + `field`). `field_filter` restricts the field material, `partner_filter` the trash material. `cost` must match the consuming step. Mirrors the commit's own checks (no "can't digivolve by effect" lock, recipe, memory). CR 4.3 1-3-2. G-DSL-DNA-TRASH-PARTNER-CANDIDATE. |
| `dp` | `MetricComparators?` | 1757 |  | `_examples/AD1-025.yaml` | Canonical uniform DP comparator (unify-dsl-scalar-and-comparators Â§2). `dp: { op: lte, value: 5000 }` or `dp: [{op: gte, value: 3000}, {op: lte, value: 8000}]` (a list expresses a range). Lowered at compile time into the same `dp_eq`/`dp_lte`/`dp_gte` compiled fields the legacy flat keys produce, so the compiled IR is byte-identical and engine eval is unchanged. The legacy `dp_eq`/`dp_lte`/`dp_gte` keys still parse (a predicate carrying both the canonical field and a legacy flat key is rejected by the lint, since they would silently merge). |
| `dp_eq` | `DpConstraint?` | 2 | rare | `bt18/BT18-086.yaml` |  |
| `dp_gte` | `DpConstraint?` | 30 |  | `bt10/BT10-011.yaml` |  |
| `dp_lte` | `DpConstraint?` | 163 |  | `_examples/BT17-015.yaml` |  |
| `during_attack` | `bool?` | 9 |  | `bt20/BT20-015.yaml` | Game-level "if during an attack" gate: true (`during_attack: true`) while an attack is in flight (`Game::pending_attack` is set â€” DCGO `GManager.instance.attackProcess.IsAttacking`). `false` asserts no attack is in progress. Drives EX13-057 Grademon's "If during an attack, it also ..." rider (BT20-053 precedent). G-DSL-DURING-ATTACK. |
| `face_down_sources_under_tamers_gte` | `i32?` | 28 |  | `bt25/BT25-035.yaml` | True when the observer's battle-area Tamer permanents collectively carry at least N face-down digivolution sources. A no-subject global predicate â€” does not inspect the candidate. Gates the `[Then]` clause of BT25-035 Cougarmon ("by trashing 2 bottom face-down cards from under any of your Tamers") so the optional digivolve is only offered when the trash-2 cost is actually payable. G-TRASH-N-BOTTOM-FACE-DOWN-UNDER-TAMER. |
| `form_is` | `str?` | 1 | rare | `ex12/EX12-076.yaml` | The subject has this trait, named for the Form line it is printed on. A form is a trait (general_rule.pdf 2-3-2-1) and printed text names one only as "the [X] trait", so this matches exactly like `trait_has` (`ChangeTraits` overlays included). |
| `has_digivolve_candidate` | `DigivolveCandidatePredicate?` | 77 |  | `ad1/AD1-021.yaml` | Permanent-subject predicate. True when at least one card in the listed zones (`hand` / `trash` / `reveal`) of player `of` satisfies the nested card `filter` AND can normally digivolve onto this permanent (same route enumeration as `can_digivolve_onto`). Models DCGO's per-permanent `CanDigivolveDigimon` gate â€” `HasMatchConditionOwnersHand(ValidTarget(â€¦, Root.Hand, permanent)) \|\| HasMatchConditionOwnersCardInTrash(ValidTarget(â€¦, Root.Trash, permanent))` â€” used to restrict "1 of your Digimon may digivolve into â€¦" target picks to Digimon that actually have a legal result card. `reveal` scans only cards owned by `of` in the shared pool (BT9-104). Optional `cost` additionally checks the consuming effect's payment, including its reducers (EX5-070); omission keeps route-only semantics. G-DSL-DIGIVOLVE-FROM-UNION-WITH-SOURCE-TRASH-COST (BT25-092). |
| `has_face_down_source` | `bool?` | 4 |  | `bt26/BT26-005.yaml` | Permanent-subject predicate. Matches whether the permanent's digivolution stack contains at least one face-down source. |
| `has_inherited` | `PredicateSpec?` | 19 |  | `ad1/AD1-002.yaml` |  |
| `has_keyword` | `str?` | 25 |  | `bt1/BT1-002.yaml` |  |
| `has_on_deletion_effect` | `bool?` | 3 |  | `bt27/BT27-072.yaml` | Phase 2 Track F (G-DSL-HAS-ON-DELETION-EFFECT) â€” true when the permanent's top card (or any card in its digivolution stack) has a triggered effect with `EffectTiming::OnDeletion` either via a compiled DSL clause or a hand-written `CardEffect` impl. Used by EX1-021 MetalGarurumon's "[When Attacking] return 1 opponent Digimon **that has an [On Deletion] effect** to the bottom of deck." DCGO `permanent.HasOnDeletionEffect`. |
| `has_refireable_effect` | `str?` | 2 | rare | `bt24/BT24-102.yaml` | Permanent-subject leaf: the Digimon's top card carries at least one effect a refire could activate right now (`refire_effect`, "activate 1 [On Play] or [When Digivolving] effect of 1 of your [X] Digimon"), and that effect still has a use left this turn. The value is the refire's timing: `on_play`, `when_digivolving`, `on_play_or_when_digivolving`, or `on_deletion` (including active inherited effects). Mirrors DCGO BT24_102.cs:93-98, where the Digimon pick's `canTargetCondition` requires `permanent.EffectList(OnEnterFieldAnyone) .Any(CanBeEffectCandidate)`, so a Digimon with nothing to activate is never offered and an all-ineligible board opens no prompt. It checks the refire's own candidates only (timing + `can_be_refired` + the once-per-turn slot); a card-specific activation condition (DCGO `CanActivateCondition`) is evaluated when the effect runs. G-DSL-HAS-REFIREABLE-EFFECT. |
| `has_security_attack_change` | `bool?` | 1 | rare | `bt10/BT10-042.yaml` | Permanent-subject predicate. True when the candidate currently has any Security Attack delta, whether from printed/granted `<Security A. +/-N>` keywords, temporary `SecurityAttackChange` modifiers, or formula-driven security-attack auras. |
| `in_event_discarded_cards` | `bool?` | 1 | rare | `bt24/BT24-007.yaml` | Card-subject predicate for `on_discard_hand` clauses: true when the candidate card is one of the cards the triggering effect just trashed from the hand ("you may play 1 of THEM" â€” BT24-007 Tsunomon; DCGO `GetDiscardedCardsFromHashtable`). Combine with a `zone: [trash]` selection. Always false outside an `on_discard_hand` firing. G-ENGINE-DISCARDED-HAND-CARDS. |
| `in_phase` | `TurnPhaseSpec?` | 6 |  | `bt2/BT2-002.yaml` | Game-level phase gate: true when the game's effective turn phase (unwrapping selection/combat interrupt sub-phases) matches the specified turn phase (e.g. `in_phase: main` for BT2-002/021/028/032, `in_phase: unsuspend` for BT2-004). |
| `in_text_contains` | `str?` | 157 |  | `ad1/AD1-001.yaml` | Whole-card "[X] in its text" scan â€” the broad DCGO `CardSource.HasText` surface (`CardSource.cs`). Unlike `effect_text_contains` (which scans ONLY effect / inherited / security text of the top card), this scans the card's **name**, **also-treated-as aliases**, **DigiXros aliases**, **traits (the Type line, incl. Rule-granted traits)**, and **all printed text** (effect / inherited / security, plus both dual faces). Case- insensitive substring. Required for the official ruling that "[X] in its text refers to a card that contains the text or icon in its name, traits, effects, inherited effects, (Rule), digivolution requirements, DNA digivolution, DigiXros requirements, burst digivolve, App Fusion, Link, or Assembly requirements" â€” the structured requirement strings the CardData model carries live inside the printed text, and the trait line is scanned directly. Concrete regression: the [Three Musketeers]-TRAIT cards (BT6-017 MagnaKidmon, BT6-065 Gundramon, ST14-09 BeelStarmon) carry that trait but NOT the literal string in effect text â€” `effect_text_contains` misses them; `in_text_contains` matches via the trait scan. Driver family: BT21-098 Ragnarok Cannon ("[Vemmon] in its text"), 12 store-champs cards. G-DSL-IN-TEXT-CONTAINS. |
| `is_bottom_source` | `bool?` | 0 | unused | — | Source-subject predicate. Matches whether the source sits at `card_sources` index 0 (the bottom of the digivolution stack). Only meaningful when the predicate subject is a digivolution-stack source (e.g. inside a `select_own_sources` filter). |
| `is_cost_target_permanent` | `bool?` | 1 | rare | `bt21/BT21-088.yaml` | True when the evaluated permanent subject IS one of the permanents currently being digivolved during a `BeforePayCost` reducer payment (`BT21-088` Tagiru Akashi). |
| `is_event_host` | `bool?` | 3 |  | `bd02/BD02-01.yaml` | Subject-permanent gate: true when the evaluated permanent IS the triggering event's host (its top card equals `TriggerContext.event_host_card`; card-handle identity survives the battle-area compaction a `<Delay>` self-trash causes). Used as a `link_cards` `host_filter` for "â€¦ to 1 of THOSE Digimon" (EX10-070). G-DSL-ON-LINK-CARD-TRASHED-DELAY. |
| `is_face_down` | `bool?` | 6 |  | `ex9/EX9-011.yaml` | Source-subject predicate (Tamer face-down stash). Matches `CardSource.face_down`. Only meaningful when the predicate subject is a digivolution-stack source (e.g. inside a `select_own_sources` filter). |
| `is_source_card` | `bool?` | 7 |  | `bt12/BT12-089.yaml` | `is_source_card: true` -- the subject CARD must BE the effect's own source card (the card-subject mirror of `is_source`, which only reads permanent subjects). A battle-area stack is addressed by its top card, so a Tamer's own card is `is_source_card` while another copy of the same Tamer in play or in the trash is not. Lets a `select_zone_cards` pick range over "this Tamer" together with other zones' cards (BT17-080 Takato Matsuki: "by placing this Tamer and 1 [Growlmon] and 1 [WarGrowlmon] from your trash as ... digivolution cards"). G-DSL-IS-SOURCE-CARD. |
| `is_source_permanent` | `bool?` | 35 |  | `bt1/BT1-034.yaml` | True when the subject permanent IS the effect's source permanent (the carrier/host). Lets `kind: flood_gate` / `kind: aura` target `self` â€” install a modifier on the carrier itself instead of scanning the whole board with an aux self-identity predicate. Pair with `scope: both` so the carrier resolves to the active top (face_up) AND the host of the digivolution stack (inherited). (BT24-062 attack-target lock.) |
| `is_suspended` | `bool?` | 83 |  | `ad1/AD1-012.yaml` |  |
| `is_unsuspended` | `bool?` | 50 |  | `bt10/BT10-048.yaml` |  |
| `kind` | `CardKind?` | 2456 |  | `_examples/AD1-025.yaml` |  |
| `level` | `MetricComparators?` | 1890 |  | `_examples/AD1-025.yaml` | Canonical uniform comparator for level (unify-dsl-scalar-and-comparators Â§2.4) and the trigger-event card's level (Â§2.2). NOTE: `eq` is literal-only here (the compiled `_eq` is `u8`); `lte`/`gte` are formula-capable. Lowered byte-identically into `level_*` / `event_target_level_*`. Legacy flat keys still parse. |
| `level_eq` | `i32?` | 1440 |  | `_examples/AD1-025.yaml` |  |
| `level_eq_binding` | `str?` | 4 |  | `bt17/BT17-078.yaml` |  |
| `level_gte` | `DpConstraint?` | 48 |  | `_examples/EX6-072.yaml` |  |
| `level_gte_binding` | `str?` | 0 | unused | — | Card/permanent-subject leaf: the subject's level must be `>=` the literal value bound to `binding`. Sibling of `level_eq_binding` / `level_lte_binding`. |
| `level_lte` | `DpConstraint?` | 229 |  | `ad1/AD1-014.yaml` |  |
| `level_lte_binding` | `str?` | 1 | rare | `ex10/EX10-055.yaml` | Card/permanent-subject leaf: the subject's level must be `<=` the literal value bound to `binding`. Sibling of `level_eq_binding` (which tests equality). Driver: BT8-107 â€” "delete 1 opponent Digimon with a level less than or equal to the deleted Digimon's level" (the deleted Digimon's level captured into a literal binding). |
| `level_sum_gte` | `CountAggregate?` | 1 | rare | `bt25/BT25-077.yaml` | Board stat aggregate: the summed level of every permanent matching `filter` (zone defaults to the battle area, owner to `you`; use `owner: any` for both players) is `>= n`. Permanents without a level (Tamers, Options) contribute 0. YAML: `level_sum_gte: { filter: { owner: any, kind: digimon }, n: 12 }`. BT25-077 Bacchusmon: "if there are 12 or more levels' total worth of Digimon". G-DSL-BOARD-LEVEL-SUM. |
| `link_requirement_met_by_self` | `bool?` | 1 | rare | `bt25/BT25-052.yaml` | Card-subject leaf: the subject card has a [Link] requirement that this effect's own permanent meets, so the card could link to it (Q4533; CR 4.3 17-1-3-2-7, the same test as the link rule check, `Game::link_card_qualifies_for`). The link COST is ignored: DCGO `CanLinkToTargetPermanent(permanent, payCost: false)`, the offer gate of a [Main] such as Logimon (BT25-052)'s, whose body then checks the payment. False with no source permanent. Printed information: a face-down card never meets it (CR 4.3 4-7-9). G-DSL-LINK-REQUIREMENT-MET-BY-SELF. |
| `name_contains` | `str?` | 362 |  | `_examples/AD1-025.yaml` |  |
| `name_in` | `[str]?` | 25 |  | `ad1/AD1-005.yaml` |  |
| `name_is` | `str?` | 592 |  | `_examples/AD1-025.yaml` |  |
| `name_matches_binding` | `str?` | 1 | rare | `bt1/BT1-084.yaml` | Name sibling of `color_matches_binding`: true when the candidate shares >=1 card name (printed name or "also treated as" alias) with the bound permanent's top card or bound card (e.g. BT1-084 Omnimon). |
| `name_matches_returned_card` | `bool?` | 1 | rare | `bt13/BT13-092.yaml` | Name sibling of `color_matches_returned_card`: true when the candidate shares >=1 card name (printed name or "also treated as" alias; a field permanent uses its synthesized top-card names) with ANY card recorded in this effect's `returned_to_deck` result log. Models "delete all of your opponent's Digimon with the same name as that card" after a trash -> deck-bottom return (DCGO `TopCard.HasSameCardName(returnedCard)`). G-DSL-NAME-MATCHES-RETURNED-CARD (driver BT13-092). |
| `name_matches_source` | `bool?` | 2 | rare | `bt2/BT2-006.yaml` | True when the candidate shares >=1 card name with the effect SOURCE (carrier) permanent's top card -- DCGO `permanent.TopCard.HasSameCardName(card.PermanentOfThisCard().TopCard)`. Models "[Your Turn] All of your other Digimon with the same name as this Digimon gain <Rush>" (BT5-063 Kurisarimon) and its siblings (BT2-053 / BT2-059 / EX1-044 / EX1-046 / EX1-051 / P-045). The carrier is whatever Digimon currently holds the inherited effect, so the comparison is against that permanent's own top card names (printed name + aliases), never a literal. Authored as `name_matches_source: true`; pair with `other: true` for "other Digimon". |
| `name_not_in_binding` | `str?` | 1 | rare | `bt26/BT26-086.yaml` | Card subject: true when the card shares NO card name with any card in the named `CardList` binding (an absent binding â‡’ true â€” nothing chosen yet). Models "N cards with different names" across a multi-pick loop (BT26-086 Dantemon "link up to 7 [Appmon] trait cards with different names", DCGO `CanTargetCondition_ByPreSelecetedList` + `EqualsCardName`). Pair with the loop step's `bind_as`. |
| `name_not_shared_by_field_digimon` | `PlayerRefSelector?` | 1 | rare | `bt23/BT23-013.yaml` | Card-subject leaf: true when NO battle-area Digimon belonging to the scoped player shares the candidate card's name. Models the printed "This effect can't play cards with the same names as any of your Digimon" exclusion on the Jesmon family (BT23-013) â€” applied as a filter on a `select_union_zone` (hand+trash) play candidate set so the in-play names are masked out, never auto-picked. G-UNION-HAND-TRASH-NAME-EXCLUSION (Phase 2 Track J Task S2.2). |
| `name_not_shared_by_field_tamer` | `PlayerRefSelector?` | 3 |  | `bt24/BT24-034.yaml` | Card-subject leaf: true when NO battle-area Tamer belonging to the scoped player shares the candidate card's name. |
| `of_permanent` | `str?` | 69 |  | `_examples/BT20-083.yaml` |  |
| `owner_can_add_security` | `bool?` | 6 |  | `bt18/BT18-034.yaml` | Permanent-subject leaf: the OWNER of the permanent's top card can have security cards added by effects (no `CannotAddSecurityByEffect` on that player). Use it to filter out a cost body that can't be placed in its owner's security (§3-1-3-8): choosing it would make the optional processing condition impossible, so it can't be chosen (§15-7-4). Driver BT24-040 Venusmon. |
| `play_cost` | `MetricComparators?` | 2 | rare | `ex7/EX7-008.yaml` | Canonical uniform comparators for the identity metrics that the legacy flat surface left without an `_eq` operator (unify-dsl-scalar-and-comparators Â§2.4). `play_cost: { op: eq, value: 3 }`, ranges via a list, etc. Lowered byte-identically into the `<metric>_eq`/`_lte`/`_gte` compiled fields (the `_eq` compiled slots are new). Legacy `<metric>_lte`/`_gte` keys still parse. |
| `play_cost_eq_binding` | `PlayCostBindingPredicate?` | 2 | rare | `bt15/BT15-058.yaml` | Candidate-card play-cost comparator relative to a bound/event permanent's play cost, with an integer offset: `{ binding: replacement_subject\|event_target\|<name>, offset, op }`. The candidate matches when `candidate.play_cost OP (subject.play_cost + offset)`. Mirrors `level_eq_binding` resolution but for play cost and with a comparator + offset. Driver: BT19-099 â€” "play 1 [Wicked God] Digimon with a play cost 1 higher than that [leaving] Digimon". G-DSL-COST-RELATIVE-TO-EVENT-SUBJECT. |
| `play_cost_gte` | `DpConstraint?` | 15 |  | `bt13/BT13-075.yaml` |  |
| `play_cost_lte` | `DpConstraint?` | 140 |  | `ad1/AD1-018.yaml` |  |
| `play_or_use_cost_lte` | `DpConstraint?` | 14 |  | `bt19/BT19-036.yaml` | Card-subject leaf (G-PLAY-OR-USE-COST-LTE): true when the larger of the candidate's *play* cost (Digimon / Tamer) and *use* cost (Option / the Option face of a Dual) is at most this threshold. Mirrors DCGO `CardSource.GetCostItself <= N` over a "play or use 1 ... card with a play or use cost of N or less" hand filter (ST24-06 RizeGreymon). For a pure Option the play and use costs coincide; for a Dual it compares the max of both faces; for a Digimon / Tamer it is exactly `play_cost`. |
| `played_by_decode` | `bool?` | 1 | rare | `ex11/EX11-058.yaml` | True iff the observed play event was caused by `<Decode>` (EX11-058). |
| `played_by_effect` | `bool?` | 3 |  | `bt24/BT24-023.yaml` | True when the permanent carrying this effect was played by an effect (`PlaySource::ByEffect`) â€” read at the OnPlay firing. Models BT25-080's "if played by an effect, â€¦" main-clause tail. G-ENGINE-ON-DISCARD-HAND. |
| `printed_keyword` | `str?` | 7 |  | `bt27/BT27-063.yaml` | Card-scope "has <Keyword>" test against the candidate card's PRINTED face-up keyword line â€” the innate keywords parsed from its `effect_text` only (not inherited / security text, not granted modifiers). Mirrors DCGO `CardSource.HasBlocker` (`BlockerClass`, `!IsInheritedEffect && !IsSecurityEffect`). Distinct from `has_keyword`, which reads a battle-area permanent's live keywords. Drives EX13-062 Craniamon's Assembly "all black w/ï¼œBlockerï¼ž". G-DSL-PREDICATE-PRINTED-KEYWORD. |
| `rules_text_contains` | `str?` | 12 |  | `bt12/BT12-006.yaml` | True when the carrier Digimon's printed rules text (effect_text + inherited_text + security_text of the top card) contains the given substring (case-insensitive). Evaluated against the subject permanent in an inherited-aura `while_condition` context. Card driver: BT16-055 Namakemon â€” "[All Turns] While this Digimon has [Pulsemon] in its text, it gets +1000 DP." PUPPETS-G025. |
| `security_was_face_up` | `bool?` | 4 |  | `ex10/EX10-012.yaml` |  |
| `stack_size` | `MetricComparators?` | 0 | unused | — |  |
| `stack_size_gte` | `DpConstraint?` | 15 |  | `bt1/BT1-085.yaml` |  |
| `stack_size_lte` | `DpConstraint?` | 9 |  | `bt1/BT1-041.yaml` |  |
| `this_card_can_digivolve_onto` | `ThisCardDigivolvePredicate?` | 8 |  | `bt15/BT15-081.yaml` | Permanent-subject leaf: THIS card (the effect's own card, wherever it is: hand for a `[Hand] [Main]`, trash for a `{Trash}` effect) can digivolve onto the subject permanent through the consuming `effect_initiated_digivolve { from_hand: self \| source: self, cost, ignore_level \| ignore_requirements }`: the same route set, the "can't digivolve" / "can't digivolve by effects" prohibitions, and the payment at `cost` (CR 4.3 1-3-11-1; 1-4-2-2). DCGO gates the activation and the target pick on `card.CanPlayCardTargetFrame( permanent.PermanentFrame, payCost, ..., fixedCost, ignore)` (BT22_013.cs:50-68, BT22_026.cs:43-60, P_250.cs:54-59, BT20_084.cs:76-90), which onto a Digimon checks only the route and the prohibitions (`CanEvolve`, CardSource.cs:1166); its memory check runs for an empty frame only (CardSource.cs:1150-1162), so the payment half is a KNOWN DCGO DIVERGENCE (rules over DCGO). Author it where the printed text makes the digivolve the whole effect; a "By placing ..., it digivolves" effect can be activated even when the digivolve can't happen (CR 4.3 15-7-5). G-DSL-THIS-CARD-CAN-DIGIVOLVE-ONTO. |
| `trait_contains` | `str?` | 61 |  | `_examples/BT11-042.yaml` | Substring sibling of `trait_has`. Matches when ANY of the subject's traits CONTAINS this token (case-insensitive substring), mirroring DCGO `CardSource.ContainsTraits`. `trait_has` is an EXACT case-insensitive match; `trait_contains` is the substring reading demanded by printed text of the form "[Dragon], [saur] or [Ceratopsian] in any of its traits" â€” where e.g. `saur` only ever appears inside `Dinosaur` / `Plesiosaur` and `Dragon` mostly inside `Dragonkin` / `Dark Dragon`. Threaded identically to `trait_has`, including synth-identity / `ChangeTraits` overlay visibility. G-DSL-TRAIT-CONTAINS-SUBSTRING. Driver: EX3-014 Dorbickmon. |
| `trait_has` | `str?` | 1095 |  | `_examples/BT12-112.yaml` |  |
| `trashed_hand_card_matching` | `PredicateSpec?` | 2 | rare | `ex5/EX5-069.yaml` | Filtered variant of `effect_trashed_any_hand_card`: true when at least one hand card trashed by THIS effect satisfies the inner card-shape predicate (evaluated as a `Card` subject against each recorded card identity â€” zone-agnostic, so it reads the card now sitting in the trash). Driver P-212 Asuna Shiroki â€” "<Draw 1> and trash 1 card in your hand. If this effect trashed a card with the [Three Musketeers] or [TS] trait, delete 1 of your opponent's level 3 Digimon." Example: `trashed_hand_card_matching: { any_of: [{ trait_has: TS }] }`. G-DSL-EFFECT-TRASHED-HAND-CARD. |
| `trashed_source_card_id_is` | `str?` | 26 |  | `bt10/BT10-072.yaml` |  |
| `trashed_source_trait_has` | `str?` | 0 | unused | — |  |
| `would_link_card_trait_any_of` | `[str]?` | 2 | rare | `bt25/BT25-004.yaml` | True when the card about to link in the active `WhenWouldLink` window (the standing-Digimon link subject) carries AT LEAST ONE of the listed traits. Used by a host-side `when_would_link_to_this` reducer to gate on the linking card's traits â€” "when a [Social]/[Tool]/[Game] trait card would link to this Digimon" (Gap 5 â€” BT25-004 / BT25-045). `None` outside a standing-link `WhenWouldLink` window. |

#### Replacement payload — 3 (0 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `replacement_cause` | `ReplacementCauseSpec?` | 110 |  | `ad1/AD1-003.yaml` |  |
| `replacement_source_is_opponent` | `bool?` | 1 | rare | `bt21/BT21-022.yaml` |  |
| `replacement_subject_is_mine` | `bool?` | 77 |  | `ad1/AD1-003.yaml` |  |

#### Source-relative — 21 (2 unused)

| key | arg | uses | tag | fixture | description |
|-----|-----|------|-----|---------|-------------|
| `battle_opponent_no_sources` | `bool?` | 1 | rare | `st2/ST2-01.yaml` | True when this effect's carrier is currently battling an opposing Digimon with zero digivolution source cards. Used by inherited battle-only auras such as ST2-01 Tsunomon. |
| `host_kind_is` | `CardKind?` | 15 |  | `bt13/BT13-096.yaml` | Source-subject predicate. Matches the `CardKind` of the host permanent's top card (e.g. `tamer` for a source stashed under a Tamer). Only meaningful when the predicate subject is a digivolution-stack source (e.g. inside a `select_own_sources` filter). |
| `host_permanent_trait_has` | `str?` | 15 |  | `bt21/BT21-055.yaml` |  |
| `self_color_count_gte` | `i32?` | 17 |  | `bt11/BT11-064.yaml` |  |
| `self_color_count_lte` | `i32?` | 6 |  | `bt16/BT16-031.yaml` | Ceiling twin of `self_color_count_gte`: the card / permanent has AT MOST this many distinct colors. Pairs with the floor inside an `any_of` to express "not exactly N colors" â€” BT25-084 Titamon's "[Digivolve] [Titamon] w/o 3 colors" (DCGO `CardColors.Count != 3`): `any_of: [{ self_color_count_lte: 2 }, { self_color_count_gte: 4 }]`. G-DSL-SELF-COLOR-COUNT-LTE. |
| `self_digivolution_contains_name` | `str?` | 0 | unused | — |  |
| `self_digivolution_sources_contain_name` | `str?` | 18 |  | `_examples/BT20-083.yaml` | Like `self_digivolution_contains_name` but scans ONLY the digivolution *source* cards beneath the carrier â€” the carrier's own top card is excluded. `self_digivolution_contains_name` calls `Permanent::contains_card_name`, which scans the top card too, so a card named "Omnimon (X Antibody)" always self-matches "Omnimon" and the negative case ("no Omnimon among the digivolution cards") is inexpressible. BT20-102 needs the sources-only scan. G-SELF-DIGIVOLUTION-CONTAINS-NAME-SOURCES-ONLY. |
| `self_digivolution_sources_trait_has` | `str?` | 8 |  | `bt10/BT10-112.yaml` | Like `self_digivolution_sources_contain_name`, but matches any digivolution source card carrying the named trait. Used by Royal Knights breeding-source effects to gate carriers that actually contain playable [Royal Knight] sources. |
| `self_same_level_source_pairs_gte` | `i32?` | 2 | rare | `ex12/EX12-032.yaml` | True when the effect carrier has at least N pairs of same-level digivolution source cards below its top card. Each pair consumes two source cards from the same level bucket (`count / 2` per level), matching the existing `same_level_pairs_in_sources` formula selector. Driver: EX12-032 WereGarurumon â€” "[When Attacking] If this Digimon's stack has 2 or more same-level cards...". |
| `self_source_count` | `SelfSourceCountPredicate?` | 68 |  | `ad1/AD1-008.yaml` | Source-relative threshold predicate â€” compares the number of the effect carrier's OWN digivolution source cards (those beneath its top card) that match `filter` against `value` under `op`. A no-subject global predicate: it does NOT inspect the candidate, it reads `ctx.source_permanent`. Reuses the same source-counting logic as the `source_stack_count` formula (`formula_eval`), so the two agree. Gates a conditional self-aura: BT21-006 Tsumemon inherited "[All Turns] This Digimon with 4 or more [Vemmon] digivolution cards gets +3000 DP" is `active_when: { self_source_count: { filter: { name_is: Vemmon }, op: gte, value: 4 } }`. DCGO `card.PermanentOfThisCard().DigivolutionCards.Count(cond) >= N`. G-DSL-SELF-SOURCE-COUNT-THRESHOLD (driver BT21-006). |
| `self_source_distinct_names_gte` | `i32?` | 1 | rare | `ex6/EX6-006.yaml` |  |
| `self_stack_same_level_count_gte` | `i32?` | 6 |  | `bt22/BT22-031.yaml` | True when the effect carrier's WHOLE stack -- its top card AND its face-up digivolution cards -- holds at least N cards of one level ("if this Digimon's stack has 2 or more same-level cards"). Unlike `self_same_level_source_pairs_gte` (source cards only, top card excluded) the top card counts: official Q&A on BT22-056 -- "a level 5 Digimon has a level 5 digivolution card". DCGO `PermanentOfThisCard().StackCards.Filter(!IsFlipped).GroupBy(Level) .Any(g => g.Count() >= N)`. Face-down cards have no characteristics (CR 4.3 4-7-9) and cards without a level never form a group. G-DSL-SELF-STACK-SAME-LEVEL-COUNT (driver BT22-056). |
| `source_count` | `SourceCountPredicate?` | 36 |  | `ad1/AD1-015.yaml` | Permanent-subject predicate. True when the candidate carries at least `at_least` digivolution SOURCE cards (the cards beneath its top card) matching the nested `filter`. Unlike `materials_count_gte` (which counts ALL sources by raw stack length), this counts only sources satisfying an arbitrary card predicate â€” the DCGO `DigivolutionCards.Count(predicate) >= N` idiom. Drives P-094 Destromon's inherited gate: "1 of your [Galacticmon]'s digivolution cards" must carry â‰¥2 [Vemmon] before the return-2-Vemmon cost is offered. The nested `filter` is evaluated against each source card (source subject), so it accepts `name_is` / `name_contains` / `trait_has` / `kind` / etc. G-DSL-SOURCE-COUNT-FILTERED. |
| `source_deleted_battle_opponent` | `bool?` | 20 |  | `bt1/BT1-077.yaml` | True when the current deletion event's target is this effect source's battle opponent and the source's carrier is still present. Used for inherited "deletes an opponent's Digimon in battle and survives" clauses. |
| `source_in_breeding` | `bool?` | 1 | rare | `bt18/BT18-086.yaml` | True when the effect's `source_permanent` is in the breeding area (unlike `in_breeding`, which tests the evaluated predicate subject; needed for cross-permanent `[Breeding]` replacements like `BT18-086`). |
| `source_is_cost_target_permanent` | `bool?` | 44 |  | `bt11/BT11-036.yaml` | True when the effect's `source_permanent` is the (or one of the) permanent(s) being digivolved by the action whose cost is being computed. Use to gate "When THIS Digimon would digivolve into â€¦" printed semantics so the observer / cost reducer only fires when its carrier permanent is actually the digivolution target. Single entry for normal digivolve; both DNA materials for DNA digivolve. Always false outside cost-calc dispatch and for effects whose `source_permanent` is `None`. G-BEFORE-PAY-COST-DIGIVOLVE-TARGET (Phase 2 Track H closure). |
| `source_is_tamer` | `bool?` | 0 | unused | — |  |
| `source_is_unsuspended` | `bool?` | 170 |  | `_examples/BT20-083.yaml` |  |
| `source_name_contains` | `str?` | 45 |  | `_examples/BT17-015.yaml` |  |
| `source_name_is` | `str?` | 11 |  | `bt17/BT17-102.yaml` | Exact-name sibling of `source_name_contains`: true when one of "this Digimon"'s names — its TOP card's rules names in the synthesized identity (printed name, "also treated as" names, and names gained from effects such as BT17-102's "gains all the names of level 3 or lower cards in its digivolution cards") — equals the value exactly. Never a substring match; digivolution cards are not read (§4-8-2). For printed "this Digimon is [X]" / "this Digimon's name is [X]" (DCGO `TopCard.EqualsCardName`). G-DSL-CARRIER-NAME-READS-DIGIVOLUTION-CARDS. |
| `source_permanent_trait_has` | `str?` | 55 |  | `ad1/AD1-013.yaml` |  |

### Timings (`when:`)

| key | uses | description |
|-----|------|-------------|
| `before_pay_cost` | 106 |  |
| `before_pay_cost_observe` | 3 | Sibling of `before_pay_cost` for observer-style triggered bodies (e.g. "[Your Turn] When this Digimon would DNA digivolve into a green Digimon card, gain 1 memory."). Fires at the same dispatch point as `before_pay_cost` but runs the clause's `process:` body instead of accumulating cost reduction. Pair with `cost_target: { ... }` predicates inside `active_when:` to gate on the digivolve-target card's traits/colors/level/name. G-BEFORE-PAY-COST-GAIN-MEMORY (Phase 2 Track H closure). |
| `counter` | 44 |  |
| `delayed` | 62 |  |
| `end_of_all_turns` | 4 | Printed "[End of All Turns]" -- the end of EITHER player's turn. As a `kind: delay` `trigger:` it is the optional every-turn-end `<Delay>` window after the placing turn (P-193). As a triggered clause's `when:` it expands to `end_of_your_turn` + `end_of_opponents_turn`. |
| `end_of_attack` | 45 |  |
| `end_of_battle` | 1 | "[All Turns] At the end of a battle, …" -- the end of the battle timing (§14-2-5): after every effect triggered by the battle (the loser's [On Deletion], `on_ally_won_battle`) has resolved. Lowers to `EffectTiming::EndOfBattle`. |
| `end_of_opponents_next_turn` | 25 |  |
| `end_of_opponents_turn` | 327 |  |
| `end_of_your_next_turn` | 12 |  |
| `end_of_your_turn` | 112 |  |
| `main` | 100 |  |
| `main_from_hand` | 330 |  |
| `main_from_trash` | 3 |  |
| `main_on_field` | 65 |  |
| `on_add_digivolution_cards` | 27 | Source-ADDED observer: an EFFECT placed one or more cards into a permanent's digivolution cards — "[Your Turn] [Once Per Turn] When your effect places a digivolution card under this Digimon, gain 1 memory" (BT7-056 Dorumon; EX7-005 Kapurimon; BT25-005 Pagumon; `when: on_add_digivolution_cards`). Lowers to `EffectTiming::OnAddDigivolutionCards`. Fires ONCE per host per placing-effect batch (rule 15-5-2; DCGO `AddDigivolutionCardsBottom` / `AddDigivolutionCardsTop` fire once per added list) and ONLY for effect-driven placement — normal / DNA digivolution, DigiXros and Assembly material consumption, and App Fusion never fire it (DCGO passes a `null` `cardEffect` on those paths and `CanTriggerOnAddDigivolutionCard` requires a non-null one). Placing a card whose own inherited effect carries this timing DOES trigger it (rule 15-5-3). Board-wide fan-out with NO forced host filter — gate scope in `trigger_if:` with `event_host_permanent_is_source: true` ("under THIS Digimon"), `event_caused_by_own_effect: true` ("one of YOUR effects"), and `event_added_card_any: { <card predicate> }` (the batch's card gate, DCGO `cardCondition` — ANY added card must match). The single-card `event_card_*` leaves are NOT populated on this timing because the event is a batch; use `event_added_card_any`. |
| `on_add_to_deck` | 4 | Deck-add observer: "[Your Turn] When your effects add to decks, …" (`when: on_add_to_deck`, BT26-001 Yokomon / BT26-015 Butenmon / BT26-060 Chronomon: Destroy Mode). Fires ONCE after an EFFECT adds ≥1 card to either player's deck (top or bottom) from outside it — a permanent / stack, trash, hand, security or digivolution card. Cards revealed from the deck and put back, and Digi-Eggs routed to the Digi-Egg deck, never fire it. Gate "your effects" with `event_caused_by_own_effect: true` in `trigger_if:`. Mirrors DCGO `OnAddLibraryAnyone` + `CanTriggerOnAddLibrary`. G-ENGINE-ON-ADD-TO-DECK. |
| `on_add_to_hand` | 9 | `[All Turns]`-style observer: an EFFECT added one or more cards to a player's hand (return-to-hand, security/trash/deck/reveal-to-hand, …). Gate the gaining player with `event_add_to_hand_player:` and effect-vs-draw with `event_is_effect_initiated:` inside `trigger_if:`. See G-ON-ADD-TO-HAND-OBSERVER. |
| `on_added_to_security` | 7 |  |
| `on_ally_attack` | 43 |  |
| `on_ally_played` | 81 |  |
| `on_ally_won_battle` | 22 | Board-wide battle-winner observer: "[All Turns] When any of your [X] Digimon win a battle, …" (`when: on_ally_won_battle`, BT25-020 Marsmon; G-DSL-BATTLE-WINNER-BOARDWIDE). Triggered by the battle (§14-2-4): rides the `BattleResult` dispatch, pending with the loser's [On Deletion] in one pool, turn player first (§15-4-3-5-1). NO forced self-filter (unlike the carrier-scoped `source_deleted_battle_opponent` idiom on `on_any_deletion`). Gate scope via `trigger_if:` — `event_winner_owner: you` (the winner's controller) and `event_winner_trait_has: <trait>` (the winner's trait). Never fires on a tie (mutual destruction — no winner) or a direct player attack. The battle qualifier ("any of your [TS] trait Digimon", "this Digimon", "deletes ... in battle": `event_winner_*`, `event_battle_deleter`, `event_battle_surviving_deleter`) is the trigger qualifier: author it in `trigger_if:`, decided when the battle triggers the effect (§15-8-3-1, §15-8-3-4; `dsl-lint` warns when a `condition` / `active_when` reads it). `condition` / `active_when` are processing conditions, read at activation. |
| `on_any_deletion` | 92 |  |
| `on_any_digimon_played` | 16 |  |
| `on_any_link` | 8 | DigiLink board-wide observer: "[Your Turn] When your Digimon get linked, …" (`when: on_any_link`). Fires for EVERY link event the engine dispatches — no forced self/host filter (unlike `when_linked` / `when_card_linked_to_this`). Gate the scope with `trigger_if:` predicates: `event_target_owner: you` (the link HOST's controller), `event_card_trait_has:` (the just-linked card's traits), and the turn with `active_when: { your_turn: true }`. Mirrors DCGO `CanTriggerWhenLinked` with a board-wide `PermanentCondition` (BT21-084 / BT21-101 / P-217 / P-241). G-DSL-WHEN-ANY-OWN-DIGIMON-LINKED. |
| `on_attack` | 2 |  |
| `on_attack_target_change` | 20 |  |
| `on_block` | 4 |  |
| `on_check_face_up_security` | 3 |  |
| `on_deletion` | 216 |  |
| `on_digivolution_card_trashed` | 47 |  |
| `on_digivolve` | 76 |  |
| `on_digixros` | 0 |  |
| `on_discard_deck` | 10 | This physical card was trashed from the deck by an effect. |
| `on_discard_hand` | 26 | Hand-discard observer: "[All Turns] When your hand is trashed from, …" (`when: on_discard_hand`, BT25-080/084; ST16-14; G-ENGINE-ON-DISCARD-HAND). Fires ONCE after an EFFECT trashes ≥1 card from a player's hand (a draw, mulligan, or rule discard never fires it). Gate with `event_discard_player: you` ("your hand", BT25-080/084) and, for own-effect-only ("one of YOUR effects", ST16-14 Matt Ishida), `event_caused_by_own_effect: true`. |
| `on_discard_security` | 15 |  |
| `on_dna_digivolve` | 5 |  |
| `on_enter_field_anyone` | 42 |  |
| `on_face_up_security_increased` | 1 |  |
| `on_hatch` | 1 |  |
| `on_leave_field` | 2 |  |
| `on_link_card_trashed` | 1 | Board-wide observer: "When effects trash any of your Digimon's link cards" (`when:` / delay `trigger: on_link_card_trashed`). Rides `EffectTiming::OnLinkedCardTrashed` (DCGO `OnLinkCardDiscarded`). The effect-initiated trash path carries the host (`event_host_card` / `event_host_permanent`), the trashed card (`event_card`) and the cause; gate with `event_host_is_own_digimon` / `event_is_effect_initiated`, and restrict a follow-up link to "those Digimon" with `link_cards` `host_filter: { is_event_host: true }` (EX10-070). G-DSL-ON-LINK-CARD-TRASHED-DELAY. |
| `on_lose_security` | 7 |  |
| `on_move` | 41 |  |
| `on_opponent_attack` | 44 |  |
| `on_opponent_security_removed` | 32 |  |
| `on_option_placed` | 2 |  |
| `on_option_trashed` | 2 |  |
| `on_own_security_removed` | 35 |  |
| `on_place_security` | 0 |  |
| `on_play` | 830 |  |
| `on_security` | 583 |  |
| `on_security_check` | 2 |  |
| `on_source_returned_to_deck_bottom` | 2 | `[All Turns]`-style observer: a digivolution source was RETURNED to the bottom of a player's deck (not trashed) — "when any [Vemmon] return to the bottom of the deck from this Digimon's digivolution cards" (BT21-058, BT18-065). Gate host-scope with `trigger_if: { event_host_permanent_is_source: true }` and the returned card's name with `event_card_name_contains:`. Distinct from `on_digivolution_card_trashed`. G-ENGINE-DIGIVOLUTION-CARD-RETURNED-TO-DECK-BOTTOM. |
| `on_suspend` | 94 |  |
| `on_top_card_trashed` | 2 | `[All Turns]`-style observer: the TOP stacked card of a Digimon was trashed -- "When the top stacked card of any of your [Armor Form] trait Digimon is trashed" (BT21-094). Fired ONCE per <De-Digivolve> instance with every card it trashed (§16-12-1 / §16-12-5: the cards are trashed starting with the top card, all at the same time) and by <Armor Purge> (§16-19) -- DCGO `EffectTiming.WhenTopCardTrashed`. Distinct from `on_digivolution_card_trashed`: a top card is not a digivolution card (§4-8-1), so those observers do NOT see these trashes. The host rides on the trigger context (`event_host_*` leaves, e.g. `event_host_is_own_digimon`). Lowers to `EffectTiming::OnTopCardTrashed`. G-DSL-TOP-CARD-TRASHED-TIMING. |
| `on_unsuspend` | 21 |  |
| `on_use_option` | 12 | `when: on_use_option` — board-wide observer that fires when ANY player uses an Option card (engine `EffectTiming::OnUseOption`, dispatched to every battle-area permanent of BOTH players after the use cost is paid and AFTER the Option's own [Main] body has fully resolved — DCGO `UseOptionClass.UseOption` STACKS the `OnUseOption` skill infos and runs `OptionSkill` inline, and the official BT3-096 Q&A reads "It can be activated after activating the used Option card's [Main] effect"). The engine defers the observers via `Game::on_use_option_armed` / `fire_on_use_option_observers` (`OptionResolutionPhase::OnUseOptionDrain`) so a body that parks a selection or claims `pending_option` still fires them exactly once. Printed shapes: "[All Turns] When a player uses an Option card, …" (BT3-096 Mimi Tachikawa) and "[Your Turn] When you use [TS] trait Option cards, …" (BT25-091 Monica Simmons). Scope the actor with `active_when:` (`your_turn` / `all_turns`). G-DSL-ON-USE-OPTION-TIMING. |
| `start_of_opponents_main_phase` | 2 | Start of the opposing player's Main phase (after breeding). |
| `start_of_opponents_turn` | 1 |  |
| `start_of_your_main_phase` | 193 |  |
| `start_of_your_turn` | 91 |  |
| `until_next_unsuspend` | 0 |  |
| `when_attacking` | 520 |  |
| `when_card_linked_to_this` | 18 | DigiLink host-side: "[When Linked] when a card gets linked **to this Digimon**" (`when: when_card_linked_to_this`). The effect lives on the HOST (a face-up `scope`), not on the linked card. Lowers to `OnLink` + a host self-filter (`event_permanent == source_permanent`) so it fires once for the host the card actually attached to and not for a sibling host. Mirrors DCGO `CardEffectCommons.CanTriggerWhenLinked`. |
| `when_digivolving` | 850 |  |
| `when_linked` | 27 | DigiLink Shape-B: "when this Digimon gets linked" (`when: when_linked`). Use on a `scope: linked` effect; lowers to `OnLink` + a self-filter. |
| `when_would_link_to_this` | 2 | DigiLink host-side pre-link **replacement**: "when a card **would** link **to this Digimon**" (`when: when_would_link_to_this`). The effect lives on the HOST (a face-up `scope`). Lowers to a `WhenWouldLink` REPLACEMENT effect (not a triggered observer) + a host self-filter (`pending_link_host() == source_permanent`) so it fires only while the linking card is attaching to THIS permanent. Pair with an `optional` clause + a `reduce_link_cost` step to express "you may reduce the cost" (Gap 5 — BT25-004 Tapmon / BT25-045 Onmon). Filter the would-link card's traits via `active_when: { would_link_card_trait_any_of: [...] }`. |

### Declarative kinds (`kind:`)

| key | uses | description |
|-----|------|-------------|
| `ace_overflow` | 35 |  |
| `alt_path_registration` | 6 |  |
| `aura` | 416 |  |
| `cost_reduction` | 147 |  |
| `delay` | 108 |  |
| `flood_gate` | 80 |  |
| `grant_keyword` | 817 |  |
| `link_condition` | 35 |  |
| `link_requirement` | 11 |  |
| `partition` | 15 |  |
| `raw_rust` | 14 |  |
| `replacement` | 200 |  |
| `succession` | 7 |  |
| `use_cost_increase` | 2 |  |

<!-- END GENERATED:dsl-vocab -->
