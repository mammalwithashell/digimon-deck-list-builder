//! BT22-028 Ariemon — Digimon, Lv.7, Blue, DP 14000, Cost 14.
//! Traits: Aquatic, LIBERATOR. Form: Mega. Attribute: Data.
//!
//! Printed text (verified against BT22-028 card image & data/cards.json):
//!   [Digivolve] While you have [Yao Qinglan], [MarineBullmon]: Cost 6
//!   <Decode (Lv.6 or lower w/[Aqua]/[Sea Animal] in any trait)>
//!   [When Digivolving] You may play 1 each of level 3, level 4 and level 5
//!   Digimon cards with [Aqua] or [Sea Animal] in any of their traits from this
//!   Digimon's digivolution cards without paying the costs.
//!   [When Digivolving] [When Attacking] [Once Per Turn] By placing 1 of your
//!   other Digimon as this Digimon's bottom digivolution card, return 1 of your
//!   opponent's Digimon to the bottom of the deck and this Digimon unsuspends.

use digimon_dsl::compiled::{CompiledAltPathKind, CompiledCost};
use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{
    make_test_card, make_test_card_with_level, DebugRunner, DebugRunnerBuilder,
};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT22-028";

fn digimon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.play_cost = 4;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT22-028 YAML loads")
        .add_card(digimon("MBULL", "MarineBullmon", 5, 7000, &["Aquatic"]))
        .add_card(tamer("YAO", "Yao Qinglan"))
        .add_card(digimon("AQUA-3", "Sangomon", 3, 2000, &["Aquatic"]))
        .add_card(digimon("SEA-4", "Shellmon", 4, 5000, &["Sea Animal"]))
        .add_card(digimon("AQUA-5", "MarinBullmon", 5, 7000, &["Aquatic"]))
        .add_card(digimon("BEAST-3", "Gabumon", 3, 2000, &["Reptile"]))
        .add_card(digimon("BEAST-6", "MetalGarurumon", 6, 12000, &["Cyborg"]))
        .add_card(digimon("OPP-DIGI", "Agumon", 3, 2000, &["Reptile"]))
        .deck(0, &["BEAST-3"; 10])
        .deck(1, &["BEAST-3"; 10])
        .memory(10)
}

#[test]
fn bt22_028_metadata_and_conditional_alt_digivolve_from_marinebullmon_with_yao() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let compiled = r.compiled_card(CARD_ID).expect("BT22-028 compiled");
    assert_eq!(
        (compiled.level, compiled.dp, compiled.cost),
        (Some(7), Some(14000), Some(14))
    );
    let paths: Vec<_> = compiled
        .alt_paths
        .iter()
        .filter(|p| p.kind == CompiledAltPathKind::Digivolve)
        .collect();
    assert_eq!(paths.len(), 2);
    assert!(paths
        .iter()
        .any(|p| p.cost == Some(CompiledCost::Literal(6))));

    let mbull = r.place_on_field(0, "MBULL", Some(0));
    let evo_act = encode_digivolve(0, mbull.index as u16);

    // Without [Yao Qinglan], MarineBullmon (Lv.5) cannot digivolve into Ariemon.
    assert_eq!(build_action_mask(&r.game, 0)[evo_act as usize], 0.0);

    // With [Yao Qinglan] on battle area, MarineBullmon can digivolve for cost 6.
    r.place_on_field(0, "YAO", Some(0));
    assert_eq!(build_action_mask(&r.game, 0)[evo_act as usize], 1.0);

    let mem_before = r.memory();
    r.game.decode_action(evo_act, 0);
    // Decline optional [When Digivolving] triggers if offered.
    while r.pending_selection().is_some() {
        r.decline_optional_trigger().expect("decline optional");
    }
    assert_eq!(r.memory(), mem_before - 6);
    assert_eq!(
        r.game.players[0].battle_area[mbull.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
}

#[test]
fn bt22_028_decode_plays_lv6_or_lower_aqua_source_outside_battle() {
    let mut r = builder().start();
    r.skip_mulligan();
    let stack = r.place_stack(0, &["BEAST-6", "AQUA-5", CARD_ID]);

    r.game
        .delete_permanent_with_cause(stack, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();
    assert!(r.pending_is_optional(), "Decode must be optional");
    r.accept_optional_trigger().expect("accept Decode");

    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(offered, vec!["AQUA-5".to_string()]);
    r.choose_prompt_card("AQUA-5", None)
        .expect("play AQUA-5 via Decode");
    r.auto_resolve().expect("finish Decode");

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "AQUA-5"));

    // Battle deletion must NOT trigger Decode.
    let mut r2 = builder().start();
    r2.skip_mulligan();
    let stack2 = r2.place_stack(0, &["AQUA-5", CARD_ID]);
    r2.game
        .delete_permanent_with_cause(stack2, ReplacementCause::Battle);
    r2.game.drain_effect_queue();
    assert!(r2.pending_selection().is_none());
}

