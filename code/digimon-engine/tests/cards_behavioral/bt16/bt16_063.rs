//! BT16-063 Shakkoumon — behavioral tests.
//!
//! DNA Digivolution: Black Lv.4 + Yellow Lv.4: Cost 0.
//! (Rule) Trait: Has [Angel] type.
//! <Partition (Black Lv.4 & Yellow Lv.4)> (main + inherited).
//! [When Digivolving] Until the end of your opponent's turn, this Digimon isn't
//!   affected by the effects of their Digimon. Then, if DNA digivolving, place
//!   1 of your opponent's Digimon with as high or lower a level as the number
//!   of cards in your or their security stack at the bottom of their security
//!   stack.

use digimon_dsl::compiled::{CompiledAltPathKind, CompiledClause, CompiledScope};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectSourceKind, EffectTiming, Keyword};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT16-063";

fn mon(id: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c
}

#[test]
fn bt16_063_compiles_dna_partition_and_angel_rule_trait() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT16-063 loads")
        .build();
    let card = r.compiled_card(ID).expect("present in pack");
    assert!(card.traits.iter().any(|t| t == "Angel"), "(Rule) Trait: Angel");
    assert!(card
        .alt_paths
        .iter()
        .any(|p| matches!(p.kind, CompiledAltPathKind::DnaDigivolve)));
    let inh_part = card
        .effects
        .iter()
        .filter(|c| {
            matches!(
                c,
                CompiledClause::Declarative(
                    digimon_dsl::compiled::CompiledDeclarativeClause::Partition { scope, .. }
                ) if *scope == CompiledScope::Inherited
            )
        })
        .count();
    assert_eq!(inh_part, 1);

    let h = r.place_on_field(0, ID, None);
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(h, Keyword::Partition));
}

#[test]
fn bt16_063_when_digivolving_grants_opponent_digimon_immunity_until_opp_turn_end() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("OPP-LV4", CardColor::Red, 4, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 5])
        .security(1, &["FILLER"; 5])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let shak = r.place_on_field(0, ID, Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));

    // Ordinary (non-DNA) WhenDigivolving grants immunity but does NOT place opponent Digimon in security.
    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(shak));
    r.game.drain_effect_queue();
    assert!(r.pending_selection_view().is_none(), "no bottom-security pick without DNA");
    assert_eq!(r.battle_area_size(1), 1);

    assert!(r
        .game
        .permanent_is_unaffected_by_effect(shak, 1, EffectSourceKind::Digimon));
    assert!(!r
        .game
        .permanent_is_unaffected_by_effect(shak, 1, EffectSourceKind::Option));
    assert!(!r
        .game
        .permanent_is_unaffected_by_effect(shak, 0, EffectSourceKind::Digimon));

    // Survives end of own turn; expires at end of opponent's turn.
    r.end_turn();
    assert!(r
        .game
        .permanent_is_unaffected_by_effect(shak, 1, EffectSourceKind::Digimon));
    r.end_turn();
    assert!(!r
        .game
        .permanent_is_unaffected_by_effect(shak, 1, EffectSourceKind::Digimon));
}
