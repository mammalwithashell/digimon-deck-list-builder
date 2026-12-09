//! EX6-008 ZubaEagermon — Digimon, Lv.4, Red, Cost 5, 4000 DP, Weapon/Legend-Arms.
//! - [Digivolve] Lv.3 w/[Legend-Arms] trait: Cost 2
//! - {Hand} [Main] Pay 1 & place under Lv.4 or [Legend-Arms] -> +4000 DP for turn.
//! - [Your Turn] [OPT] When an effect adds to this Digimon's digivolution cards -> Raid & Piercing.
//! - Inherited: [Your Turn] +2000 DP.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const CARD_ID: &str = "EX6-008";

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
fn ex6_008_hand_main_tuck_gives_4000_dp_and_triggers_raid_and_piercing() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-008 compiles")
        .add_card(digimon("FILLER", CardColor::Red, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();

    let host = r.place_on_field(0, CARD_ID, Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);

    assert!(r.game.activate_hand_main(0, hand_idx));
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 4);
    assert!(r.game.has_keyword(host, Keyword::Raid), "gained Raid");
    assert!(r.game.has_keyword(host, Keyword::Piercing), "gained Piercing");
    r.game.materialize_declaratives_full();
    // 4000 base + 4000 Hand Main + 2000 Inherited (Your Turn) = 10000
    assert_eq!(r.effective_dp(host), Some(10000));
}

#[test]
fn ex6_008_hand_main_rejects_lv3_non_legend_arms_and_inherited_inactive_on_opp_turn() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-008 compiles")
        .add_card(digimon("PLAIN-LV3", CardColor::Blue, 3, 2000, &["Beast"]))
        .add_card(digimon("HOST", CardColor::Red, 5, 6000, &[]))
        .add_card(digimon("FILLER", CardColor::Red, 3, 1000, &[]))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(4)
        .start();
    r.skip_mulligan();

    r.place_on_field(0, "PLAIN-LV3", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    assert!(
        !r.game.activate_hand_main(0, hand_idx),
        "Lv.3 non-Legend-Arms is ineligible for ZubaEagermon Hand Main"
    );

    let stacked = r.place_stack(0, &[CARD_ID, "HOST"]);
    r.game.materialize_declaratives_full();
    assert_eq!(r.effective_dp(stacked), Some(8000), "+2000 DP on Your Turn");

    r.end_turn();
    r.game.materialize_declaratives_full();
    assert_eq!(r.effective_dp(stacked), Some(6000), "no +2000 DP on Opponent's Turn");
}
