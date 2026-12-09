//! BT23-002 Yokomon — Digi-Egg, Lv.2, Green. Traits: Bulb, CS.
//! Inherited: [When Attacking][OPT] If this Digimon has the [CS] trait, <Draw 1>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT23-002";

fn digimon(id: &str, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn bt23_002_inherited_when_attacking_draws_1_with_cs_trait_and_respects_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-002 loads")
        .add_card(digimon("CS-TOP", 6000, &["CS"]))
        .add_card(digimon("FILL", 3000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(5)
        .start();

    let h = r.place_stack(0, &[ID, "CS-TOP"]);
    let hand_before = r.hand_size(0);
    let _ = r.attack_player(h, 1, false);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), hand_before + 1, "CS attacker draws 1");

    // Unsuspend and attack a second time on the same turn — OPT prevents a second draw.
    r.game.players[0].battle_area[h.index as usize].is_suspended = false;
    let hand_mid = r.hand_size(0);
    let _ = r.attack_player(h, 1, false);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), hand_mid, "OPT suppresses second draw on same turn");
}

#[test]
fn bt23_002_inherited_does_not_draw_without_cs_trait() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-002 loads")
        .add_card(digimon("PLAIN-TOP", 6000, &["Beast"]))
        .add_card(digimon("FILL", 3000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .security(1, &["FILL"; 3])
        .memory(5)
        .start();

    let h = r.place_stack(0, &[ID, "PLAIN-TOP"]);
    let hand_before = r.hand_size(0);
    let _ = r.attack_player(h, 1, false);
    let _ = r.auto_resolve();
    assert_eq!(r.hand_size(0), hand_before, "non-CS attacker must not draw");
}
