//! ST14-12 Rivals' Barrage — Option, Purple, Cost 7.
//!
//! Printed text (official Bandai DB — data/card_official.json & data/cards.json):
//!   When this card is trashed from your deck, you may place it in the battle area.
//!   [Main] Delete 1 of your opponent's Digimon with the highest level.
//!   [Main] ＜Delay＞ (After this card is placed, by trashing it the next turn or
//!     later, activate the effect below.)
//!   ・Return 1 purple Digimon card or Tamer card from your trash to your hand.
//!   [Security] Delete 1 of your opponent's Digimon with the highest level.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, DelayTrigger, EffectTiming, GamePhase};
use digimon_engine::permanent::{OptionState, PermanentHandle};
use digimon_engine::selection::{OptionPlayResult, TriggerSource};

const ID: &str = "ST14-12";

const MILLER_YAML: &str = r#"
card: TEST-MILLER
name: "Test Miller"
kind: digimon
level: 3
color: [purple]
cost: 3
dp: 2000
effects:
  - when: on_play
    summary: "[On Play] Trash top card of deck"
    process:
      - trash_from_top: { of: you, count: 1 }
"#;

fn digimon(id: &str, color: CardColor, level: u8) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(i32::from(level) * 1500);
    c.play_cost = u16::from(level);
    c
}

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn option_card(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Option;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 2;
    c
}

fn find_delayed_st14_12(r: &DebugRunner, player: usize) -> Option<usize> {
    r.game.players[player]
        .battle_area
        .iter()
        .position(|p| {
            p.top_card().card_id(&r.game.card_data) == ID
                && matches!(p.option_state, OptionState::Delayed { .. })
        })
}

#[test]
fn st14_12_main_deletes_highest_level_opponent_digimon_and_goes_to_trash_not_battle_area() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST14-12 YAML loads")
        .add_card(digimon("PUR-HOST", CardColor::Purple, 3))
        .add_card(digimon("OPP-LV4", CardColor::Red, 4))
        .add_card(digimon("OPP-LV6-A", CardColor::Red, 6))
        .add_card(digimon("OPP-LV6-B", CardColor::Blue, 6))
        .add_card(digimon("PAD", CardColor::Purple, 3))
        .hand(0, &[ID])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, "PUR-HOST", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV6-A", Some(0));
    r.place_on_field(1, "OPP-LV6-B", Some(0));

    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);

    // Both Lv.6 Digimon tie for highest level; Lv.4 must be excluded.
    let sel = r
        .pending_selection_view()
        .expect("highest-level delete selection");
    assert!(!sel.is_optional);
    assert_eq!(sel.valid_action_ids.len(), 2, "only the 2 Lv.6 Digimon tie for highest level");
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("delete chosen Lv.6 Digimon");

    assert_eq!(r.battle_area_size(1), 2, "1 highest-level opponent Digimon deleted");
    assert!(
        find_delayed_st14_12(&r, 0).is_none(),
        "main_places_in_battle_area: false must NOT place ST14-12 in battle area on [Main]"
    );
    assert!(
        r.game.players[0]
            .trash
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == ID),
        "ST14-12 must dispose to trash after resolving [Main]"
    );
}

