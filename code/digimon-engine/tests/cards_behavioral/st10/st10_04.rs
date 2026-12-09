//! ST10-04 Gatomon — Digimon, Lv.4, Yellow/Purple, DP 4000, Cost 5.
//! Traits: Holy Beast. Form: Champion. Attribute: Vaccine.
//!
//! Printed text (official Bandai DB):
//!   [On Play] Reveal the top 3 cards of your deck. Add 1 yellow Digimon card
//!     and 1 purple Digimon card among them to your hand. Place the remaining
//!     cards at the bottom of your deck in any order.
//!   [Your Turn] When this Digimon would digivolve into a card with [Archangel]
//!     or [Fallen Angel] in its traits, reduce the memory cost of the
//!     digivolution by 2.
//!   Inherited Effect:
//!   [End of Your Turn] You may DNA digivolve this Digimon and one of your other
//!     Digimon in play into a Digimon card in your hand by paying its DNA
//!     digivolve cost.

use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, PlaySource};
use digimon_engine::selection::TriggerSource;

const ID: &str = "ST10-04";

fn make_mon(id: &str, level: u8, color: CardColor, traits: &[&str], evo_cost: Option<u16>) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(i32::from(level) * 1200);
    c.colors = vec![color];
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    if let Some(cost) = evo_cost {
        c.evo_costs.push(EvoCost {
            card_color: color as u8,
            level: level.saturating_sub(1),
            memory_cost: cost,
        });
    }
    c
}

#[test]
fn st10_04_on_play_reveals_3_adds_yellow_and_purple_digimon_bottoms_rest() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST10-04 YAML loads")
        .add_card(make_mon("Y-DIGI", 3, CardColor::Yellow, &[], None))
        .add_card(make_mon("P-DIGI", 3, CardColor::Purple, &[], None))
        .add_card(make_mon("R-MISS", 3, CardColor::Red, &[], None))
        .deck(0, &["R-MISS", "R-MISS", "R-MISS", "P-DIGI", "Y-DIGI"])
        .deck(1, &["R-MISS"; 6])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let gato = r.place_on_field(0, ID, Some(0));
    let hand_before = r.hand_size(0);

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(gato));
    r.game.drain_effect_queue();

    r.choose_prompt_card("Y-DIGI", None).expect("pick yellow digimon");
    r.choose_prompt_card("P-DIGI", None).expect("pick purple digimon");
    let _ = r.auto_resolve();

    assert_eq!(r.hand_size(0), hand_before + 2);
    assert!(r.game.players[0].hand.iter().any(|c| c.card_id(&r.game.card_data) == "Y-DIGI"));
    assert!(r.game.players[0].hand.iter().any(|c| c.card_id(&r.game.card_data) == "P-DIGI"));
    assert_eq!(
        r.game.players[0].deck[0].card_id(&r.game.card_data),
        "R-MISS",
        "unpicked card placed on bottom of deck"
    );
}

#[test]
fn st10_04_reduces_digivolution_cost_by_2_for_archangel_and_fallen_angel_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST10-04 YAML loads")
        .add_card(make_mon("ARCHANGEL", 5, CardColor::Yellow, &["Archangel"], Some(3)))
        .add_card(make_mon("FALLEN", 5, CardColor::Purple, &["Fallen Angel"], Some(3)))
        .add_card(make_mon("DRAGON", 5, CardColor::Yellow, &["Dragon"], Some(3)))
        .hand(0, &["ARCHANGEL", "FALLEN", "DRAGON"])
        .deck(0, &["DRAGON"; 10])
        .deck(1, &["DRAGON"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let g1 = r.place_on_field(0, ID, Some(0));
    let g2 = r.place_on_field(0, ID, Some(0));
    let g3 = r.place_on_field(0, ID, Some(0));

    // Archangel: cost 3 - 2 = 1.
    let m0 = r.memory();
    r.game.digivolve_from_hand(0, 0, g1.index as usize, PlaySource::ByHand);
    assert_eq!(r.memory(), m0 - 1, "Archangel digivolve cost reduced by 2");

    // Fallen Angel: cost 3 - 2 = 1.
    let m1 = r.memory();
    r.game.digivolve_from_hand(0, 0, g2.index as usize, PlaySource::ByHand);
    assert_eq!(r.memory(), m1 - 1, "Fallen Angel digivolve cost reduced by 2");

    // Non-Archangel/Fallen Angel: pays full cost 3.
    let m2 = r.memory();
    r.game.digivolve_from_hand(0, 0, g3.index as usize, PlaySource::ByHand);
    assert_eq!(r.memory(), m2 - 3, "Dragon pays full digivolve cost 3");
}
