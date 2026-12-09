//! BT5-104 Catastrophe Cannon — Black Option, Cost 4.
//!
//! Printed:
//! - [Main] Trigger <De-Digivolve 2> on 1 of your opponent's Digimon. Then, if
//!   you have a [Diaboromon] in play, you may play 1 [Diaboromon] Token without
//!   paying its memory cost.
//! - [Security] Activate this card's [Main] effect.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT5-104";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 6;
    c
}

#[test]
fn bt5_104_main_de_digivolves_2_and_plays_diaboromon_token_when_diaboromon_in_play() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-104 loads")
        .add_card(mon("BLK", "Hagurumon", 3, CardColor::Black, 2000))
        .add_card(mon("DIABO", "Diaboromon", 6, CardColor::White, 11000))
        .add_card(mon("FOE3", "Agumon", 3, CardColor::Red, 2000))
        .add_card(mon("FOE4", "Greymon", 4, CardColor::Red, 5000))
        .add_card(mon("FOE5", "MetalGreymon", 5, CardColor::Red, 8000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    r.place_on_field(0, "BLK", Some(0));
    r.place_on_field(0, "DIABO", Some(0));
    let _foe = r.place_stack(1, &["FOE3", "FOE4", "FOE5"]);

    r.game.decode_action(0, 0);
    // Pick opponent Digimon to De-Digivolve 2.
    let v = r.pending_selection_view().expect("de-digivolve target prompt");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    // Declare max count (2) if prompted.
    if r.pending_is_count_declaration() {
        r.declare_max_count().unwrap();
    }
    // Optional token branch: pick branch 0 ("Play 1 [Diaboromon] Token").
    r.execute_branch(0).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 2, "costs 4 memory (6 -> 2)");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "FOE3",
        "De-Digivolve 2 trashed Lv.5 and Lv.4 down to Lv.3"
    );
    assert_eq!(
        r.battle_area_size(0),
        3,
        "BLK + Diaboromon + 1 Diaboromon Token"
    );
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_name(&r.game.card_data) == "Diaboromon" && p.top_card().is_token));
}

#[test]
fn bt5_104_main_without_diaboromon_does_not_offer_token() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT5-104 loads")
        .add_card(mon("BLK", "Hagurumon", 3, CardColor::Black, 2000))
        .add_card(mon("FOE3", "Agumon", 3, CardColor::Red, 2000))
        .add_card(mon("FOE4", "Greymon", 4, CardColor::Red, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    r.place_on_field(0, "BLK", Some(0));
    let _foe = r.place_stack(1, &["FOE3", "FOE4"]);

    r.game.decode_action(0, 0);
    let _ = r.auto_resolve_declaring_max();

    assert_eq!(r.battle_area_size(0), 1, "no Diaboromon Token played");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "FOE3"
    );
}
