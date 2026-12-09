//! BT11-031 ZeigGreymon — Digimon, Lv.6, Blue, DP 11000, Cost 11.
//! Alt-digivolve: Blue/Red Lv.5 cost 3; [MetalGreymon] cost 2.
//! [When Digivolving] Unsuspend this Digimon. Then, if Blue Flare or Xros Heart
//!   in sources and opponent has 2+ Digimon, gain 2 memory.
//! [On Deletion] <Save>. Then place 1 blue [Greymon] and 1 blue [MailBirdramon]
//!   from trash under 1 of your [General] Tamers.
//! Inherited: [Opponent's Turn] While this Digimon has [Blue Flare] trait, gains <Blocker>.

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{encode_digivolve, PASS};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

fn digi(id: &str, name: &str, level: u8, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![color];
    c.traits = traits.iter().map(|s| (*s).to_string()).collect();
    c
}

fn general_tamer() -> CardData {
    let mut c = make_test_card("KIRIHA", "Kiriha Aonuma");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.traits = vec!["Blue Flare".into(), "General".into()];
    c.level = None;
    c.dp = None;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-031")
        .expect("BT11-031 YAML loads")
        .add_card(digi("METALGREYMON", "MetalGreymon", 5, CardColor::Blue, &["Blue Flare"]))
        .add_card(digi("BLUE-GREYMON", "Greymon", 4, CardColor::Blue, &["Blue Flare"]))
        .add_card(digi("BLUE-MAIL", "MailBirdramon", 4, CardColor::Blue, &["Blue Flare"]))
        .add_card(digi("RED-GREYMON", "Greymon", 4, CardColor::Red, &[]))
        .add_card(digi("BF-TOP", "Shoutmon DX", 6, CardColor::Blue, &["Blue Flare"]))
        .add_card(digi("VANILLA-TOP", "Vanilla", 6, CardColor::Blue, &[]))
        .add_card(digi("OPP-D", "Opp", 3, CardColor::Red, &[]))
        .add_card(general_tamer())
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 15])
        .deck(1, &["PAD"; 15])
        .memory(10)
}

#[test]
fn bt11_031_alt_digivolve_from_metalgreymon_costs_2() {
    let mut r = builder().hand(0, &["BT11-031"]).start();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.place_on_field(0, "METALGREYMON", Some(0));

    let action = encode_digivolve(0, 0);
    assert_eq!(build_action_mask(&r.game, 0)[action as usize], 1.0);
    r.game.decode_action(action, 0);
    if let Some(view) = r.pending_selection_view() {
        if let Some(choices) = view.effect_choices {
            let cheap = choices
                .iter()
                .find(|c| c.label == "Digivolve for cost 2")
                .expect("cost 2 route offered");
            r.execute_action(0, cheap.action_id).unwrap();
        }
    }
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 8, "MetalGreymon alt-digivolve pays 2");
}

#[test]
fn bt11_031_when_digivolving_unsuspends_and_gains_2_memory_when_conditions_met() {
    let mut r = builder().start();
    r.set_first_player(0);
    let zeig = r.place_stack(0, &["METALGREYMON", "BT11-031"]);
    r.game.players[0].battle_area[zeig.index as usize].is_suspended = true;
    r.place_on_field(1, "OPP-D", Some(0));
    r.place_on_field(1, "OPP-D", Some(0));
    r.game.memory = 5;
    let before_mem = r.memory();

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(zeig));
    r.game.drain_effect_queue();

    assert!(
        !r.game.players[0].battle_area[zeig.index as usize].is_suspended,
        "ZeigGreymon unsuspends"
    );
    assert_eq!(r.memory(), before_mem + 2, "gains 2 memory with Blue Flare source and 2 opp Digimon");
}

#[test]
fn bt11_031_when_digivolving_no_memory_with_single_opponent_digimon() {
    let mut r = builder().start();
    r.set_first_player(0);
    let zeig = r.place_stack(0, &["METALGREYMON", "BT11-031"]);
    r.game.players[0].battle_area[zeig.index as usize].is_suspended = true;
    r.place_on_field(1, "OPP-D", Some(0));
    r.game.memory = 5;
    let before_mem = r.memory();

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(zeig));
    r.game.drain_effect_queue();

    assert!(!r.game.players[0].battle_area[zeig.index as usize].is_suspended);
    assert_eq!(r.memory(), before_mem, "does not gain memory with fewer than 2 opponent Digimon");
}

#[test]
fn bt11_031_on_deletion_saves_and_tucks_blue_greymon_and_mailbirdramon() {
    let mut r = builder().start();
    let tamer = r.place_on_field(0, "KIRIHA", Some(0));
    let zeig = r.place_on_field(0, "BT11-031", Some(0));
    r.inject_trash(0, "BLUE-GREYMON");
    r.inject_trash(0, "BLUE-MAIL");
    r.inject_trash(0, "RED-GREYMON");

    r.game
        .delete_permanent_with_cause(zeig, ReplacementCause::OpponentEffect);

    // Accept <Save>, then resolve mandatory trash picks & General tamer tuck.
    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("legal action");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    let sources: Vec<String> = r.game.players[0].battle_area[tamer.index as usize]
        .card_sources
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    assert!(sources.contains(&"BT11-031".to_string()), "ZeigGreymon saved under Tamer");
    assert!(sources.contains(&"BLUE-GREYMON".to_string()), "blue Greymon tucked under General Tamer");
    assert!(sources.contains(&"BLUE-MAIL".to_string()), "blue MailBirdramon tucked under General Tamer");
    assert!(!sources.contains(&"RED-GREYMON".to_string()), "red Greymon must not be tucked");
}

#[test]
fn bt11_031_inherited_blocker_applies_on_opponents_turn_only_for_blue_flare() {
    let mut r = builder().start();
    r.set_first_player(0);
    let bf = r.place_stack(0, &["BT11-031", "BF-TOP"]);
    let non_bf = r.place_stack(0, &["BT11-031", "VANILLA-TOP"]);

    assert!(!r.game.has_keyword(bf, Keyword::Blocker), "no Blocker on own turn");
    r.end_turn();
    assert!(r.game.has_keyword(bf, Keyword::Blocker), "Blue Flare host gains Blocker on opp turn");
    assert!(!r.game.has_keyword(non_bf, Keyword::Blocker), "non-Blue Flare host does not gain Blocker");
}