#[test]
fn bt22_028_when_digivolving_plays_one_each_of_lv3_lv4_lv5_aqua_sources() {
    let mut r = builder().start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let ariemon = r.place_stack(0, &["BEAST-3", "AQUA-3", "SEA-4", "AQUA-5", CARD_ID]);
    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(ariemon),
    );
    r.game.drain_effect_queue();

    assert!(r.pending_is_optional());
    r.accept_optional_trigger()
        .expect("accept [When Digivolving] source play");

    // Pick Lv.3 -> Lv.4 -> Lv.5 matching [Aqua]/[Sea Animal] sources.
    r.choose_prompt_card("AQUA-3", None).expect("pick Lv.3");
    r.choose_prompt_card("SEA-4", None).expect("pick Lv.4");
    r.choose_prompt_card("AQUA-5", None).expect("pick Lv.5");
    // Decline Ariemon's optional 2nd [When Digivolving] tuck trigger if offered.
    while r.pending_selection().is_some() && r.pending_is_optional() {
        r.decline_optional_trigger().expect("decline 2nd WD trigger");
    }
    r.auto_resolve().expect("play picked sources");

    let field_ids: Vec<String> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data).to_string())
        .collect();
    assert!(field_ids.contains(&"AQUA-3".to_string()));
    assert!(field_ids.contains(&"SEA-4".to_string()));
    assert!(field_ids.contains(&"AQUA-5".to_string()));
    assert!(!field_ids.contains(&"BEAST-3".to_string()));
    // BEAST-3 remains under Ariemon.
    assert_eq!(
        r.game.players[0].battle_area[0].card_sources[0].card_id(&r.game.card_data),
        "BEAST-3"
    );
}

#[test]
fn bt22_028_when_attacking_opt_tucks_other_digimon_bottom_decks_opp_and_unsuspends() {
    let mut r = builder().security(1, &["BEAST-3", "BEAST-3"]).start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let ariemon = r.place_on_field(0, CARD_ID, Some(0));
    let _ally = r.place_on_field(0, "AQUA-3", Some(0));
    let _opp = r.place_on_field(1, "OPP-DIGI", Some(0));
    let opp_deck_before = r.deck_size(1);

    r.attack_player(ariemon, 1, false);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger()
        .expect("accept [When Attacking][OPT]");

    // Place 1 of your other Digimon as Ariemon's bottom digivolution card.
    r.choose_prompt_card("AQUA-3", None)
        .expect("tuck AQUA-3 under Ariemon");
    // Return 1 of opponent's Digimon to the bottom of the deck.
    r.choose_prompt_card("OPP-DIGI", None)
        .expect("bottom-deck OPP-DIGI");
    r.auto_resolve().expect("finish attack");

    // AQUA-3 is now Ariemon's bottom digivolution card; Ariemon unsuspended.
    let arie_perm = &r.game.players[0].battle_area[0];
    assert_eq!(arie_perm.card_sources[0].card_id(&r.game.card_data), "AQUA-3");
    assert!(!arie_perm.is_suspended, "Ariemon must unsuspend");

    // Opponent's Digimon returned to bottom of deck (index 0).
    assert_eq!(r.battle_area_size(1), 0);
    assert_eq!(r.deck_size(1), opp_deck_before + 1);
    assert_eq!(
        r.game.players[1].deck[0].card_id(&r.game.card_data),
        "OPP-DIGI"
    );

    // [Once Per Turn]: attacking a second time with another ally must NOT re-trigger.
    r.place_on_field(0, "SEA-4", Some(0));
    r.place_on_field(1, "OPP-DIGI", Some(0));
    r.attack_player(ariemon, 1, false);
    assert!(
        r.pending_selection().is_none(),
        "OPT must block second activation in the same turn"
    );
}
