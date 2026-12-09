//! BT21-088 Tagiru Akashi — Tamer, Purple/Red, Cost 4. Traits: Hunter, Hero.
//!
//! # Printed card text (data/card_official.json & data/cards.json)
//!
//! [Start of Your Main Phase] By placing 1 Digimon card with ＜Save＞ in its
//! text or the [Hero] trait from your hand under this Tamer, ＜Draw 1＞ and
//! gain 1 memory.
//! [Your Turn] When any of your Digimon would digivolve into a Digimon card
//! with ＜Save＞ in its text or the [Hero] trait, by suspending this Tamer and
//! placing 1 card from under your Tamers as any of their bottom digivolution
//! card, reduce the digivolution cost by 1.
//! [Security] Play this card without paying the cost.
//!
//! # DCGO C# reference
//! DCGO/Assets/Scripts/CardEffect/BT21/Purple/BT21_088.cs

use digimon_dsl::compiled::{CompiledClause, CompiledDeclarativeClause};
use digimon_engine::action::space::{HAND_EFFECT_START, PASS, PLAY_HAND_START};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::card_source::CardSource;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, PlaySource, PlayerId};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::SelectionKind;

const CARD_ID: &str = "BT21-088";

fn digimon(
    id: &str,
    level: u8,
    traits: &[&str],
    effect_text: &str,
    requirement_text: &str,
    evo_cost: u16,
) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c.effect_text = effect_text.to_string();
    c.requirement_text = requirement_text.to_string();
    if level >= 3 {
        c.evo_costs = vec![EvoCost {
            level: level - 1,
            card_color: CardColor::Purple as u8,
            memory_cost: evo_cost,
        }];
    }
    c
}

fn tamer(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT21-088 compiles")
        .add_card(digimon("LV2-EGG", 2, &[], "", "", 0))
        .add_card(digimon("BASE-LV3", 3, &[], "", "", 0))
        .add_card(digimon("OTHER-LV3", 3, &[], "", "", 0))
        .add_card(digimon("HERO-LV4", 4, &["Hero"], "", "", 3))
        .add_card(digimon(
            "SAVE-LV4",
            4,
            &["Dragon"],
            "[On Deletion] ＜Save＞",
            "",
            3,
        ))
        .add_card(digimon(
            "SAVE-REQ-LV4",
            4,
            &["Dragon"],
            "",
            "[Digivolve] Lv.3 w/＜Save＞ in text: Cost 3",
            3,
        ))
        .add_card(digimon("PLAIN-LV4", 4, &["Beast"], "", "", 3))
        .add_card(digimon("STASH-CARD", 3, &[], "", "", 0))
        .add_card(tamer("HERO-TAMER", &["Hero"]))
        .add_card(tamer("ALLY-TAMER", &["Hunter"]))
        .add_card(digimon("FILLER", 3, &[], "", "", 0))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

fn push_hand(r: &mut DebugRunner, p: PlayerId, card_id: &str) -> usize {
    let idx = r
        .game
        .card_data
        .iter()
        .position(|c| c.card_id == card_id)
        .unwrap();
    let next = r.game.next_card_index();
    r.game.players[p as usize]
        .hand
        .push(CardSource::new(idx, p, next));
    r.game.players[p as usize].hand.len() - 1
}

fn hand_index(r: &DebugRunner, p: PlayerId, card_id: &str) -> usize {
    r.game.players[p as usize]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == card_id)
        .unwrap_or_else(|| panic!("{card_id} must be in P{p}'s hand"))
}

fn stack_ids(r: &DebugRunner, h: PermanentHandle) -> Vec<String> {
    r.game.players[h.player as usize].battle_area[h.index as usize]
        .card_sources
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect()
}

fn suspended(r: &DebugRunner, h: PermanentHandle) -> bool {
    r.game.players[h.player as usize].battle_area[h.index as usize].is_suspended
}

fn field_top_ids(r: &DebugRunner, p: PlayerId) -> Vec<String> {
    r.game.players[p as usize]
        .battle_area
        .iter()
        .map(|perm| perm.top_card().card_id(&r.game.card_data).to_string())
        .collect()
}

