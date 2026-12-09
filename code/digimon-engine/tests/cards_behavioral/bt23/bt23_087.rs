//! BT23-087 Violet Inboots — Tamer, Purple, Cost 3. Traits: LIBERATOR.
//! [Start of Your Main Phase] By returning this Tamer to deck bottom, may free-play 1 [Violet Inboots]
//!   from hand. Then, if you have no Digimon, may free-play 1 [Ghostmon] from trash.
//! [Your Turn] When any of your Digimon digivolve into a [Ghost] Digimon, by suspending this Tamer,
//!   that Digimon gains <Rush> for the turn.
//! [Security] Play this card without paying the cost.

use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword, PlaySource};

const ID: &str = "BT23-087";

fn digimon(id: &str, name: &str, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(lv);
    c.dp = Some(1000 * lv as i32);
    c.play_cost = lv as u16;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    if lv > 3 {
        c.evo_costs = vec![EvoCost {
            card_color: 6, // Purple
            level: lv - 1,
            memory_cost: 2,
        }];
    }
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-087 loads")
        .add_card(digimon("GHOSTMON", "Ghostmon", 3, &["Ghost", "LIBERATOR"]))
        .add_card(digimon("BAKEMON", "Bakemon", 4, &["Ghost", "LIBERATOR"]))
        .add_card(digimon("DEVIMON", "Devimon", 4, &["Demon"]))
        .add_card(digimon("FILL", "Filler", 3, &[]))
}

#[test]
fn bt23_087_start_of_main_returns_self_to_bottom_plays_violet_and_ghostmon_from_trash() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(3)
        .start();

    r.place_on_field(0, ID, Some(0));
    r.inject_trash(0, "GHOSTMON");

    r.game.enter_main_phase();
    r.accept_optional_trigger().expect("accept return Violet to deck bottom");
    r.choose_prompt_card(ID, None).expect("play Violet Inboots from hand");
    r.choose_prompt_card("GHOSTMON", None).expect("play Ghostmon from trash");
    let _ = r.auto_resolve();

    // Original Violet went to deck bottom
    assert_eq!(r.game.players[0].deck[0].card_id(&r.game.card_data), ID);
    let field: Vec<&str> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert!(field.contains(&ID));
    assert!(field.contains(&"GHOSTMON"));
}

#[test]
fn bt23_087_your_turn_digivolve_into_ghost_grants_rush_not_non_ghost() {
    let mut r = builder()
        .hand(0, &["DEVIMON", "BAKEMON"])
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(6)
        .start();

    let violet = r.place_on_field(0, ID, Some(0));
    let base1 = r.place_on_field(0, "GHOSTMON", Some(0));
    let base2 = r.place_on_field(0, "GHOSTMON", Some(0));

    // Digivolving into non-Ghost (Devimon) does NOT trigger Violet.
    assert!(r.game.digivolve_from_hand(0, 0, base1.index as usize, PlaySource::ByHand));
    assert!(r.pending_selection().is_none(), "non-Ghost digivolve must not trigger");
    assert!(!r.game.has_keyword(base1, Keyword::Rush));

    // Digivolving into Ghost (Bakemon) triggers Violet -> suspend -> Rush for the turn.
    assert!(r.game.digivolve_from_hand(0, 0, base2.index as usize, PlaySource::ByHand));
    r.accept_optional_trigger().expect("accept suspend Violet");
    let _ = r.auto_resolve();

    assert!(r.game.players[0].battle_area[violet.index as usize].is_suspended);
    assert!(r.game.has_keyword(base2, Keyword::Rush));
}
