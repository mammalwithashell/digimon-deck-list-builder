//! BT21-033 Floramon — Digimon, Lv.3, Blue, Cost 3, DP 1000.
//! Traits: Vegetation, WG.
//!
//! [Digivolve] Lv.2 w/[WG] trait: Cost 0
//! [On Play] Reveal the top 3 cards of your deck. Add 1 card with [Avian] or
//! [Bird] in any of its traits and 1 card with the [WG] trait among them to
//! the hand. Return the rest to the bottom of the deck.
//! Inherited: <Jamming>

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_egg, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword};
use digimon_engine::selection::SelectionKind;

fn make_wg_egg(id: &str) -> CardData {
    let mut c = make_test_egg(id, id);
    c.colors = vec![CardColor::Green];
    c.traits = vec!["WG".to_string()];
    c
}

fn make_card_with_traits(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn bt21_033_alt_digivolves_onto_any_color_lv2_wg_for_cost_0() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-033")
        .expect("BT21-033 registered")
        .add_card(make_wg_egg("GREEN-WG-EGG"))
        .add_card(make_card_with_traits("FILLER", &[]))
        .hand(0, &["BT21-033"])
        .deck(0, &["FILLER", "FILLER"])
        .memory(3)
        .start();

    let egg = r.place_on_field(0, "GREEN-WG-EGG", Some(0));
    let act = encode_digivolve(0, egg.index as u16);
    assert_eq!(build_action_mask(&r.game, 0)[act as usize], 1.0);
    r.game.decode_action(act, 0);
    assert_eq!(r.memory(), 3, "alt digivolve onto green Lv.2 [WG] costs 0");
}

#[test]
fn bt21_033_on_play_reveals_3_adds_bird_trait_and_wg_trait_and_bottoms_rest() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-033")
        .expect("BT21-033 registered")
        .add_card(make_card_with_traits("ANCIENT-BIRD", &["Ancient Bird"]))
        .add_card(make_card_with_traits("WG-ONLY", &["Vegetation", "WG"]))
        .add_card(make_card_with_traits("MISS", &["Beast"]))
        .add_card(make_card_with_traits("DECK-REST", &["Beast"]))
        .hand(0, &["BT21-033"])
        .deck(0, &["DECK-REST", "MISS", "WG-ONLY", "ANCIENT-BIRD"])
        .memory(5)
        .start();

    r.play(0, 0).expect("play BT21-033");

    // Pick 1: [Avian] or [Bird] in any of its traits (matches "Ancient Bird").
    r.assert_prompt(SelectionKind::Reveal, false, 0);
    let bird_opts: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(bird_opts, vec!["ANCIENT-BIRD".to_string()]);
    r.choose_prompt_card("ANCIENT-BIRD", None).unwrap();

    // Pick 2: [WG] trait.
    r.assert_prompt(SelectionKind::Reveal, false, 0);
    let wg_opts: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(wg_opts, vec!["WG-ONLY".to_string()]);
    r.choose_prompt_card("WG-ONLY", None).unwrap();

    let _ = r.auto_resolve();

    assert_eq!(r.hand_size(0), 2, "added both Ancient Bird and WG card to hand");
    assert_eq!(r.deck_size(0), 2, "MISS returned to bottom of deck alongside DECK-REST");
    let bottom = r.game.players[0]
        .deck
        .first()
        .expect("deck non-empty")
        .card_id(&r.game.card_data);
    assert_eq!(bottom, "MISS", "unselected revealed card returned to bottom of deck");
}

#[test]
fn bt21_033_inherited_grants_jamming() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-033")
        .expect("BT21-033 registered")
        .add_card(make_card_with_traits("HOST", &["WG"]))
        .memory(5)
        .start();

    let host = r.place_stack(0, &["BT21-033", "HOST"]);
    assert!(
        r.game.has_keyword(host, Keyword::Jamming),
        "BT21-033 grants inherited <Jamming>"
    );
}
