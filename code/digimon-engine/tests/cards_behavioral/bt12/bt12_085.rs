//! BT12-085 Beelzemon (X Antibody) — Lv.6 Purple Digimon, Cost 13, DP 12000.
//!
//! Printed:
//! - [Digivolve] [Beelzemon]: Cost 1
//! - [When Digivolving] If [Beelzemon] or [X Antibody] is in this Digimon's
//!   digivolution cards, trash your opponent's top security card for every 10
//!   cards in your trash.
//! - [On Deletion] You may play 1 Digimon card with [Impmon] in its name from
//!   your trash without paying the cost.

use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT12-085";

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
fn bt12_085_alt_digivolves_over_beelzemon_and_trashes_1_security_per_10_trash_cards() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-085 loads")
        .add_card(mon("BEELZE", "Beelzemon", 6, CardColor::Purple, 11000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["FILLER"; 5])
        .hand(0, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // Put 25 cards in P0's trash -> floor(25 / 10) = 2 opponent security trashed.
    for _ in 0..25 {
        r.inject_trash(0, "FILLER");
    }
    let beelze = r.place_on_field(0, "BEELZE", Some(0));
    let act = encode_digivolve(0, beelze.index as u16);
    assert!(build_action_mask(&r.game, 0)[act as usize] > 0.5);
    r.game.decode_action(act, 0);
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 4, "alt-digivolve over [Beelzemon] costs 1 (5 -> 4)");
    assert_eq!(
        r.security_count(1),
        3,
        "25 cards in trash -> trashes exactly 2 opponent security cards (5 -> 3)"
    );
}

#[test]
fn bt12_085_on_deletion_plays_impmon_from_trash_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-085 loads")
        .add_card(mon("IMP", "Impmon", 3, CardColor::Purple, 2000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let bx = r.place_on_field(0, ID, Some(0));
    r.inject_trash(0, "IMP");

    r.game.delete_permanent_with_effects(bx);
    r.game.drain_effect_queue();
    let v = r
        .pending_selection_view()
        .expect("[On Deletion] must offer [Impmon] in trash");
    assert!(v.is_optional);
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).unwrap();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "IMP"));
}
