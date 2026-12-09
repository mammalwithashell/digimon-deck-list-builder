//! EX10-045 Tuwarmon — Digimon, Lv.4, Purple/Black, 7000 DP, Cost 7.
//!
//! [Digivolve] [Damemon]: Cost 1
//! [DigiXros -2] [Damemon] x [ChuuChuumon]
//! <Rush> <Collision>
//! [On Play] [When Digivolving] [When Attacking] [Once Per Turn] By trashing
//! any 1 digivolution card of your [Bagra Army] trait Digimon, 1 of your
//! [Bagra Army] trait Digimon gains <Blocker> and <Retaliation> until your
//! opponent's turn ends.
//! [On Deletion] <Save>
//! Inherited: When effects trash this card from a [Bagra Army] trait Digimon's
//! digivolution cards, <Draw 1>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

fn make_mon(id: &str, name: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(4000);
    c.play_cost = 4;
    c.colors = vec![CardColor::Purple];
    c.traits = traits.iter().map(|s| (*s).to_string()).collect();
    c
}

fn setup() -> DebugRunner {
    let mut tamer = make_test_card("TAMER", "Tamer");
    tamer.card_kind = CardKind::Tamer;
    tamer.level = None;
    tamer.dp = None;
    tamer.colors = vec![CardColor::Purple];

    let mut r = DebugRunner::builder()
        .dsl_card("EX10-045")
        .expect("EX10-045 YAML compiles")
        .add_card(make_mon("DAMEMON", "Damemon", 3, &["Bagra Army"]))
        .add_card(make_mon("BAGRA-HOST", "BagraHost", 5, &["Bagra Army"]))
        .add_card(make_mon("NON-BAGRA", "PlainHost", 5, &["Beast"]))
        .add_card(make_mon("PAD", "Pad", 3, &["Evil"]))
        .add_card(tamer)
        .deck(0, &["PAD"; 12])
        .deck(1, &["PAD"; 12])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_045_has_rush_collision_and_alt_digivolve_from_damemon_for_1() {
    let mut r = setup();
    let base = r.place_on_field(0, "DAMEMON", Some(0));
    let idx = r.add_to_hand(0, "EX10-045");
    let _ = r
        .game
        .digivolve_from_hand(0, idx, base.index as usize, PlaySource::ByDigivolve);
    if r.pending_kind() == Some(digimon_engine::selection::SelectionKind::EffectChoice) {
        let act = r.pending_selection_view().unwrap().valid_action_ids[0];
        r.execute_action(0, act).unwrap();
    }
    assert_eq!(r.memory(), 9, "digivolving onto Damemon costs 1");
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(base, Keyword::Rush));
    assert!(r.game.has_keyword(base, Keyword::Collision));
}

#[test]
fn ex10_045_op_trashes_bagra_source_grants_blocker_retaliation_and_triggers_inherited_draw() {
    let mut r = setup();
    // Place a Bagra Army host with EX10-045 as its digivolution card so trashing
    // it also verifies EX10-045's inherited <Draw 1> trigger!
    let host = r.place_stack(0, &["EX10-045", "BAGRA-HOST"]);
    let me = r.place_on_field(0, "EX10-045", Some(0));
    let hand_before = r.hand_size(0);

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();

    r.accept_optional_trigger().expect("accept OPT clause");
    // Choose Bagra Army permanent with >=1 source (only `host`).
    let v1 = r.pending_selection_view().expect("select source host");
    r.execute_action(v1.selecting_player, v1.valid_action_ids[0])
        .expect("pick host");
    // Trash its 1 source (EX10-045).
    let v2 = r.pending_selection_view().expect("select source card");
    r.execute_action(v2.selecting_player, v2.valid_action_ids[0])
        .expect("trash source");
    // Pick Bagra Army Digimon to gain Blocker & Retaliation (pick `me`).
    r.choose_prompt_card("EX10-045", None).expect("buff self");

    assert!(r.pending_selection().is_none());
    assert!(r.game.has_keyword(me, Keyword::Blocker));
    assert!(r.game.has_keyword(me, Keyword::Retaliation));
    assert_eq!(
        r.game.players[0].battle_area[host.index as usize]
            .card_sources
            .len(),
        1,
        "source trashed from host"
    );
    assert_eq!(
        r.hand_size(0),
        hand_before + 1,
        "inherited effect drew 1 when EX10-045 was trashed from Bagra Army Digimon"
    );
}

#[test]
fn ex10_045_on_deletion_save_places_self_under_tamer() {
    let mut r = setup();
    let tamer = r.place_on_field(0, "TAMER", Some(0));
    let me = r.place_on_field(0, "EX10-045", Some(0));

    r.game
        .delete_permanent_with_cause(me, ReplacementCause::OpponentEffect);
    let v = r.pending_selection_view().expect("Save tamer prompt");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("save under tamer");

    assert_eq!(
        r.game.players[0].battle_area[tamer.index as usize]
            .card_sources
            .len(),
        2
    );
}
