//! EX2-067 Fire Ball — Option, Red, Cost 2.
//!
//! Printed text (official Bandai DB — data/card_bundles/EX2-067.md):
//!   [Main] Delete 1 of your opponent's Digimon with 3000 DP or less. If an
//!   opponent's Digimon wasn't deleted by this effect, <Draw 2>.
//!   [Security] Activate this card's [Main] effect.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::{OptionPlayResult, TriggerSource};

fn digimon(id: &str, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(3);
    c.play_cost = 3;
    c.dp = Some(dp);
    c
}

#[test]
fn ex2_067_main_deletes_3000_dp_or_less_without_drawing() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-067")
        .expect("EX2-067 YAML compiles")
        .add_card(digimon("RED-ALLY", CardColor::Red, 3000))
        .add_card(digimon("OPP-3K", CardColor::Blue, 3000))
        .add_card(digimon("OPP-4K", CardColor::Blue, 4000))
        .add_card(digimon("PAD", CardColor::Red, 2000))
        .hand(0, &["EX2-067"])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    r.place_on_field(0, "RED-ALLY", Some(0));
    r.place_on_field(1, "OPP-3K", Some(0));
    r.place_on_field(1, "OPP-4K", Some(0));

    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    let sel = r.pending_selection_view().expect("delete <=3000 DP prompt");
    assert_eq!(sel.valid_action_ids.len(), 1);
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("delete OPP-3K");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(r.hand_size(0), 0, "must NOT draw 2 when a Digimon was deleted");
}

#[test]
fn ex2_067_main_draws_2_when_no_digimon_deleted() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-067")
        .expect("EX2-067 YAML compiles")
        .add_card(digimon("RED-ALLY", CardColor::Red, 3000))
        .add_card(digimon("OPP-5K", CardColor::Blue, 5000))
        .add_card(digimon("PAD", CardColor::Red, 2000))
        .hand(0, &["EX2-067"])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    r.place_on_field(0, "RED-ALLY", Some(0));
    r.place_on_field(1, "OPP-5K", Some(0));

    assert_eq!(
        r.game.play_option_from_hand(0, 0),
        OptionPlayResult::Trashed
    );
    assert_eq!(r.hand_size(0), 2, "must Draw 2 when nothing was deleted");
}

#[test]
fn ex2_067_security_activates_main_effect() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX2-067")
        .expect("EX2-067 YAML compiles")
        .add_card(digimon("PAD", CardColor::Red, 2000))
        .add_card(digimon("ATK-5K", CardColor::Red, 5000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(0, &["EX2-067"])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);
    let atk = r.place_on_field(1, "ATK-5K", Some(0));
    let _ = r.attack_player(atk, 0, false);
    r.auto_resolve().unwrap();
    assert_eq!(r.hand_size(0), 2, "Security Fire Ball with no target draws 2");
}