fn resolve_hand_pick(r: &mut DebugRunner, p: PlayerId, card_id: &str) {
    let view = r
        .pending_selection_view()
        .expect("expected pending hand selection");
    assert_eq!(view.kind, SelectionKind::Hand);
    let slot = hand_index(r, p, card_id) as u16;
    let action = [PLAY_HAND_START + slot, HAND_EFFECT_START + slot]
        .into_iter()
        .find(|a| view.valid_action_ids.contains(a))
        .unwrap_or_else(|| panic!("{card_id} must be offered in hand prompt: {view:?}"));
    r.execute_action(p, action).expect("pick hand card");
}

// ─── Structure ───────────────────────────────────────────────────────────────

#[test]
fn bt21_088_metadata_and_cost_reduction_shape() {
    let r = builder().memory(0).start();
    let c = r.compiled_card(CARD_ID).expect("compiled BT21-088");
    assert_eq!(c.name, "Tagiru Akashi");
    assert_eq!(c.cost, Some(4));
    assert!(c.traits.iter().any(|t| t == "Hunter"));
    assert!(c.traits.iter().any(|t| t == "Hero"));

    let cr = c.effects.iter().find_map(|cl| match cl {
        CompiledClause::Declarative(CompiledDeclarativeClause::CostReduction {
            optional,
            once_per_turn,
            ..
        }) => Some((*optional, *once_per_turn)),
        _ => None,
    });
    assert_eq!(cr, Some((true, false)), "optional, not once per turn");
}

// ─── Clause 1: [Start of Your Main Phase] ───────────────────────────────────

#[test]
fn bt21_088_start_main_places_hero_digimon_under_self_draws_1_and_gains_1_memory() {
    let mut r = builder()
        .hand(0, &["HERO-LV4", "HERO-TAMER", "PLAIN-LV4"])
        .memory(2)
        .start();
    r.set_first_player(0);
    let tagiru = r.place_on_field(0, CARD_ID, Some(0));
    let deck_before = r.deck_size(0);
    let mem_before = r.memory();

    r.game.enter_main_phase();

    let view = r
        .pending_selection_view()
        .expect("BT21-088 should offer optional hand placement");
    assert_eq!(view.kind, SelectionKind::Hand);
    assert!(view.is_optional, "placement cost is optional");
    // Only HERO-LV4 is legal; HERO-TAMER (not Digimon) and PLAIN-LV4 must be excluded.
    let non_pass: Vec<u16> = view
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(
        non_pass.len(),
        1,
        "only the [Hero] Digimon should be selectable; view={view:?}"
    );

    resolve_hand_pick(&mut r, 0, "HERO-LV4");
    r.auto_resolve().expect("finish start-main effect");

    assert_eq!(
        stack_ids(&r, tagiru),
        vec!["HERO-LV4".to_string(), CARD_ID.to_string()],
        "HERO-LV4 placed under Tagiru"
    );
    assert_eq!(r.deck_size(0), deck_before - 1, "drew 1");
    assert_eq!(r.memory(), mem_before + 1, "gained 1 memory");
}

#[test]
fn bt21_088_start_main_accepts_save_in_text_including_requirement_text() {
    let mut r = builder()
        .hand(0, &["SAVE-LV4", "SAVE-REQ-LV4", "PLAIN-LV4"])
        .memory(1)
        .start();
    r.set_first_player(0);
    let tagiru = r.place_on_field(0, CARD_ID, Some(0));
    let deck_before = r.deck_size(0);

    r.game.enter_main_phase();

    let view = r
        .pending_selection_view()
        .expect("both <Save>-in-text Digimon should be selectable");
    let non_pass: Vec<u16> = view
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(
        non_pass.len(),
        2,
        "SAVE-LV4 and SAVE-REQ-LV4 must both match <Save> in text; view={view:?}"
    );

    resolve_hand_pick(&mut r, 0, "SAVE-REQ-LV4");
    r.auto_resolve().expect("finish start-main effect");

    assert_eq!(
        stack_ids(&r, tagiru),
        vec!["SAVE-REQ-LV4".to_string(), CARD_ID.to_string()]
    );
    assert_eq!(r.deck_size(0), deck_before - 1);
    assert_eq!(r.memory(), 2);
}

