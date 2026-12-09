//! BT23-017 Betamon — Digimon, Lv.3, Blue/Purple, DP 1000, Cost 3.
//! Traits: Amphibian, Hudie, CS.
//! [On Play] By trashing 1 card in hand, may return 1 non-Digi-Egg [CS] card from trash to hand.
//! Inherited: [When Attacking][OPT] May free-play 1 cost <= 5 [Hudie] Digimon from hand;
//!   can't digivolve and deleted at end of opponent's turn.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_egg, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, ModifierType};

const ID: &str = "BT23-017";

fn digimon(id: &str, color: CardColor, lv: u8, dp: i32, cost: u16, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(lv);
    c.dp = Some(dp);
    c.play_cost = cost;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    let mut cs_egg = make_test_egg("CS-EGG", "CS Egg");
    cs_egg.traits = vec!["CS".to_string()];

    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-017 loads")
        .add_card(digimon("CS-DIGI", CardColor::Blue, 4, 4000, 4, &["CS"]))
        .add_card(digimon("NON-CS", CardColor::Blue, 3, 2000, 3, &[]))
        .add_card(cs_egg)
        .add_card(digimon("HUDIE-5", CardColor::Blue, 4, 5000, 5, &["Hudie", "CS"]))
        .add_card(digimon("HUDIE-6", CardColor::Blue, 5, 7000, 6, &["Hudie", "CS"]))
        .add_card(digimon("CARRIER", CardColor::Blue, 4, 6000, 5, &["CS"]))
        .add_card(digimon("FILL", CardColor::Blue, 3, 2000, 3, &[]))
}

#[test]
fn bt23_017_on_play_trash_1_returns_non_egg_cs_and_excludes_egg() {
    let mut r = builder()
        .hand(0, &[ID, "NON-CS"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();

    r.inject_trash(0, "CS-EGG");
    r.inject_trash(0, "CS-DIGI");

    assert!(r.play(0, 0).is_some());
    // Pay optional discard cost
    r.choose_prompt_card("NON-CS", None).expect("trash NON-CS");
    // Offered trash return must exclude CS-EGG and include CS-DIGI
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert!(cands.contains(&"CS-DIGI".to_string()));
    assert!(!cands.contains(&"CS-EGG".to_string()), "Digi-Egg must be excluded");

    r.choose_prompt_card("CS-DIGI", None).expect("return CS-DIGI");
    let _ = r.auto_resolve();

    let hand: Vec<&str> = r.game.players[0].hand.iter().map(|c| c.card_id(&r.game.card_data)).collect();
    assert_eq!(hand, vec!["CS-DIGI"]);
}

#[test]
fn bt23_017_on_play_decline_discard_skips_trash_return() {
    let mut r = builder()
        .hand(0, &[ID, "NON-CS"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();

    r.inject_trash(0, "CS-DIGI");
    assert!(r.play(0, 0).is_some());
    r.decline_prompt().expect("decline discard cost");
    let _ = r.auto_resolve();

    let hand: Vec<&str> = r.game.players[0].hand.iter().map(|c| c.card_id(&r.game.card_data)).collect();
    assert_eq!(hand, vec!["NON-CS"], "hand unchanged when cost declined");
    assert_eq!(r.trash_size(0), 1, "CS-DIGI stays in trash");
}

#[test]
fn bt23_017_inherited_when_attacking_plays_hudie_cost_5_locks_digivolve_and_deletes_at_opp_eot() {
    let mut r = builder()
        .hand(0, &["HUDIE-5", "HUDIE-6"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .security(1, &["FILL"; 3])
        .memory(5)
        .start();

    let carrier = r.place_stack(0, &[ID, "CARRIER"]);
    let _ = r.attack_player(carrier, 1, false);

    // Only HUDIE-5 should be offered (HUDIE-6 has cost 6 > 5).
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["HUDIE-5".to_string()]);
    r.choose_prompt_card("HUDIE-5", None).expect("play HUDIE-5");
    let _ = r.auto_resolve();

    assert_eq!(r.battle_area_size(0), 2);
    let played = r.perm_handle(0, 1);
    assert!(
        r.modifiers().has(played, ModifierType::CannotDigivolve),
        "played Hudie cannot digivolve"
    );

    // Survives own end of turn, deleted at end of opponent's turn.
    r.end_turn(); // P0 -> P1
    assert_eq!(r.battle_area_size(0), 2, "still alive during opponent turn");
    r.end_turn(); // P1 -> P0
    assert_eq!(r.battle_area_size(0), 1, "deleted at end of opponent turn");
}
