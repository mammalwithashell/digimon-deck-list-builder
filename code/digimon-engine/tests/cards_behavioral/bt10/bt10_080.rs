//! BT10-080 SkullBaluchimon — Digimon, Lv.5, Purple, DP 7000, Cost 7.
//!
//! Printed text (data/card_bundles/BT10-080.md):
//!   When one of your effects trashes this card in your hand, if it's your
//!     turn, 1 of your Digimon may digivolve into 1 purple Digimon card with
//!     [Undead] or [Dark Animal] in its traits from your trash for its
//!     digivolution cost.
//!   [When Digivolving] If digivolving from the trash, this Digimon gains
//!     "[On Deletion] Delete 1 of your opponent's Digimon." until the end of
//!     your opponent's turn.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming, PlaySource};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT10-080";

const OWN_TRASHER_YAML: &str = r#"
card: T-OWNTRASH
name: OwnTrasher
kind: digimon
level: 3
color: [purple]
cost: 3
dp: 3000
traits: []
effects:
  - when: on_play
    summary: "[On Play] Trash 1 card in your hand"
    process:
      - select_hand:
          of: you
          bind_as: gone
          filter: {}
          prompt: "Trash 1 card in your hand"
      - trash_from_hand_by_index: { of: you, hand_index: gone }
"#;

const OPP_TRASHER_YAML: &str = r#"
card: T-OPPTRASH
name: OppTrasher
kind: digimon
level: 3
color: [purple]
cost: 3
dp: 3000
traits: []
effects:
  - when: on_play
    summary: "[On Play] Trash 1 card in your opponent's hand"
    process:
      - select_hand:
          of: opponent
          bind_as: gone
          filter: {}
          prompt: "Trash 1 card in your opponent's hand"
      - trash_from_hand_by_index: { of: opponent, hand_index: gone }
"#;

fn mon(id: &str, name: &str, color: CardColor, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![color];
    c.dp = Some(5000);
    c.play_cost = 5;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT10-080 YAML loads")
        .from_dsl_yaml(OWN_TRASHER_YAML)
        .expect("own trasher loads")
        .from_dsl_yaml(OPP_TRASHER_YAML)
        .expect("opp trasher loads")
        .add_card(mon("PURPLE4", "PurpleFour", CardColor::Purple, 4, &["Undead"]))
        .add_card(mon("OPP-D", "OppDigimon", CardColor::Red, 4, &[]))
        .add_card(mon("FILL", "Filler", CardColor::Purple, 3, &[]))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
        .start();
    r.set_first_player(0);
    r
}

#[test]
fn bt10_080_trashed_by_own_effect_digivolves_from_trash_and_grants_on_deletion() {
    let mut r = setup();
    let host = r.place_on_field(0, "PURPLE4", Some(0));
    let _opp = r.place_on_field(1, "OPP-D", Some(0));
    r.add_to_hand(0, CARD_ID);

    let trasher = r.place_on_field(0, "T-OWNTRASH", Some(0));
    let mem_before = r.memory();
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(trasher));
    r.game.drain_effect_queue();

    // Trash BT10-080 from hand with own effect.
    r.choose_prompt_card(CARD_ID, None).expect("trash SkullBaluchimon");

    // BT10-080's trash-scoped on_discard_hand triggers on your turn (collapses directly into host select).
    assert!(r.pending_is_optional(), "BT10-080 trash trigger is optional");

    // Pick PURPLE4 to digivolve, then pick BT10-080 from trash (cost 3).
    r.choose_prompt_card("PURPLE4", None).expect("select PURPLE4 host");
    r.choose_prompt_card(CARD_ID, None).expect("select BT10-080 in trash");
    r.auto_resolve().unwrap();

    assert_eq!(
        r.game.players[0].battle_area[host.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID,
        "PURPLE4 digivolved into SkullBaluchimon from trash"
    );
    assert_eq!(mem_before - r.memory(), 3, "paid printed digivolution cost 3");

    // Now delete SkullBaluchimon: the granted [On Deletion] deletes OPP-D!
    r.game.delete_permanent_with_effects(host);
    r.game.drain_effect_queue();
    r.choose_prompt_card("OPP-D", None)
        .expect("granted [On Deletion] deletes opponent Digimon");
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 0, "OPP-D deleted by granted [On Deletion]");
}

#[test]
fn bt10_080_when_digivolving_from_hand_does_not_grant_on_deletion() {
    let mut r = setup();
    let host = r.place_on_field(0, "PURPLE4", Some(0));
    let _opp = r.place_on_field(1, "OPP-D", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);

    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, host.index as usize, PlaySource::ByHand));
    r.auto_resolve().unwrap();

    assert_eq!(
        r.game.players[0].battle_area[host.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );

    // Deleting SkullBaluchimon digivolved from hand must NOT grant [On Deletion].
    r.game.delete_permanent_with_effects(host);
    r.game.drain_effect_queue();
    assert!(
        r.pending_selection().is_none(),
        "digivolving from hand must not grant [On Deletion]"
    );
    assert_eq!(r.battle_area_size(1), 1, "OPP-D survives");
}

#[test]
fn bt10_080_trashed_by_opponents_effect_does_not_trigger() {
    let mut r = setup();
    let _host = r.place_on_field(0, "PURPLE4", Some(0));
    r.add_to_hand(0, CARD_ID);

    let opp_trasher = r.place_on_field(1, "T-OPPTRASH", Some(0));
    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(opp_trasher));
    r.game.drain_effect_queue();
    r.choose_prompt_card(CARD_ID, None)
        .expect("opponent trashes BT10-080 from P0 hand");

    assert!(
        r.pending_selection().is_none(),
        "opponent's effect trashing BT10-080 must NOT trigger its own-effect clause"
    );
}
