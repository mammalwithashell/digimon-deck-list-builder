//! ST10-02 Salamon — Digimon, Lv.3, Yellow, DP 2000, Cost 3.
//! Traits: Mammal. Form: Rookie. Attribute: Vaccine.
//!
//! Printed text (official Bandai DB):
//!   Inherited Effect:
//!   [End of Your Turn] You may DNA digivolve this Digimon and one of your other
//!     Digimon in play into a Digimon card in your hand by paying its DNA
//!     digivolve cost.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_dna_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const ID: &str = "ST10-02";

fn lv5_digi(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(5);
    c.dp = Some(7000);
    c.colors = vec![color];
    c
}

#[test]
fn st10_02_digivolves_from_yellow_or_purple_lv2_for_0() {
    assert_single_route(ID, base("Y2", "Yellow Egg", 2, &[CardColor::Yellow], &[]), 0);
    assert_single_route(ID, base("P2", "Purple Egg", 2, &[CardColor::Purple], &[]), 0);
    assert_not_offered(ID, base("R2", "Red Egg", 2, &[CardColor::Red], &[]));
}

#[test]
fn st10_02_inherited_eot_dna_digivolves_carrier_and_partner_into_hand_dna_card() {
    let dna_target = make_test_dna_card("DNA-MASTI", "Mastemon", 5, 5, 0);
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST10-02 YAML loads")
        .add_card(lv5_digi("Y-LV5", CardColor::Yellow))
        .add_card(lv5_digi("P-LV5", CardColor::Purple))
        .add_card(dna_target)
        .hand(0, &["DNA-MASTI"])
        .deck(0, &["Y-LV5"; 6])
        .deck(1, &["Y-LV5"; 6])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let carrier = r.place_stack(0, &[ID, "Y-LV5"]);
    r.place_on_field(0, "P-LV5", Some(0));

    r.game.enqueue_triggered(
        EffectTiming::EndOfYourTurn,
        TriggerSource::Permanent(carrier),
    );
    r.game.drain_effect_queue();

    // Accept the EOT DNA digivolve and resolve the partner + DNA target picks.
    r.auto_resolve().expect("resolve EOT DNA digivolve");

    assert_eq!(r.battle_area_size(0), 1, "two Lv.5 materials merged into DNA Digimon");
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "DNA-MASTI"
    );
}
