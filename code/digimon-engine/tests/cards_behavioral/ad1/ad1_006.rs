use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::effect_context::EffectContext;
use digimon_engine::enums::{CardKind, EffectTiming, Expiry};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "AD1-006";

fn digimon(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut card = make_test_card_with_level(id, name, level);
    card.card_kind = CardKind::Digimon;
    card.dp = Some(dp);
    card
}

fn runner() -> DebugRunner {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("AD1-006 YAML loads")
        .add_card(digimon("BUFF-SRC", "BuffSource", 5, 5000))
        .add_card(digimon("ELIGIBLE", "Eligible", 6, 15000))
        .add_card(digimon("TOO-BIG", "TooBig", 6, 17000))
        .memory(10)
        .start()
}

#[test]
fn ad1_006_current_dp_filter_uses_buffed_acting_digimon() {
    let mut runner = runner();
    let x7 = runner.place_stack(0, &["BUFF-SRC", CARD_ID]);
    {
        let source_card = runner.game.players[0].battle_area[x7.index as usize]
            .top_card()
            .handle();
        let mut ctx = EffectContext::new(&mut runner.game, source_card, Some(x7), 0);
        ctx.add_dp_modifier(x7, 3000, Expiry::EndOfTurn);
    }
    let eligible = runner.place_on_field(1, "ELIGIBLE", Some(0));
    let too_big = runner.place_on_field(1, "TOO-BIG", Some(0));

    runner
        .game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(x7));
    runner.game.drain_effect_queue();

    let pending = runner
        .pending_selection()
        .expect("optional bottom-deck target selection should install");
    assert!(pending.is_optional);
    assert!(pending
        .valid_action_ids
        .contains(&encode_attack(0, eligible.index as u16)));
    assert!(!pending
        .valid_action_ids
        .contains(&encode_attack(0, too_big.index as u16)));
}

#[test]
fn ad1_006_would_leave_places_xros_sources_under_tamer_and_plays_one_free() {
    let mut xros_a = digimon("XROS-A", "Ballistamon", 4, 4000);
    xros_a.traits = vec!["Xros Heart".into()];
    let mut xros_b = digimon("XROS-B", "Dorulumon", 4, 4000);
    xros_b.traits = vec!["Xros Heart".into()];
    let mut tamer = make_test_card_with_level("TAMER", "Taiki", 0);
    tamer.card_kind = CardKind::Tamer;
    tamer.level = None;

    let mut runner = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("AD1-006 YAML loads")
        .add_card(xros_a)
        .add_card(xros_b)
        .add_card(tamer)
        .memory(5)
        .start();
    runner.skip_mulligan();
    let _tamer_h = runner.place_on_field(0, "TAMER", Some(0));
    let x7 = runner.place_stack(0, &["XROS-A", "XROS-B", CARD_ID]);

    runner.game.delete_permanent_with_effects(x7);
    runner.game.drain_effect_queue();

    // Replacement prompt installs for AD1-006's [All Turns] leave clause.
    let pending = runner
        .pending_selection()
        .expect("AD1-006 leave replacement must install");
    assert!(pending.is_optional);
    // Accept replacement
    let accept = pending.valid_action_ids[0];
    runner.game.decode_action(accept, 0);
    runner.game.drain_effect_queue();
    // Pick 1 source to tuck under Tamer, then PASS multi-select
    let p_tuck = runner
        .pending_selection()
        .expect("material tuck selection must install");
    let first_mat = p_tuck.valid_action_ids[0];
    runner.game.decode_action(first_mat, 0);
    if let Some(p_more) = runner.pending_selection() {
        if p_more.is_optional {
            runner.game.decode_action(digimon_engine::action::space::PASS, 0);
        }
    }
    runner.game.drain_effect_queue();
    // Pick the Tamer if prompted
    if let Some(p_tamer) = runner.pending_selection() {
        let tid = p_tamer.valid_action_ids[0];
        runner.game.decode_action(tid, 0);
        runner.game.drain_effect_queue();
    }
    // Pick remaining source to play free
    if let Some(p_play) = runner.pending_selection() {
        let play_id = p_play.valid_action_ids[0];
        runner.game.decode_action(play_id, 0);
        runner.game.drain_effect_queue();
    }
    let tamer_perm = runner.game.players[0]
        .battle_area
        .iter()
        .find(|p| p.top_card().card_id(&runner.game.card_data) == "TAMER")
        .expect("Tamer stays on field");
    assert!(
        tamer_perm.card_sources.len() >= 2,
        "at least 1 Xros Heart source must be tucked under the Tamer"
    );
    assert!(
        runner.game.players[0]
            .battle_area
            .iter()
            .any(|p| matches!(p.top_card().card_id(&runner.game.card_data), "XROS-A" | "XROS-B")),
        "remaining Xros Heart source must be played free"
    );
}
