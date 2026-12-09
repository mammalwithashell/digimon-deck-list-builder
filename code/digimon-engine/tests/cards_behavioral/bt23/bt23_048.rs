//! BT23-048 Gotsumon — Digimon, Lv.3, Black/Red, DP 1000, Cost 3.
//! Traits: Rock, Hudie, CS.
//! [On Play] Reveal top 3; add 1 [Hudie] trait card and 1 [CS] Tamer or Option to hand; rest bottom.
//! Inherited: [When Attacking][OPT] May free-play 1 cost <= 5 [Hudie] Digimon from hand;
//!   can't digivolve and deleted at end of opponent's turn.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, ModifierType};

const ID: &str = "BT23-048";

fn digimon(id: &str, cost: u16, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(4);
    c.dp = Some(5000);
    c.play_cost = cost;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn cs_tamer(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.traits = vec!["CS".to_string()];
    c
}

fn cs_option(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::Black];
    c.level = None;
    c.dp = None;
    c.play_cost = 2;
    c.traits = vec!["CS".to_string()];
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-048 loads")
        .add_card(digimon("HUDIE-5", 5, &["Hudie", "CS"]))
        .add_card(digimon("HUDIE-6", 6, &["Hudie", "CS"]))
        .add_card(digimon("CS-DIGI", 4, &["CS"]))
        .add_card(cs_tamer("CS-TAMER"))
        .add_card(cs_option("CS-OPT"))
        .add_card(digimon("PLAIN", 3, &[]))
        .add_card({
            let mut f = digimon("FILL", 3, &[]);
            f.dp = Some(1000);
            f
        })
}

#[test]
fn bt23_048_on_play_reveal_3_picks_hudie_and_cs_tamer_or_option_excluding_cs_digimon() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL", "FILL", "CS-DIGI", "CS-OPT", "HUDIE-5"])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();

    assert!(r.play(0, 0).is_some());
    // Bucket 1: [Hudie] trait
    r.choose_prompt_card("HUDIE-5", None).expect("pick HUDIE-5");
    // Bucket 2: [CS] Tamer or Option (CS-DIGI must NOT be offered)
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["CS-OPT".to_string()]);
    r.choose_prompt_card("CS-OPT", None).expect("pick CS-OPT");
    let _ = r.auto_resolve();

    let mut hand: Vec<&str> = r.game.players[0].hand.iter().map(|c| c.card_id(&r.game.card_data)).collect();
    hand.sort();
    assert_eq!(hand, vec!["CS-OPT", "HUDIE-5"]);
    assert_eq!(r.game.players[0].deck[0].card_id(&r.game.card_data), "CS-DIGI");
}

#[test]
fn bt23_048_inherited_when_attacking_plays_hudie_and_deletes_at_opp_eot() {
    let mut r = builder()
        .hand(0, &["HUDIE-5", "HUDIE-6"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .security(1, &["FILL"; 3])
        .memory(5)
        .start();

    let carrier = r.place_stack(0, &[ID, "CS-DIGI"]);
    let _ = r.attack_player(carrier, 1, false);
    r.choose_prompt_card("HUDIE-5", None).expect("play HUDIE-5");
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 2);
    let played = r.perm_handle(0, 1);
    assert!(r.modifiers().has(played, ModifierType::CannotDigivolve));

    r.end_turn();
    assert_eq!(r.battle_area_size(0), 2);
    r.end_turn();
    assert_eq!(r.battle_area_size(0), 1);
}
