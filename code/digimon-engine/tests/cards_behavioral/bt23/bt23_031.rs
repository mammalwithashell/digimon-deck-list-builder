//! BT23-031 Angewomon — Digimon, Lv.5, Yellow, DP 6000, Cost 7.
//! Traits: Archangel, CS.
//! When played from hand, if you have [LadyDevimon] or [Mirei Mikagura], reduce play cost by 3.
//! [On Play][When Digivolving] Add top security to hand. Then, if 3 or fewer security, <Recovery +1 (Deck)>.
//! Inherited: <Alliance>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT23-031";

fn digimon(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Yellow];
    c.level = Some(5);
    c.dp = Some(6000);
    c.play_cost = 7;
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Yellow];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-031 loads")
        .add_card(digimon("LADY", "LadyDevimon"))
        .add_card(tamer("MIREI", "Mirei Mikagura"))
        .add_card(digimon("TOP-6", "Mastemon"))
        .add_card(digimon("FILL", "Filler"))
}

#[test]
fn bt23_031_cost_reduction_with_mirei_and_on_play_recovers_when_3_or_fewer_sec() {
    let mut r = builder()
        .hand(0, &[ID])
        .security(0, &["FILL", "FILL", "FILL", "LADY"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();

    r.place_on_field(0, "MIREI", Some(0));
    let mem_before = r.memory();
    assert!(r.play(0, 0).is_some());
    let _ = r.auto_resolve();

    // Cost 7 - 3 = 4
    assert_eq!(r.memory(), mem_before - 4, "play cost reduced by 3 with Mirei Mikagura");
    // Top sec (LADY) added to hand -> 3 sec left (<= 3) -> Recovery +1 -> back to 4 sec
    assert_eq!(r.security_count(0), 4);
    assert_eq!(r.game.players[0].hand[0].card_id(&r.game.card_data), "LADY");
}

#[test]
fn bt23_031_no_cost_reduction_without_lady_or_mirei_and_no_recovery_above_3_sec() {
    let mut r = builder()
        .hand(0, &[ID])
        .security(0, &["FILL", "FILL", "FILL", "FILL", "FILL"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();

    let mem_before = r.memory();
    assert!(r.play(0, 0).is_some());
    let _ = r.auto_resolve();

    // Full cost 7
    assert_eq!(r.memory(), mem_before - 7);
    // 5 -> 4 security (> 3), so no Recovery +1
    assert_eq!(r.security_count(0), 4);

    // Inherited Alliance
    let stacked = r.place_stack(0, &[ID, "TOP-6"]);
    assert!(r.game.has_keyword(stacked, Keyword::Alliance));
}
