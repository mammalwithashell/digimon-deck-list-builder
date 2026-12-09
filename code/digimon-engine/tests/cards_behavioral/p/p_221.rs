//! P-221 Chaosmon (Lv.7, Yellow/Purple, Unique):
//! - Standard digivolve: Yellow Lv.6 (cost 5), Purple Lv.6 (cost 5)
//! - [DNA Digivolve] Yellow Lv.6 + Purple/Black Lv.6: Cost 0
//! - <Security A. +1>
//! - <Partition (Yellow Lv.6 & Purple/Black Lv.6)>
//! - [When Digivolving] If DNA digivolving, until your opponent's turn ends,
//!   their effects don't affect this Digimon.
//! - [When Digivolving] [When Attacking] 1 of your opponent's Digimon gets
//!   -10000 DP until their turn ends.
//!
//! Synthetic boards only; no recorded-game data.
use digimon_engine::action::space::{DNA_DIGIVOLVE_START, REPLACEMENT_ACCEPT};
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "P-221";

fn mon(id: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 10;
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-221 loads from embedded pack")
        .add_card(mon("YEL-6", 6, CardColor::Yellow, 11000))
        .add_card(mon("PUR-6", 6, CardColor::Purple, 11000))
        .add_card(mon("BLK-6", 6, CardColor::Black, 11000))
        .add_card(mon("OPP-BIG", 6, CardColor::Red, 12000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, hand)
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r
}

#[test]
fn p_221_metadata_and_security_attack_plus_one() {
    let mut r = base(&[]);
    let h = r.place_on_field(0, ID, Some(0));
    r.game.tick_declarative_effects();
    let sa = r.game.effective_security_strike(h);
    assert_eq!(sa, 2, "P-221 Chaosmon should have Security A.+1 (base 1 + 1 = 2)");
}

#[test]
fn p_221_dna_digivolve_yellow_and_black_grants_immunity_and_minus_10k() {
    let mut r = base(&[ID]);
    r.place_on_field(0, "YEL-6", Some(0));
    r.place_on_field(0, "BLK-6", Some(0));
    let opp = r.place_on_field(1, "OPP-BIG", Some(0));

    let mask = build_action_mask(&r.game, 0);
    let dna_action = DNA_DIGIVOLVE_START;
    assert!(
        mask[dna_action as usize] > 0.5,
        "DNA digivolve P-221 over Yellow Lv.6 + Black Lv.6 should be legal"
    );

    r.game.decode_action(dna_action, 0);
    // Pick first DNA material (slot 0 = YEL-6) and second DNA material (slot 1 = BLK-6).
    let v1 = r.pending_selection_view().expect("first DNA material");
    r.execute_action(0, v1.valid_action_ids[0]).unwrap();
    let v2 = r.pending_selection_view().expect("second DNA material");
    r.execute_action(0, v2.valid_action_ids[0]).unwrap();

    // Two [When Digivolving] clauses trigger simultaneously (TriggerOrder) -> resolve both.
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(0, v.valid_action_ids[0]).unwrap();
    }

    assert_eq!(r.game.memory, 5, "DNA digivolve cost is 0");
    assert_eq!(
        r.game.effective_dp(opp),
        Some(2000),
        "Opponent's 12000 DP Digimon should drop to 2000 DP (-10000)"
    );
    let chaos = r.game.players[0]
        .battle_area
        .iter()
        .enumerate()
        .find(|(_, p)| p.top_card().card_id(&r.game.card_data) == ID)
        .map(|(i, _)| digimon_engine::permanent::PermanentHandle {
            player: 0,
            index: i as u8,
        })
        .expect("Chaosmon on field");
    assert!(
        r.game.permanent_is_unaffected_by_effect(
            chaos,
            1,
            digimon_engine::enums::EffectSourceKind::Digimon
        ),
        "DNA-digivolved P-221 must be immune to opponent Digimon effects"
    );
    assert!(
        r.game.permanent_is_unaffected_by_effect(
            chaos,
            1,
            digimon_engine::enums::EffectSourceKind::Option
        ),
        "DNA-digivolved P-221 must be immune to opponent Option effects"
    );
}

#[test]
fn p_221_when_attacking_reduces_opponent_dp_by_10000() {
    let mut r = base(&[]);
    let chaos = r.place_on_field(0, ID, Some(0));
    let opp = r.place_on_field(1, "OPP-BIG", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(chaos));
    r.game.drain_effect_queue();
    let v = r.pending_selection_view().expect("select target for -10000 DP");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();

    assert_eq!(r.game.effective_dp(opp), Some(2000));
}

#[test]
fn p_221_partition_plays_yellow_and_purple_lv6_sources_on_opponent_effect_deletion() {
    let mut r = base(&[]);
    let chaos = r.place_stack(0, &["YEL-6", "PUR-6", ID]);

    // Opponent effect deletion triggers <Partition (Yellow Lv.6 & Purple/Black Lv.6)>.
    r.game.delete_permanent_with_cause(
        chaos,
        digimon_engine::replacement::ReplacementCause::OpponentEffect,
    );
    if let Some(v) = r.pending_selection_view() {
        if v.valid_action_ids.contains(&REPLACEMENT_ACCEPT) {
            r.execute_action(0, REPLACEMENT_ACCEPT).unwrap();
        }
    }
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(0, v.valid_action_ids[0]).unwrap();
    }

    let field_ids: Vec<String> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data).to_string())
        .collect();
    assert!(
        field_ids.contains(&"YEL-6".to_string()) && field_ids.contains(&"PUR-6".to_string()),
        "Partition should play both Yellow Lv.6 and Purple Lv.6 from sources; field={:?}",
        field_ids
    );
}
