//! EX6-040 TiaLudomon — Digimon, Lv.4, Black, Cost 5, 4000 DP, Armor/Legend-Arms.
//! - {Hand} [Main] Pay 1 & place under Lv.4 or [Legend-Arms] -> +2000 DP until end of opp turn.
//! - [Your Turn] [OPT] When an effect adds to this Digimon's digivolution cards -> Blocker & Reboot until end of opp turn.
//! - Inherited: [Opponent's Turn] +2000 DP.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const CARD_ID: &str = "EX6-040";

fn digimon(id: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex6_040_hand_main_tuck_grants_2000_dp_and_triggers_blocker_and_reboot_until_opp_turn_end() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-040 compiles")
        .add_card(digimon("FILLER", CardColor::Black, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();

    let host = r.place_on_field(0, CARD_ID, Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);

    assert!(r.game.activate_hand_main(0, hand_idx));
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 4, "paid 1 cost");
    assert!(r.game.has_keyword(host, Keyword::Blocker), "gained Blocker");
    assert!(r.game.has_keyword(host, Keyword::Reboot), "gained Reboot");
    r.game.materialize_declaratives_full();
    // On Your Turn: 4000 base + 2000 Hand Main = 6000 (inherited +2000 is Opponent's Turn only).
    assert_eq!(r.effective_dp(host), Some(6000));

    // On Opponent's Turn: +2000 Hand Main persists + 2000 Inherited turns on = 8000, Blocker/Reboot persist.
    r.end_turn();
    r.game.materialize_declaratives_full();
    assert_eq!(r.effective_dp(host), Some(8000));
    assert!(r.game.has_keyword(host, Keyword::Blocker));
    assert!(r.game.has_keyword(host, Keyword::Reboot));
}

#[test]
fn ex6_040_hand_main_rejects_lv3_non_legend_arms() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-040 compiles")
        .add_card(digimon("PLAIN-LV3", CardColor::Blue, 3, 2000, &["Beast"]))
        .add_card(digimon("FILLER", CardColor::Black, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(4)
        .start();
    r.skip_mulligan();

    r.place_on_field(0, "PLAIN-LV3", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(!r.game.activate_hand_main(0, hand_idx));
}
