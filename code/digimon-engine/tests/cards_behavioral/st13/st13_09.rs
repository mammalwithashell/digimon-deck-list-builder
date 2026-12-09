//! ST13-09 Ludomon — behavioral tests.
//!
//! Printed:
//!   [On Play] By placing this Digimon under 1 of your other Digimon that's
//!     red or has the [Legend-Arms] trait as its bottom digivolution card, you
//!     may reveal the top card of your deck. If that card is a Digimon card
//!     with the [Legend-Arms] trait and a play cost of 7 or less, you may play
//!     it without paying its memory cost. Add the rest to your hand.
//!   Inherited: [Opponent's Turn] While you have a Digimon that's red or has
//!     the [Legend-Arms] trait in play, this Digimon gains <Blocker>.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

fn mon(
    id: &str,
    level: u8,
    color: CardColor,
    cost: u16,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn st13_09_on_play_tucks_under_red_or_la_digimon_plays_la_or_adds_to_hand_and_inherited_blocker() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST13-09")
        .expect("ST13-09 loads")
        .add_card(mon("RED-HOST", 4, CardColor::Red, 5, 5000, &[]))
        .add_card(mon("LA-TOP", 4, CardColor::Black, 5, 5000, &["Legend-Arms"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER", "FILLER", "LA-TOP"])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_on_field(0, "RED-HOST", Some(0));
    let ludo = r.place_on_field(0, "ST13-09", Some(0));
    r.fire_on_play(0, ludo.index as usize);

    // Choose RED-HOST as destination for Ludomon.
    let sel_host = r.pending_selection_view().expect("select host prompt");
    let pick_host = *sel_host.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_host).unwrap();

    // Top revealed card is LA-TOP (Legend-Arms, cost 5 <= 7): choose to play it free.
    let sel_play = r.pending_selection_view().expect("play revealed [Legend-Arms] prompt");
    let pick_play = *sel_play.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_play).unwrap();

    assert_eq!(
        r.game.players[0].battle_area[host.index as usize]
            .card_sources
            .len(),
        2,
        "Ludomon must be placed under RED-HOST as its bottom digivolution card"
    );
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "LA-TOP"),
        "revealed [Legend-Arms] Digimon cost <= 7 must be played free"
    );

    // Inherited [Opponent's Turn] <Blocker> while you have a Red or [Legend-Arms] Digimon.
    assert!(
        !r.game.has_keyword(host, Keyword::Blocker),
        "must not have <Blocker> on Your Turn"
    );
    r.pass_turn();
    r.game.tick_declarative_effects();
    assert!(
        r.game.has_keyword(host, Keyword::Blocker),
        "must gain <Blocker> on Opponent's Turn while controlling a Red/[Legend-Arms] Digimon"
    );
}
