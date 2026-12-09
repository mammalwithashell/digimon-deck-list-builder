//! BT10-002 Bebydomon — Digi-Egg, Lv.2, Blue, Baby Dragon.
//!
//! Printed text (data/card_bundles/BT10-002.md):
//!   Inherited Effect:
//!   [When Attacking][Once Per Turn] If your opponent has 2 or more Digimon in
//!   play, <Draw 1>. (Draw 1 card from your deck.)

use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

fn make_digimon(id: &str, name: &str, level: u8, dp: i32) -> digimon_engine::card_data::CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.dp = Some(dp);
    c
}

#[test]
fn bt10_002_inherited_draws_one_once_per_turn_when_opponent_has_two_or_more_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-002")
        .expect("BT10-002 YAML loads")
        .add_card(make_digimon("ATK", "Attacker", 4, 8000))
        .add_card(make_digimon("OPP", "OppDigimon", 3, 2000))
        .add_card(make_digimon("PAD", "Pad", 3, 1000))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .security(1, &["PAD"; 3])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    let attacker = r.place_stack(0, &["BT10-002", "ATK"]);
    r.place_on_field(1, "OPP", Some(0));
    r.place_on_field(1, "OPP", Some(0));

    let hand_before = r.hand_size(0);
    let _ = r.attack_player(attacker, 1, false);
    assert!(r.pending_selection().is_none());
    assert_eq!(
        r.hand_size(0),
        hand_before + 1,
        "opponent has 2 Digimon -> Draw 1"
    );

    // Unsuspend and attack a second time on the same turn -> OPT prevents second draw.
    r.game.players[0].battle_area[attacker.index as usize].is_suspended = false;
    let hand_before_second = r.hand_size(0);
    let _ = r.attack_player(attacker, 1, false);
    assert!(r.pending_selection().is_none());
    assert_eq!(
        r.hand_size(0),
        hand_before_second,
        "Once Per Turn blocks second draw in the same turn"
    );
}

#[test]
fn bt10_002_inherited_does_not_draw_with_fewer_than_two_opponent_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT10-002")
        .expect("BT10-002 YAML loads")
        .add_card(make_digimon("ATK", "Attacker", 4, 8000))
        .add_card(make_digimon("OPP", "OppDigimon", 3, 2000))
        .add_card(make_digimon("PAD", "Pad", 3, 1000))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .security(1, &["PAD"; 3])
        .memory(5)
        .start();
    r.game.enter_main_phase();

    let attacker = r.place_stack(0, &["BT10-002", "ATK"]);
    r.place_on_field(1, "OPP", Some(0));

    let hand_before = r.hand_size(0);
    let _ = r.attack_player(attacker, 1, false);
    assert!(r.pending_selection().is_none());
    assert_eq!(
        r.hand_size(0),
        hand_before,
        "opponent has only 1 Digimon -> no draw"
    );
}
