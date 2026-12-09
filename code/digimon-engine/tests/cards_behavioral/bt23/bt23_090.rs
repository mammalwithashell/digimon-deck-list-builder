//! BT23-090 Keisuke Amasawa — Tamer, White, Cost 4. Traits: Hudie, CS.
//! [Start of Your Turn] If you have 2 or less memory, set it to 3.
//! [End of Your Turn] By suspending this Tamer and returning 1 [Hudie] Digimon to hand,
//!   may free-play 1 [CS] Tamer from hand.
//! [All Turns] All of your [Hudie] Digimon get +1000 DP.
//! [Security] Play this card without paying the cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind};

const ID: &str = "BT23-090";

fn digimon(id: &str, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(4);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn tamer(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Green];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-090 loads")
        .add_card(digimon("HUDIE", 5000, &["Hudie", "CS"]))
        .add_card(digimon("PLAIN", 5000, &["CS"]))
        .add_card(tamer("CS-TAMER", &["CS"]))
        .add_card(tamer("PLAIN-TAMER", &[]))
        .add_card(digimon("FILL", 3000, &[]))
}

#[test]
fn bt23_090_all_turns_hudie_dp_aura_and_memory_setter_to_3() {
    let mut r = builder()
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(1)
        .start();

    r.place_on_field(0, ID, Some(0));
    let hudie = r.place_on_field(0, "HUDIE", Some(0));
    let plain = r.place_on_field(0, "PLAIN", Some(0));
    r.game.tick_declarative_effects();

    assert_eq!(r.effective_dp(hudie), Some(6000), "+1000 DP to Hudie");
    assert_eq!(r.effective_dp(plain), Some(5000), "non-Hudie unchanged");

    // End P0 turn -> P1 turn (aura still active) -> P0 turn with memory <= 2 -> set to 3.
    r.end_turn(); // P1's turn (decline BT23-090 optional EoT trigger if prompted)
    if r.pending_selection().is_some() {
        r.decline_optional_trigger().expect("decline Keisuke EoT");
    }
    assert_eq!(r.effective_dp(hudie), Some(6000), "[All Turns] active on opponent turn");
    r.game.memory = -1; // so P0 starts with 1 memory (<= 2)
    r.end_turn(); // back to P0's turn
    assert_eq!(r.memory(), 3, "Start of Your Turn sets memory to 3 when <= 2");
}

#[test]
fn bt23_090_end_of_turn_suspends_bounces_hudie_and_plays_cs_tamer_free() {
    let mut r = builder()
        .hand(0, &["CS-TAMER", "PLAIN-TAMER"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(3)
        .start();

    let keisuke = r.place_on_field(0, ID, Some(0));
    r.place_on_field(0, "HUDIE", Some(0));

    r.pass_turn();
    r.accept_optional_trigger().expect("accept Keisuke EoT");
    r.choose_prompt_card("HUDIE", None).expect("bounce HUDIE");
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["CS-TAMER".to_string()]);
    r.choose_prompt_card("CS-TAMER", None).expect("play CS-TAMER");
    let _ = r.auto_resolve();

    assert!(r.game.players[0].battle_area[keisuke.index as usize].is_suspended);
    let field: Vec<&str> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert!(field.contains(&"CS-TAMER"));
    assert!(!field.contains(&"HUDIE"));
}
