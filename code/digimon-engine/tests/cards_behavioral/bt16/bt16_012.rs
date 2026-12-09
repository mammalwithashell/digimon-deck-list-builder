//! BT16-012 Silphymon — behavioral tests.
//!
//! DNA Digivolution: Red Lv.4 + Yellow Lv.4: Cost 0.
//! <Partition (Red Lv.4 & Yellow Lv.4)> (main + inherited).
//! [When Digivolving] If DNA digivolving, 1 of your opponent's Digimon gets
//!   -7000 DP until the end of their turn.
//! [When Digivolving][When Attacking] Delete 1 of your opponent's Digimon with
//!   4000 DP or less.

use digimon_dsl::compiled::{CompiledAltPathKind, CompiledClause, CompiledScope};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT16-012";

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
fn bt16_012_compiles_dna_path_and_dual_partition_and_grants_partition() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT16-012 loads")
        .build();
    let card = r.compiled_card(ID).expect("present in pack");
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
fn bt16_012_non_dna_when_digivolving_deletes_4000_dp_without_7000_debuff() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .add_card(mon("OPP-4K", CardColor::Blue, 4, 4000))
        .add_card(mon("OPP-9K", CardColor::Blue, 5, 9000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let silphy = r.place_on_field(0, ID, Some(0));
    r.place_on_field(1, "OPP-4K", Some(0));
    let opp9k = r.place_on_field(1, "OPP-9K", Some(0));

    // Ordinary (non-DNA) WhenDigivolving: skips -7000 DP, still deletes <=4000 DP.
    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(silphy));
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r.battle_area_size(1), 1, "4000 DP deleted");
    assert_eq!(
        r.effective_dp(r.perm_handle(1, 0)),
        Some(9000),
        "no -7000 DP without DNA origin"
    );
    let _ = opp9k;
}
