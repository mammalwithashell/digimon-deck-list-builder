//! EX6-007 Zubamon — Digimon, Lv.3, Red, Cost 4, 1000 DP, Weapon/Legend-Arms.
//! - [Digivolve] [Sakuttomon]/[Kakkinmon]: Cost 0
//! - {Hand} [Main] Pay 1 & place under Lv.3 or [Legend-Arms] Digimon -> +4000 DP for turn.
//! - [Your Turn] [OPT] When an effect adds to this Digimon's digivolution cards -> Draw 1.
//! - Inherited: [Your Turn] +2000 DP.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, PlaySource};

const CARD_ID: &str = "EX6-007";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex6_007_hand_main_places_under_legend_arms_grants_4000_dp_and_triggers_draw_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-007 compiles")
        .add_card(digimon("FILLER", "Filler", CardColor::Red, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();

    let on_board = r.place_on_field(0, CARD_ID, Some(0));
    let h1 = r.add_to_hand(0, CARD_ID);
    let h2 = r.add_to_hand(0, CARD_ID);
    let deck_before = r.deck_size(0);

    // 1st Hand Main: pays 1 memory, tucks under on_board (+4000 DP), triggers on_board's [OPT] Draw 1
    // AND inherits +2000 DP on Your Turn (1000 base + 4000 buff + 2000 inherited = 7000).
    assert!(r.game.activate_hand_main(0, h1));
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 4, "paid 1 cost");
    assert_eq!(r.deck_size(0), deck_before - 1, "on_add_digivolution_cards drew 1");
    assert_eq!(
        r.game.players[0].battle_area[on_board.index as usize].card_sources.len(),
        2
    );
    r.game.materialize_declaratives_full();
    assert_eq!(r.effective_dp(on_board), Some(7000));

    // 2nd Hand Main same turn: still tucks and gives +4000 DP, but Draw 1 is Once Per Turn.
    let h2_idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == CARD_ID)
        .expect("second EX6-007 in hand");
    let _ = h2;
    let deck_mid = r.deck_size(0);
    assert!(r.game.activate_hand_main(0, h2_idx));
    r.auto_resolve().unwrap();
    assert_eq!(r.deck_size(0), deck_mid, "OPT prevents second draw");
    assert_eq!(r.memory(), 3);
}

#[test]
fn ex6_007_hand_main_rejected_without_lv3_or_legend_arms_and_alt_digivolves_on_kakkinmon() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-007 compiles")
        .dsl_card("EX6-005")
        .expect("EX6-005 compiles")
        .add_card(digimon("PLAIN-LV4", "Plain4", CardColor::Blue, 4, 4000, &["Dragon"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Red, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(3)
        .start();
    r.skip_mulligan();

    r.place_on_field(0, "PLAIN-LV4", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(
        !r.game.activate_hand_main(0, hand_idx),
        "Lv.4 non-Legend-Arms cannot be targeted by Zubamon Hand Main"
    );
    assert_eq!(r.memory(), 3);

    // Alt digivolve onto Kakkinmon (Black Lv.2) for cost 0.
    let egg_perm = r.place_on_field(0, "EX6-005", Some(0));
    assert!(r.game.digivolve_from_hand(0, hand_idx, egg_perm.index as usize, PlaySource::ByHand));
    assert_eq!(r.memory(), 3, "alt-digivolve onto Kakkinmon costs 0");
}
