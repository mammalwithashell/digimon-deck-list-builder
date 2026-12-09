//! ST10-12 LadyDevimon — Digimon, Lv.5, Purple, DP 6000, Cost 6.
//! Traits: Fallen Angel. Form: Ultimate. Attribute: Virus.
//!
//! Printed text (official Bandai DB):
//!   [When Digivolving] You may trash 1 card in your hand to reveal the top 3
//!     cards of your deck. Add 1 yellow and 1 purple card with [Angel],
//!     [Archangel], or [Fallen Angel] in their traits among them to your hand.
//!     Place the remaining cards at the bottom of your deck in any order.
//!   Inherited Effect:
//!   [Your Turn] All of your yellow Digimon gain <Retaliation>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword};
use digimon_engine::selection::TriggerSource;

const ID: &str = "ST10-12";

fn make_mon(id: &str, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(4);
    c.dp = Some(5000);
    c.colors = vec![color];
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn st10_12_wd_trash_1_reveals_3_and_adds_yellow_and_purple_angel_cards() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST10-12 YAML loads")
        .add_card(make_mon("COST-CARD", CardColor::Purple, &[]))
        .add_card(make_mon("Y-ANGEL", CardColor::Yellow, &["Archangel"]))
        .add_card(make_mon("P-FALLEN", CardColor::Purple, &["Fallen Angel"]))
        .add_card(make_mon("Y-NONANGEL", CardColor::Yellow, &["Holy Beast"]))
        .hand(0, &["COST-CARD"])
        .deck(0, &["COST-CARD", "Y-NONANGEL", "P-FALLEN", "Y-ANGEL"])
        .deck(1, &["COST-CARD"; 6])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let lady = r.place_on_field(0, ID, Some(0));
    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(lady),
    );
    r.game.drain_effect_queue();

    r.choose_prompt_card("COST-CARD", None)
        .expect("trash 1 hand card as cost");
    r.choose_prompt_card("Y-ANGEL", None)
        .expect("add yellow Archangel");
    r.choose_prompt_card("P-FALLEN", None)
        .expect("add purple Fallen Angel");
    let _ = r.auto_resolve();

    assert_eq!(r.trash_size(0), 1);
    assert!(r.game.players[0].hand.iter().any(|c| c.card_id(&r.game.card_data) == "Y-ANGEL"));
    assert!(r.game.players[0].hand.iter().any(|c| c.card_id(&r.game.card_data) == "P-FALLEN"));
    assert_eq!(
        r.game.players[0].deck[0].card_id(&r.game.card_data),
        "Y-NONANGEL",
        "non-Angel yellow card bottomed"
    );
}

#[test]
fn st10_12_wd_declining_trash_does_not_reveal() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST10-12 YAML loads")
        .add_card(make_mon("COST-CARD", CardColor::Purple, &[]))
        .add_card(make_mon("Y-ANGEL", CardColor::Yellow, &["Angel"]))
        .hand(0, &["COST-CARD"])
        .deck(0, &["Y-ANGEL", "Y-ANGEL", "Y-ANGEL"])
        .deck(1, &["COST-CARD"; 6])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let lady = r.place_on_field(0, ID, Some(0));
    let deck_before = r.deck_size(0);
    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(lady),
    );
    r.game.drain_effect_queue();
    r.decline_prompt().expect("decline trashing from hand");

    assert!(r.pending_selection().is_none());
    assert_eq!(r.trash_size(0), 0);
    assert_eq!(r.deck_size(0), deck_before);
}

#[test]
fn st10_12_inherited_grants_retaliation_to_all_own_yellow_digimon_on_your_turn_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST10-12 YAML loads")
        .add_card(make_mon("Y-HOST", CardColor::Yellow, &["Archangel"]))
        .add_card(make_mon("Y-ALLY", CardColor::Yellow, &["Holy Beast"]))
        .add_card(make_mon("P-ALLY", CardColor::Purple, &["Demon"]))
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_stack(0, &[ID, "Y-HOST"]);
    let y_ally = r.place_on_field(0, "Y-ALLY", Some(0));
    let p_ally = r.place_on_field(0, "P-ALLY", Some(0));
    let opp_y = r.place_on_field(1, "Y-ALLY", Some(0));
    r.game.tick_declarative_effects();

    assert!(r.game.has_keyword(host, Keyword::Retaliation));
    assert!(r.game.has_keyword(y_ally, Keyword::Retaliation));
    assert!(!r.game.has_keyword(p_ally, Keyword::Retaliation));
    assert!(!r.game.has_keyword(opp_y, Keyword::Retaliation));

    // [Your Turn]: inactive during opponent's turn.
    r.end_turn();
    r.game.tick_declarative_effects();
    assert!(!r.game.has_keyword(host, Keyword::Retaliation));
    assert!(!r.game.has_keyword(y_ally, Keyword::Retaliation));
}
