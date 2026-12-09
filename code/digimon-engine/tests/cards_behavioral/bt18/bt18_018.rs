//! BT18-018 EmperorGreymon — Digimon, Lv.6, Red/Green/Blue, DP 13000, Cost 13.
//! Alt-digivolve: Red/Green/Blue Lv.5: 5; [Takuya Kanbara] w/5 [Hybrid] sources: 5.
//! [When Digivolving] For each color in digivolution cards, trash 1 opp source
//!   and suspend 1 opp Digimon. Then this Digimon may attack.
//! [Your Turn][OPT] When this Digimon deletes opponent's Digimon in battle,
//!   gains <Security A. +1> for the turn and unsuspends.

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword};
use digimon_engine::selection::TriggerSource;

fn hybrid(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card_with_level(id, name, 4);
    c.colors = vec![color];
    c.traits = vec!["Hybrid".into()];
    c
}

fn takuya() -> CardData {
    let mut c = make_test_card("TAKUYA", "Takuya Kanbara");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Red];
    c.level = None;
    c.dp = None;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    let mut opp_small = make_test_card_with_level("OPP-SMALL", "OppSmall", 4);
    opp_small.dp = Some(5000);
    DebugRunner::builder()
        .dsl_card("BT18-018")
        .expect("BT18-018 YAML loads")
        .add_card(takuya())
        .add_card(hybrid("H-RED", "Agunimon", CardColor::Red))
        .add_card(hybrid("H-BLUE", "Kumamon", CardColor::Blue))
        .add_card(hybrid("H-GREEN", "Kazemon", CardColor::Green))
        .add_card(opp_small)
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .security(1, &["PAD", "PAD", "PAD"])
        .memory(10)
}

#[test]
fn bt18_018_alt_digivolve_requires_takuya_with_5_hybrid_sources() {
    // 4 Hybrids under Takuya -> illegal.
    let mut r4 = builder().hand(0, &["BT18-018"]).start();
    r4.set_first_player(0);
    r4.set_phase(GamePhase::Main);
    r4.place_stack(0, &["H-RED", "H-BLUE", "H-GREEN", "H-RED", "TAKUYA"]);
    assert_eq!(build_action_mask(&r4.game, 0)[encode_digivolve(0, 0) as usize], 0.0);

    // 5 Hybrids under Takuya -> legal for cost 5.
    let mut r5 = builder().hand(0, &["BT18-018"]).start();
    r5.set_first_player(0);
    r5.set_phase(GamePhase::Main);
    r5.place_stack(0, &["H-RED", "H-BLUE", "H-GREEN", "H-RED", "H-BLUE", "TAKUYA"]);
    assert_eq!(build_action_mask(&r5.game, 0)[encode_digivolve(0, 0) as usize], 1.0);
}

#[test]
fn bt18_018_when_digivolving_trashes_sources_and_suspends_per_source_color() {
    let mut r = builder().start();
    r.set_first_player(0);
    // 2 distinct colors in sources (Red + Blue) -> trash 2 opp sources, suspend 2 opp Digimon.
    let emp = r.place_stack(0, &["H-RED", "H-BLUE", "BT18-018"]);
    let opp1 = r.place_stack(1, &["PAD", "PAD", "OPP-SMALL"]);
    let opp2 = r.place_on_field(1, "OPP-SMALL", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(emp));
    r.game.drain_effect_queue();

    // Resolve mandatory source trash + mandatory suspends, then decline optional attack.
    while let Some(view) = r.pending_selection_view() {
        let pick = if view.valid_action_ids.contains(&PASS)
            && r.game.players[1].battle_area[opp1.index as usize].is_suspended
            && r.game.players[1].battle_area[opp2.index as usize].is_suspended
        {
            PASS
        } else {
            view.valid_action_ids
                .iter()
                .copied()
                .find(|&a| a != PASS)
                .unwrap_or(PASS)
        };
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert_eq!(
        r.game.players[1].battle_area[opp1.index as usize]
            .card_sources
            .len(),
        1,
        "2 opponent sources trashed for 2 source colors"
    );
    assert!(r.game.players[1].battle_area[opp1.index as usize].is_suspended);
    assert!(r.game.players[1].battle_area[opp2.index as usize].is_suspended);
}

#[test]
fn bt18_018_deleting_opp_digimon_in_battle_grants_sec_plus_1_and_unsuspends() {
    let mut r = builder().start();
    r.set_first_player(0);
    let emp = r.place_on_field(0, "BT18-018", Some(0));
    let opp = r.place_on_field(1, "OPP-SMALL", Some(0));
    r.game.players[1].battle_area[opp.index as usize].is_suspended = true;

    let _ = r.attack_digimon(emp, opp, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 0, "opponent Digimon deleted in battle");
    assert!(
        !r.game.players[0].battle_area[emp.index as usize].is_suspended,
        "EmperorGreymon unsuspended after battle deletion"
    );
    assert!(
        r.game.has_keyword(emp, Keyword::SecurityAttackPlus(1)),
        "EmperorGreymon gained Security Attack +1 for the turn"
    );
}
