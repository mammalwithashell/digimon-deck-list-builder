//! ST14-10 Beelzemon: Blast Mode — Digimon, Lv.7, Purple, DP 14000, Cost 14.
//! Traits: Demon Lord. Form: Mega. Attribute: Virus.
//!
//! Printed text (official Bandai DB):
//!   When this card is trashed from your deck, delete 1 of your opponent's level
//!     3 or lower Digimon. For every 10 cards in your trash, increase the
//!     highest level this effect can choose by 1.
//!   [When Digivolving] Unsuspend this Digimon. If you have 20 or more cards in
//!     your trash, gain 3 memory.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const ID: &str = "ST14-10";

const MILLER_YAML: &str = r#"
card: TEST-MILLER
name: "Test Miller"
kind: digimon
level: 3
color: [purple]
cost: 3
dp: 2000
effects:
  - when: on_play
    summary: "[On Play] Trash top card of deck"
    process:
      - trash_from_top: { of: you, count: 1 }
"#;

fn opp_digi(id: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(i32::from(level) * 1500);
    c.colors = vec![CardColor::Red];
    c
}

#[test]
fn st14_10_trashed_from_deck_scales_max_delete_level_by_1_per_10_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST14-10 YAML loads")
        .from_dsl_yaml(MILLER_YAML)
        .expect("helper miller YAML compiles")
        .add_card(opp_digi("OPP-LV4", 4))
        .add_card(opp_digi("OPP-LV5", 5))
        .add_card(opp_digi("PAD", 3))
        .deck(0, &["PAD", "PAD", ID])
        .deck(1, &["PAD"; 6])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    // Seed 9 cards in trash so milling ST14-10 brings trash to 10 -> max level = 3 + 1 = 4!
    for _ in 0..9 {
        r.inject_trash(0, "PAD");
    }
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV5", Some(0));
    let miller = r.place_on_field(0, "TEST-MILLER", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();

    // At 10 cards in trash (including milled ST14-10), max level is 4: OPP-LV4 eligible, OPP-LV5 excluded.
    let view = r
        .pending_selection_view()
        .expect("milled ST14-10 must prompt to delete opponent Digimon");
    assert!(!view.is_optional);
    assert_eq!(view.valid_action_ids.len(), 1, "only OPP-LV4 is eligible at 10 trash");
    let pick = *view.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick).expect("delete OPP-LV4");

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV5"
    );
}

#[test]
fn st14_10_wd_unsuspends_and_gains_3_memory_only_at_20_or_more_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST14-10 YAML loads")
        .add_card(opp_digi("PAD", 3))
        .memory(2)
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let host = r.place_field_stack(0, &[ID], true, 0);
    for _ in 0..19 {
        r.inject_trash(0, "PAD");
    }

    // 19 trash -> unsuspends, NO memory gain.
    let mem_before_19 = r.memory();
    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();
    assert!(!r.game.players[0].battle_area[host.index as usize].is_suspended);
    assert_eq!(r.memory(), mem_before_19, "19 trash must not gain 3 memory");

    // 20 trash -> unsuspends AND gains 3 memory.
    r.inject_trash(0, "PAD");
    r.game.players[0].battle_area[host.index as usize].is_suspended = true;
    let mem_before_20 = r.memory();
    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();
    assert!(!r.game.players[0].battle_area[host.index as usize].is_suspended);
    assert_eq!(r.memory(), mem_before_20 + 3, "20 trash must gain 3 memory");
}