#[test]
fn bt21_088_start_main_declining_places_nothing_and_grants_no_reward() {
    let mut r = builder().hand(0, &["HERO-LV4"]).memory(2).start();
    r.set_first_player(0);
    let tagiru = r.place_on_field(0, CARD_ID, Some(0));
    let deck_before = r.deck_size(0);

    r.game.enter_main_phase();
    r.execute_action(0, PASS)
        .expect("decline optional placement");
    r.auto_resolve().expect("finish");

    assert_eq!(stack_ids(&r, tagiru), vec![CARD_ID.to_string()]);
    assert_eq!(r.deck_size(0), deck_before, "no draw on decline");
    assert_eq!(r.memory(), 2, "no memory gain on decline");
}

#[test]
fn bt21_088_start_main_no_matching_hand_card_does_not_prompt_or_reward() {
    let mut r = builder()
        .hand(0, &["PLAIN-LV4", "HERO-TAMER"])
        .memory(2)
        .start();
    r.set_first_player(0);
    let _tagiru = r.place_on_field(0, CARD_ID, Some(0));
    let deck_before = r.deck_size(0);

    r.game.enter_main_phase();
    assert!(
        r.pending_selection().is_none(),
        "unpayable optional cost must not install a prompt"
    );
    assert_eq!(r.deck_size(0), deck_before);
    assert_eq!(r.memory(), 2);
}

// ─── Clause 2: [Your Turn] Digivolve Cost Reduction ─────────────────────────

#[test]
fn bt21_088_digivolve_cost_reduction_suspends_moves_tamer_source_to_bottom_and_reduces_by_1() {
    let mut r = builder().memory(5).start();
    r.set_first_player(0);

    // Tagiru has no card under it; ALLY-TAMER has STASH-CARD under it.
    // This proves "from under your Tamers" works across any own Tamer, not only Tagiru.
    let tagiru = r.place_on_field(0, CARD_ID, Some(0));
    let ally_tamer = r.place_stack(0, &["STASH-CARD", "ALLY-TAMER"]);
    // Digivolving Digimon already has LV2-EGG below BASE-LV3 so we can verify
    // STASH-CARD lands at index 0 (the BOTTOM digivolution card).
    let evo_target = r.place_stack(0, &["LV2-EGG", "BASE-LV3"]);
    // Another own Digimon that is NOT being digivolved (also has a source to prove
    // Digimon sources are excluded from the Tamer-source pick, and non-target
    // Digimon are excluded from the is_cost_target_permanent pick).
    let _other_digi = r.place_stack(0, &["FILLER", "OTHER-LV3"]);

    let mem_before = r.memory();
    let hi = push_hand(&mut r, 0, "HERO-LV4");

    let done = r
        .game
        .digivolve_from_hand(0, hi, evo_target.index as usize, PlaySource::ByHand);
    assert!(!done, "optional cost reduction offer must park");
    assert!(r.pending_is_optional(), "reducer offer is optional");

    // Step 1: accept the BT21-088 cost reduction offer.
    r.accept_optional_trigger().expect("accept BT21-088");

    // Tagiru should now be suspended, and a source selection over own Tamer sources should be pending.
    assert!(suspended(&r, tagiru), "Tagiru suspended as part of cost");
    let src_view = r
        .pending_selection_view()
        .expect("source pick from under own Tamers must be pending");
    assert_eq!(
        src_view.kind,
        SelectionKind::SourceMulti {
            min: 1,
            max: 1,
            picked: 0,
        }
    );
    let src_candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        src_candidates,
        vec!["STASH-CARD".to_string()],
        "only cards under own Tamers may be offered (Digimon sources excluded)"
    );
    r.choose_prompt_card("STASH-CARD", None)
        .expect("select STASH-CARD under ALLY-TAMER");

    // Step 2: select the digivolving Digimon (is_cost_target_permanent: true).
    let perm_view = r
        .pending_selection_view()
        .expect("permanent pick for is_cost_target_permanent must be pending");
    assert_eq!(perm_view.kind, SelectionKind::OwnField);
    let perm_candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        perm_candidates,
        vec!["BASE-LV3".to_string()],
        "only the digivolving Digimon (not OTHER-LV3 or Tamers) may be offered"
    );
    r.choose_prompt_card("BASE-LV3", None)
        .expect("select digivolving Digimon");

    r.auto_resolve().expect("finish digivolve");
    r.game.drain_effect_queue();

    assert!(suspended(&r, tagiru), "Tagiru remains suspended");
    assert_eq!(
        stack_ids(&r, ally_tamer),
        vec!["ALLY-TAMER".to_string()],
        "STASH-CARD removed from under ALLY-TAMER"
    );
    assert_eq!(
        stack_ids(&r, evo_target),
        vec![
            "STASH-CARD".to_string(),
            "LV2-EGG".to_string(),
            "BASE-LV3".to_string(),
            "HERO-LV4".to_string(),
        ],
        "STASH-CARD placed as the BOTTOM digivolution card before digivolution finishes"
    );
    assert_eq!(
        r.memory(),
        mem_before - 2,
        "evo cost 3 reduced by 1 to 2"
    );
}