#[test]
fn st14_12_milled_from_deck_places_in_battle_area_and_delay_returns_purple_digimon_or_tamer() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST14-12 YAML loads")
        .from_dsl_yaml(MILLER_YAML)
        .expect("miller helper compiles")
        .add_card(digimon("PUR-DIGI", CardColor::Purple, 4))
        .add_card(tamer("PUR-TAMER", CardColor::Purple))
        .add_card(digimon("RED-DIGI", CardColor::Red, 4))
        .add_card(option_card("PUR-OPT", CardColor::Purple))
        .add_card(digimon("PAD", CardColor::Purple, 3))
        .deck(0, &["PAD", "PAD", ID])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(1);

    let miller = r.place_on_field(0, "TEST-MILLER", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();

    // Milling ST14-12 from deck offers optional placement in the battle area.
    let place_prompt = r
        .pending_selection_view()
        .expect("milled ST14-12 must prompt to place in battle area");
    assert!(place_prompt.is_optional);
    let accept = *place_prompt
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .expect("accept action");
    r.execute_action(0, accept)
        .expect("accept placing ST14-12 in battle area");

    let delay_idx = find_delayed_st14_12(&r, 0).expect("ST14-12 seated as Delay permanent");
    assert!(matches!(
        r.game.players[0].battle_area[delay_idx].option_state,
        OptionState::Delayed {
            trigger: DelayTrigger::MainPhaseActivated,
            ..
        }
    ));
    let delay_handle = PermanentHandle {
        player: 0,
        index: delay_idx as u8,
    };

    // Cannot activate <Delay> on the placing turn.
    assert!(
        !r.game.activate_delayed_option_main(delay_handle),
        "<Delay> cannot activate on the placing turn"
    );

    // Seed trash with eligible (purple Digimon, purple Tamer) and ineligible (red Digimon, purple Option).
    r.inject_trash(0, "PUR-DIGI");
    r.inject_trash(0, "PUR-TAMER");
    r.inject_trash(0, "RED-DIGI");
    r.inject_trash(0, "PUR-OPT");

    // Advance past placing turn and activate <Delay>.
    r.set_turn(3);
    assert!(
        r.game.activate_delayed_option_main(delay_handle),
        "<Delay> must activate on a later turn"
    );
    assert!(
        find_delayed_st14_12(&r, 0).is_none(),
        "ST14-12 is trashed as cost of <Delay>"
    );

    // Only PUR-DIGI and PUR-TAMER are eligible (NOT RED-DIGI, NOT PUR-OPT, NOT ST14-12 itself).
    let trash_sel = r
        .pending_selection_view()
        .expect("trash return selection after <Delay>");
    assert!(!trash_sel.is_optional);
    assert_eq!(
        trash_sel.valid_action_ids.len(),
        2,
        "only purple Digimon and purple Tamer in trash are eligible"
    );
    r.execute_action(0, trash_sel.valid_action_ids[1])
        .expect("return selected card to hand");

    assert!(
        r.game.players[0].hand.iter().any(|c| {
            let cid = c.card_id(&r.game.card_data);
            cid == "PUR-DIGI" || cid == "PUR-TAMER"
        }),
        "selected purple Digimon or Tamer returned to hand"
    );
}

#[test]
fn st14_12_milled_from_deck_decline_keeps_card_in_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST14-12 YAML loads")
        .from_dsl_yaml(MILLER_YAML)
        .expect("miller helper compiles")
        .add_card(digimon("PAD", CardColor::Purple, 3))
        .deck(0, &["PAD", "PAD", ID])
        .deck(1, &["PAD"; 6])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let miller = r.place_on_field(0, "TEST-MILLER", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();

    let place_prompt = r
        .pending_selection_view()
        .expect("milled ST14-12 must prompt");
    assert!(place_prompt.is_optional);
    r.execute_action(0, PASS).expect("decline placement");

    assert!(find_delayed_st14_12(&r, 0).is_none());
    assert!(r.game.players[0]
        .trash
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == ID));
}

#[test]
fn st14_12_security_deletes_highest_level_opponent_digimon_without_placing_in_battle_area() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST14-12 YAML loads")
        .add_card(digimon("OPP-LV3", CardColor::Red, 3))
        .add_card(digimon("OPP-LV5", CardColor::Red, 5))
        .add_card(digimon("PAD", CardColor::Purple, 3))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(0, &[ID])
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_turn(3);
    r.set_phase(GamePhase::Main);

    let attacker = r.place_on_field(1, "OPP-LV3", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));

    r.attack_player(attacker, 0, false);

    let sel = r
        .pending_selection_view()
        .expect("security highest-level delete prompt");
    assert!(!sel.is_optional);
    assert_eq!(sel.valid_action_ids.len(), 1, "only OPP-LV5 is highest level");
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("delete OPP-LV5");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV3"
    );
    assert!(find_delayed_st14_12(&r, 0).is_none());
    assert!(r.game.players[0]
        .trash
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == ID));
}
