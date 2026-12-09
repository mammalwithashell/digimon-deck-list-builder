//! ST13-14 BryweLudramon — behavioral tests.
//!
//! Printed:
//!   [Your Turn] [Once Per Turn] When one of your effects places a
//!     digivolution card under this Digimon, your opponent's effects can't
//!     delete this Digimon or return it to its owner's hand or deck until the
//!     end of your opponent's turn.
//!   [When Digivolving] Reveal the top 3 cards of your deck. You may play 1
//!     Digimon card with the [Legend-Arms] trait and a play cost of 7 or less
//!     among them without paying its memory cost. Place the rest at the bottom
//!     of your deck in any order.
//!   Inherited: [Opponent's Turn] While this Digimon is [RagnaLoardmon], it
//!     isn't affected by the effects of your opponent's Digimon.

use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, ModifierType};

fn mon(
    id: &str,
    name: &str,
    level: u8,
    color: CardColor,
    cost: u16,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn st13_14_when_digivolving_source_added_protections_and_inherited_ragna_immunity() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST13-14")
        .expect("ST13-14 loads")
        .dsl_card("ST13-09")
        .expect("ST13-09 loads")
        .add_card(mon("BLK-5", "Blk5", 5, CardColor::Black, 7, 7000, &["Legend-Arms"]))
        .add_card(mon("MISS-1", "Miss1", 3, CardColor::Blue, 3, 2000, &[]))
        .add_card(mon("MISS-2", "Miss2", 3, CardColor::Blue, 3, 2000, &[]))
        .add_card(mon("RAGNA", "RagnaLoardmon", 7, CardColor::Black, 15, 15000, &["Legend-Arms"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER", "FILLER", "MISS-2", "MISS-1", "ST13-09", "FILLER"])
        .deck(1, &["FILLER"; 10])
        .hand(0, &["ST13-14"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.game.enter_main_phase();

    // 1) Digivolve into ST13-14 -> [When Digivolving] reveals ST13-09 (Ludomon) and plays it free!
    // Then Ludomon's [On Play] places Ludomon under BryweLudramon, triggering BryweLudramon's
    // [Your Turn][OPT] protection modifiers!
    let base = r.place_on_field(0, "BLK-5", Some(0));
    r.game.decode_action(encode_digivolve(0, base.index as u16), 0);

    // Pick ST13-09 to play, order remainder, then let Ludomon tuck under BryweLudramon.
    let mut steps = 0;
    while let Some(sel) = r.pending_selection_view() {
        let act = *sel
            .valid_action_ids
            .iter()
            .find(|&&a| a != PASS)
            .unwrap_or(&sel.valid_action_ids[0]);
        r.execute_action(sel.selecting_player, act).unwrap();
        steps += 1;
        assert!(steps < 15, "selection chain must finish cleanly");
    }

    assert!(
        r.game
            .modifiers
            .has(base, ModifierType::CannotBeDestroyedByEffect),
        "BryweLudramon must gain CannotBeDestroyedByEffect when effect places a source under it"
    );
    assert!(
        r.game
            .modifiers
            .has(base, ModifierType::CannotBeReturnedToHand),
        "BryweLudramon must gain CannotBeReturnedToHand"
    );
    assert!(
        r.game
            .modifiers
            .has(base, ModifierType::CannotBeReturnedToDeck),
        "BryweLudramon must gain CannotBeReturnedToDeck"
    );

    // 2) Inherited [Opponent's Turn] while [RagnaLoardmon] -> CannotBeAffected by opp Digimon effects.
    let ragna = r.place_stack(0, &["ST13-14", "RAGNA"]);
    r.pass_turn();
    r.game.tick_declarative_effects();
    assert!(
        r.game.modifiers.has(ragna, ModifierType::CannotBeAffected),
        "BryweLudramon inherited must grant opponent-Digimon effect immunity on Opponent's Turn"
    );
}