#[test]
fn bt21_088_digivolve_cost_reduction_matches_save_in_text_card() {
    let mut r = builder().memory(5).start();
    r.set_first_player(0);

    let tagiru = r.place_stack(0, &["STASH-CARD", CARD_ID]);
    let evo_target = r.place_on_field(0, "BASE-LV3", Some(0));
    let mem_before = r.memory();
    let hi = push_hand(&mut r, 0, "SAVE-REQ-LV4");

    let done = r
        .game
        .digivolve_from_hand(0, hi, evo_target.index as usize, PlaySource::ByHand);
    assert!(!done, "<Save>-in-text Digimon must trigger BT21-088 offer");

    r.accept_optional_trigger().expect("accept BT21-088");
    r.choose_prompt_card("STASH-CARD", None)
        .expect("pick source under Tagiru");
    r.choose_prompt_card("BASE-LV3", None)
        .expect("pick digivolving Digimon");
    r.auto_resolve().expect("finish digivolve");
    r.game.drain_effect_queue();

    assert!(suspended(&r, tagiru));
    assert_eq!(stack_ids(&r, tagiru), vec![CARD_ID.to_string()]);
    assert_eq!(
        stack_ids(&r, evo_target),
        vec![
            "STASH-CARD".to_string(),
            "BASE-LV3".to_string(),
            "SAVE-REQ-LV4".to_string(),
        ]
    );
    assert_eq!(r.memory(), mem_before - 2, "evo cost 3 reduced by 1");
}

#[test]
fn bt21_088_digivolve_cost_reduction_declining_pays_full_cost_and_keeps_state() {
    let mut r = builder().memory(5).start();
    r.set_first_player(0);

    let tagiru = r.place_stack(0, &["STASH-CARD", CARD_ID]);
    let evo_target = r.place_on_field(0, "BASE-LV3", Some(0));
    let mem_before = r.memory();
    let hi = push_hand(&mut r, 0, "HERO-LV4");

    let done = r
        .game
        .digivolve_from_hand(0, hi, evo_target.index as usize, PlaySource::ByHand);
    assert!(!done);

    r.decline_optional_trigger().expect("decline BT21-088");
    r.auto_resolve().expect("finish digivolve");
    r.game.drain_effect_queue();

    assert!(!suspended(&r, tagiru), "Tagiru stays unsuspended on decline");
    assert_eq!(
        stack_ids(&r, tagiru),
        vec!["STASH-CARD".to_string(), CARD_ID.to_string()],
        "source under Tagiru stays untouched"
    );
    assert_eq!(
        stack_ids(&r, evo_target),
        vec!["BASE-LV3".to_string(), "HERO-LV4".to_string()]
    );
    assert_eq!(r.memory(), mem_before - 3, "full evo cost 3 paid");
}

#[test]
fn bt21_088_digivolve_cost_reduction_not_offered_without_tamer_source() {
    let mut r = builder().memory(5).start();
    r.set_first_player(0);

    let tagiru = r.place_on_field(0, CARD_ID, Some(0));
    // Only a Digimon has a digivolution card; no Tamer has any card under it.
    let evo_target = r.place_stack(0, &["LV2-EGG", "BASE-LV3"]);
    let mem_before = r.memory();
    let hi = push_hand(&mut r, 0, "HERO-LV4");

    let done = r
        .game
        .digivolve_from_hand(0, hi, evo_target.index as usize, PlaySource::ByHand);
    assert!(
        done && r.pending_selection().is_none(),
        "must not offer reducer when no own Tamer has a card under it"
    );
    assert!(!suspended(&r, tagiru));
    assert_eq!(r.memory(), mem_before - 3, "full cost paid");
}

