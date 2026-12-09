//! LM-016 Gammamon — Digimon, Purple, Lv.3, cost 3, 1000 DP. Traits: Ceratopsian.
//!
//! # Card text (official Bandai DB — data/card_bundles/LM-016.md)
//! [Digivolve] Purple Lv.2: Cost 0
//! [Digivolve] [Gurimon]: Cost 0
//! [All Turns] [Once Per Turn] When effects delete any of your other Digimon,
//!   this Digimon may digivolve into a Digimon card with [Gammamon] in its text
//!   in the trash without paying the cost.
//! Inherited Effect
//! [On Deletion] You may play 1 [Hiro Amanokawa] from your hand without paying
//!   the cost.

#![allow(dead_code)]

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, PlaySource};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "LM-016";

fn digimon(id: &str, name: &str, level: u8, color: CardColor, text: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(1000 * level as i32);
    c.play_cost = u16::from(level);
    c.colors = vec![color];
    c.effect_text = text.to_string();
    c
}

fn hiro() -> CardData {
    let mut c = make_test_card("HIRO", "Hiro Amanokawa");
    c.card_kind = CardKind::Tamer;
    c.play_cost = 4;
    c.colors = vec![CardColor::Red];
    c
}

fn builder() -> DebugRunnerBuilder {
    let mut gulus = digimon(
        "GULUS",
        "GulusGammamon",
        4,
        CardColor::Purple,
        "Has [Gammamon] in text.",
    );
    gulus.evo_costs = vec![EvoCost {
        card_color: 6, // Purple
        level: 3,
        memory_cost: 2,
    }];

    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("LM-016 YAML loads")
        .add_card(make_test_card("FILL", "Filler"))
        .add_card(digimon("GURIMON", "Gurimon", 2, CardColor::Red, ""))
        .add_card(digimon("LV2-PURPLE", "Lv2Purple", 2, CardColor::Purple, ""))
        .add_card(digimon("LV2-RED", "Lv2Red", 2, CardColor::Red, ""))
        .add_card(digimon("ALLY", "Ally", 3, CardColor::Purple, ""))
        .add_card(digimon("HOST", "Host", 4, CardColor::Purple, ""))
        .add_card(gulus)
        .add_card(hiro())
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(10)
}

#[test]
fn lm_016_digivolves_from_purple_lv2_or_gurimon_for_0() {
    for (base, expected) in [
        ("LV2-PURPLE", true),
        ("GURIMON", true),
        ("LV2-RED", false),
    ] {
        let mut r = builder().hand(0, &[CARD_ID]).start();
        r.game.turn_count = 1;
        r.game.current_phase = GamePhase::Main;
        let slot = r.place_on_field(0, base, Some(0)).index as usize;
        let legal = build_action_mask(&r.game, 0)[encode_digivolve(0, slot as u16) as usize] > 0.5;
        assert_eq!(legal, expected, "{base}");
        if expected {
            let mem = r.memory();
            assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
            assert_eq!(mem - r.memory(), 0, "{base} costs 0");
        }
    }
}

#[test]
fn lm_016_digivolves_from_trash_on_effect_deletion_but_not_battle_deletion() {
    // Battle deletion of ally -> must NOT trigger.
    let mut r_battle = builder().start();
    let _me_b = r_battle.place_on_field(0, CARD_ID, Some(0));
    let ally_b = r_battle.place_on_field(0, "ALLY", Some(0));
    r_battle.inject_trash(0, "GULUS");
    r_battle
        .game
        .delete_permanent_with_cause(ally_b, ReplacementCause::Battle);
    assert!(
        r_battle.pending_selection_view().is_none(),
        "battle deletion must not trigger 'When effects delete'"
    );

    // Effect deletion of ally -> triggers optional free digivolve into GULUS from trash.
    let mut r = builder().start();
    let me = r.place_on_field(0, CARD_ID, Some(0));
    let ally = r.place_on_field(0, "ALLY", Some(0));
    r.inject_trash(0, "GULUS");
    let mem = r.memory();

    r.game
        .delete_permanent_with_cause(ally, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection_view().is_some());
    let _ = r.accept_optional_trigger();
    if r.pending_selection_view().is_some() {
        r.choose_prompt_card("GULUS", None).unwrap();
    }
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), mem, "digivolved without paying the cost");
    assert_eq!(
        r.game.players[0].battle_area[me.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "GULUS"
    );
}

#[test]
fn lm_016_inherited_on_deletion_plays_hiro_amanokawa_from_hand_free() {
    let mut r = builder().hand(0, &["HIRO", "FILL"]).start();
    let stack = r.place_stack(0, &[CARD_ID, "HOST"]);
    let mem = r.memory();

    r.game
        .delete_permanent_with_cause(stack, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection_view().is_some());
    let _ = r.accept_optional_trigger();
    if r.pending_selection_view().is_some() {
        r.choose_prompt_card("HIRO", None).unwrap();
    }
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), mem, "free play");
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "HIRO"
    );
}
