//! BT13-098 Richard Sampson — behavioral tests.
//!
//! When an effect trashes this card from the security stack, you may play this
//!   card without paying the cost.
//! [Start of Your Main Phase] If there're 6 or fewer total cards in both
//!   players' security stacks, gain 1 memory.
//! [Main] If there're 6 or fewer total cards in both players' security stacks,
//!   by suspending this Tamer, 1 of your [Kudamon] may digivolve into
//!   [Kentaurosmon] in the hand for the digivolution cost, ignoring its level.
//! [Security] Play this card without paying the cost.

use digimon_engine::action::{
    build_action_mask,
    space::{FIELD_EFFECT_SLOT_FOR_MAIN, FIELD_EFFECT_START, PASS},
};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::effect_context::EffectContext;
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT13-098";

fn kudamon() -> CardData {
    let mut c = make_test_card("KUDA", "Kudamon");
    c.card_kind = CardKind::Digimon;
    c.level = Some(3);
    c.colors = vec![CardColor::Yellow];
    c.dp = Some(1000);
    c.play_cost = 3;
    c
}

#[test]
fn bt13_098_on_discard_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT13-098 loads")
        .add_card(kudamon())
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &[ID])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);

    let opp = r.place_on_field(1, "KUDA", Some(0));
    let src_card = r.top_card(opp);
    r.game.set_effect_source_player_for_test(Some(1));
    {
        let mut ctx = EffectContext::new(&mut r.game, src_card, Some(opp), 1);
        assert!(ctx.trash_top_security(0));
    }
    r.game.set_effect_source_player_for_test(None);

    let v = r
        .pending_selection_view()
        .expect("trashing BT13-098 from security by effect must offer play");
    let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(v.selecting_player, pick).unwrap();

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
    assert_eq!(r.memory(), 3, "played free");
}

#[test]
fn bt13_098_somp_gains_1_and_main_warps_kudamon_into_kentaurosmon_ignoring_level() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .unwrap()
        .dsl_card("BT13-046")
        .expect("BT13-046 Kentaurosmon loads")
        .add_card(kudamon())
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 3])
        .security(1, &["FILLER"; 3])
        .hand(0, &["BT13-046"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let richard = r.place_on_field(0, ID, Some(0));
    r.place_on_field(0, "KUDA", Some(0));

    // SOMP with total security = 6 -> +1 memory (5 -> 6).
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(richard),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 6);

    // [Main] suspend Richard -> warp Lv.3 Kudamon into Lv.6 Kentaurosmon (cost 5, ignoring level).
    let main_action = FIELD_EFFECT_START + FIELD_EFFECT_SLOT_FOR_MAIN;
    assert_eq!(build_action_mask(&r.game, 0)[main_action as usize], 1.0);
    r.game.decode_action(main_action, 0);
    while let Some(v) = r.pending_selection_view() {
        let pick = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, pick).unwrap();
    }

    assert!(r.game.players[0].battle_area[0].is_suspended, "Richard suspended");
    assert_eq!(
        r.game.players[0].battle_area[1].top_card().card_id(&r.game.card_data),
        "BT13-046",
        "Kudamon digivolved into Kentaurosmon ignoring level"
    );
}