#[test]
fn bt21_088_digivolve_cost_reduction_not_offered_when_already_suspended() {
    let mut r = builder().memory(5).start();
    r.set_first_player(0);

    let tagiru = r.place_stack(0, &["STASH-CARD", CARD_ID]);
    r.game.players[0].battle_area[tagiru.index as usize].is_suspended = true;
    let evo_target = r.place_on_field(0, "BASE-LV3", Some(0));
    let mem_before = r.memory();
    let hi = push_hand(&mut r, 0, "HERO-LV4");

    let done = r
        .game
        .digivolve_from_hand(0, hi, evo_target.index as usize, PlaySource::ByHand);
    assert!(
        done && r.pending_selection().is_none(),
        "already-suspended Tagiru must not be offered"
    );
    assert_eq!(
        stack_ids(&r, tagiru),
        vec!["STASH-CARD".to_string(), CARD_ID.to_string()]
    );
    assert_eq!(r.memory(), mem_before - 3);
}

#[test]
fn bt21_088_digivolve_cost_reduction_not_offered_for_non_matching_target() {
    let mut r = builder().memory(5).start();
    r.set_first_player(0);

    let tagiru = r.place_stack(0, &["STASH-CARD", CARD_ID]);
    let evo_target = r.place_on_field(0, "BASE-LV3", Some(0));
    let mem_before = r.memory();
    let hi = push_hand(&mut r, 0, "PLAIN-LV4");

    let done = r
        .game
        .digivolve_from_hand(0, hi, evo_target.index as usize, PlaySource::ByHand);
    assert!(done && r.pending_selection().is_none());
    assert!(!suspended(&r, tagiru));
    assert_eq!(r.memory(), mem_before - 3);
}

#[test]
fn bt21_088_digivolve_cost_reduction_inactive_on_opponents_turn() {
    let mut r = builder().memory(5).start();
    r.set_first_player(0);

    let tagiru = r.place_stack(0, &["STASH-CARD", CARD_ID]);
    let evo_target = r.place_on_field(0, "BASE-LV3", Some(0));
    r.end_turn();
    assert_eq!(r.game.turn_player(), 1);
    r.game.memory = 5;
    let before = r.game.memory;
    let hi = push_hand(&mut r, 0, "HERO-LV4");

    let done = r
        .game
        .digivolve_from_hand(0, hi, evo_target.index as usize, PlaySource::ByHand);
    assert!(
        done && r.pending_selection().is_none(),
        "[Your Turn] gate must prevent activation on opponent's turn"
    );
    assert!(!suspended(&r, tagiru));
    assert_eq!((before - r.game.memory).abs(), 3, "full evo cost 3");
}

#[test]
fn bt21_088_digivolve_cost_reduction_does_not_apply_in_breeding_area() {
    let mut r = builder().memory(5).start();
    r.set_first_player(0);

    let tagiru = r.place_stack(0, &["STASH-CARD", CARD_ID]);
    r.place_in_breeding(0, "BASE-LV3");
    let mem_before = r.memory();
    let hi = push_hand(&mut r, 0, "HERO-LV4");

    let done = r
        .game
        .digivolve_from_hand_onto_breeding(0, hi, PlaySource::ByHand);
    assert!(
        done && r.pending_selection().is_none(),
        "breeding area digivolution must not trigger battle-area-only Digimon reducer"
    );
    assert!(!suspended(&r, tagiru));
    assert_eq!(r.memory(), mem_before - 3, "full evo cost 3");
}

// ─── Clause 3: [Security] ────────────────────────────────────────────────────

#[test]
fn bt21_088_security_plays_self_without_paying_cost() {
    let mut r = builder().security(0, &[CARD_ID]).memory(5).start();
    r.set_first_player(0);
    r.end_turn();
    r.game.set_memory(5);
    let attacker = r.place_on_field(1, "PLAIN-LV4", Some(0));
    let mem_before = r.memory();

    r.attack_player(attacker, 0, false);
    r.auto_resolve().expect("finish security check");
    r.game.drain_effect_queue();

    assert_eq!(r.security_count(0), 0);
    assert!(
        field_top_ids(&r, 0).contains(&CARD_ID.to_string()),
        "[Security] plays Tagiru Akashi onto P0's battle area"
    );
    assert_eq!(r.memory(), mem_before, "played without paying the cost");
}
