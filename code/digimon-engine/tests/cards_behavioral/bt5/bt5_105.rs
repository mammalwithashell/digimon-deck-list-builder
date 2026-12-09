//! BT5-105 Ultimate Flare — Black Option, Cost 8.
//!
//! Printed:
//! - [Main] <De-Digivolve 3> 1 of your opponent's Digimon. Then, delete all of
//!   your opponent's Digimon with play costs of 3 or less.
//! - [Security] Activate this card's [Main] effect.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT5-105";

fn mon(id: &str, name: &str, level: u8, color: CardColor, cost: u16, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c
}

#[test]
fn bt5_105_main_de_digivolves_3_then_deletes_all_cost_3_or_less_opponent_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-105 loads")
        .add_card(mon("BLK-COLOR", "Hagurumon", 3, CardColor::Black, 3, 2000))
        .add_card(mon("LV3-C3", "Agumon", 3, CardColor::Red, 3, 2000))
        .add_card(mon("LV4-C5", "Greymon", 4, CardColor::Red, 5, 5000))
        .add_card(mon("LV5-C7", "MetalGreymon", 5, CardColor::Red, 7, 8000))
        .add_card(mon("LV6-C12", "WarGreymon", 6, CardColor::Red, 12, 12000))
        .add_card(mon("LV4-SURVIVE", "Tankmon", 4, CardColor::Black, 4, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // P0 needs a black permanent for color requirement.
    r.place_on_field(0, "BLK-COLOR", Some(0));
    // Opponent stack: Lv3(cost 3) -> Lv4 -> Lv5 -> Lv6. De-Digivolve 3 exposes Lv3(cost 3), which then gets deleted!
    let _stacked = r.place_stack(1, &["LV3-C3", "LV4-C5", "LV5-C7", "LV6-C12"]);
    let _cheap = r.place_on_field(1, "LV3-C3", Some(0));
    let _cost4 = r.place_on_field(1, "LV4-SURVIVE", Some(0));

    r.game.decode_action(0, 0);
    // Select the stacked opponent permanent (index 0) for De-Digivolve 3.
    let v = r.pending_selection_view().expect("de-digivolve target prompt");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    // Declare maximum de-digivolve count (3) if prompted.
    let _ = r.auto_resolve_declaring_max();

    assert_eq!(r.memory(), 2, "Ultimate Flare costs 8 (10 -> 2)");
    // Both the de-digivolved Lv3(cost 3) and the other cost-3 Digimon must be deleted; cost-4 survives.
    assert_eq!(r.battle_area_size(1), 1, "only cost-4 Digimon survives");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "LV4-SURVIVE"
    );
}

#[test]
fn bt5_105_security_activates_main_effect() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-105 loads")
        .add_card(mon("ATK", "Rookie", 3, CardColor::Red, 3, 2000))
        .add_card(mon("BIG", "Champion", 4, CardColor::Red, 5, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.place_on_field(0, "BIG", Some(0));

    r.attack_player(atk, 1, false);
    let _ = r.auto_resolve_declaring_max();

    assert_eq!(r.security_count(1), 0);
    assert_eq!(
        r.battle_area_size(0),
        1,
        "cost-3 attacker deleted by security Ultimate Flare; cost-5 survives"
    );
}
