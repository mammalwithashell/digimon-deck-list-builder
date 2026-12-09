//! BT9-031 MetalGarurumon (X Antibody) — Digimon, Lv.6, Blue, DP 12000, Cost 12.
//!
//! Printed:
//!   [Digivolve] [MetalGarurumon]: Cost 1
//!   [When Digivolving] Unsuspend this Digimon, and it gains <Blocker> until
//!   the end of your opponent's turn.
//!   [Your Turn] [Once Per Turn] When this Digimon becomes unsuspended, if
//!   [MetalGarurumon] or [X Antibody] is in its digivolution cards, return all
//!   of your opponent's Digimon with the lowest level to their owner's hand.

use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT9-031";

fn digimon(id: &str, name: &str, color: CardColor, lv: u8, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, lv);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.dp = Some(dp);
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT9-031 compiles")
        .add_card(digimon("MG6", "MetalGarurumon", CardColor::Blue, 6, 11000))
        .add_card(digimon("BLUE5", "WereGarurumon", CardColor::Blue, 5, 7000))
        .add_card(digimon("OPP-LV3A", "Opp 3A", CardColor::Red, 3, 2000))
        .add_card(digimon("OPP-LV3B", "Opp 3B", CardColor::Red, 3, 2000))
        .add_card(digimon("OPP-LV5", "Opp 5", CardColor::Red, 5, 7000))
        .add_card(digimon("FILL", "Filler", CardColor::Blue, 3, 2000))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn bt9_031_wd_unsuspends_gains_blocker_and_bounces_all_lowest_level_opp_digimon() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "MG6", Some(0));
    r.game.players[0].battle_area[host.index as usize].is_suspended = true;
    r.place_on_field(1, "OPP-LV3A", None);
    r.place_on_field(1, "OPP-LV3B", None);
    r.place_on_field(1, "OPP-LV5", None);
    let before = r.memory();

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    r.auto_resolve().unwrap();

    assert_eq!(before - r.memory(), 1, "alt digivolve onto MetalGarurumon costs 1");
    assert!(!r.game.players[0].battle_area[host.index as usize].is_suspended);
    assert!(r.game.has_keyword(host, Keyword::Blocker));
    // Both Lv.3 opponent Digimon bounced; Lv.5 remains.
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(r.hand_size(1), 2);
}

#[test]
fn bt9_031_without_metalgarurumon_or_x_antibody_does_not_bounce() {
    let mut r = base().hand(0, &[ID]).start();
    r.skip_mulligan();
    let host = r.place_on_field(0, "BLUE5", Some(0));
    r.game.players[0].battle_area[host.index as usize].is_suspended = true;
    r.place_on_field(1, "OPP-LV3A", None);

    r.game.decode_action(encode_digivolve(0, host.index as u16), 0);
    r.auto_resolve().unwrap();

    assert!(!r.game.players[0].battle_area[host.index as usize].is_suspended);
    assert_eq!(r.battle_area_size(1), 1, "no MetalGarurumon or X Antibody in sources");
}
