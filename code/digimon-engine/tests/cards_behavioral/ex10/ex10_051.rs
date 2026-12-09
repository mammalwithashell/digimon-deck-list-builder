//! EX10-051 Mummymon — Digimon, Lv.5, Purple/Black, 6000 DP, Cost 6.
//!
//! [On Play] By trashing 1 card in your hand, <De-Digivolve 1> 1 of your
//! opponent's Digimon.
//! [On Deletion] You may play 1 Tamer card with [Myotismon] in its text from
//! your trash without paying the cost. This effect can't play cards with the
//! same name as any of your Tamers.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

fn make_mon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(5000);
    c.play_cost = 5;
    c.colors = vec![CardColor::Purple];
    c
}

fn make_tamer(id: &str, name: &str, effect_text: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.colors = vec![CardColor::Purple];
    c.effect_text = effect_text.to_string();
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-051")
        .expect("EX10-051 YAML compiles")
        .add_card(make_mon("OPP-LV3", "OppLv3", 3))
        .add_card(make_mon("OPP-LV4", "OppLv4", 4))
        .add_card(make_mon("PAD", "Pad", 3))
        .add_card(make_tamer(
            "OIKAWA",
            "Yukio Oikawa",
            "[Your Turn] When a [Myotismon] is played, gain 1 memory.",
        ))
        .add_card(make_tamer(
            "OIKAWA-2",
            "Yukio Oikawa",
            "[On Play] Reveal 3 for [Myotismon].",
        ))
        .add_card(make_tamer(
            "OTHER-TAMER",
            "Matt Ishida",
            "[Start of Your Turn] Set memory to 3.",
        ))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_051_on_play_trashes_1_hand_and_de_digivolves_1() {
    let mut r = setup();
    r.add_to_hand(0, "PAD");
    let opp = r.place_stack(1, &["OPP-LV3", "OPP-LV4"]);
    let me = r.place_on_field(0, "EX10-051", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();

    let v1 = r.pending_selection_view().expect("hand discard prompt");
    r.execute_action(v1.selecting_player, v1.valid_action_ids[0])
        .expect("trash PAD");
    let v2 = r.pending_selection_view().expect("opp De-Digivolve prompt");
    r.execute_action(v2.selecting_player, v2.valid_action_ids[0])
        .expect("De-Digivolve opp");

    assert_eq!(r.trash_size(0), 1);
    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-LV3",
        "opponent Digimon de-digivolved from Lv4 to Lv3"
    );
}

#[test]
fn ex10_051_on_deletion_plays_myotismon_text_tamer_not_sharing_name() {
    let mut r = setup();
    r.inject_trash(0, "OIKAWA");
    r.inject_trash(0, "OTHER-TAMER");
    let me = r.place_on_field(0, "EX10-051", Some(0));

    r.game
        .delete_permanent_with_cause(me, ReplacementCause::OpponentEffect);
    let v = r.pending_selection_view().expect("trash tamer play prompt");
    assert_eq!(
        v.valid_action_ids.len(),
        1,
        "only Myotismon-text Tamer is eligible"
    );
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("play OIKAWA");

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OIKAWA"
    );
}

#[test]
fn ex10_051_on_deletion_blocks_same_name_tamer_already_on_field() {
    let mut r = setup();
    r.place_on_field(0, "OIKAWA", Some(0));
    r.inject_trash(0, "OIKAWA-2"); // same card name "Yukio Oikawa"
    let me = r.place_on_field(0, "EX10-051", Some(0));

    r.game
        .delete_permanent_with_cause(me, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection().is_none(),
        "same-name Tamer in trash cannot be played"
    );
    assert_eq!(r.battle_area_size(0), 1);
}
