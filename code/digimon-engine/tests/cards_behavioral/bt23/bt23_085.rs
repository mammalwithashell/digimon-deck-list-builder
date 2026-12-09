//! BT23-085 Ryuji Mishima — Tamer, Black, Cost 4. Traits: Hudie, CS.
//! [Start of Your Main Phase] If you have a [CS] Digimon, gain 1 memory.
//! [On Play] Until opponent's turn ends, their effects can't reduce DP of 1 [Hudie] Digimon,
//!   and it gains <Reboot> and <Blocker>.
//! [All Turns] When any of your [Hudie] Digimon suspend, by suspending this Tamer,
//!   may use 1 single-color [CS] Option from hand free.
//! [Security] Play this card without paying the cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword, ModifierType};

const ID: &str = "BT23-085";

fn digimon(id: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(4);
    c.dp = Some(5000);
    c.play_cost = 4;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn option_card(id: &str, colors: Vec<CardColor>, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Option;
    c.colors = colors;
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-085 loads")
        .add_card(digimon("HUDIE", &["Hudie", "CS"]))
        .add_card(option_card("CS-MONO-OPT", vec![CardColor::Black], &["CS"]))
        .add_card(option_card("CS-DUAL-OPT", vec![CardColor::Black, CardColor::Green], &["CS"]))
        .add_card(digimon("FILL", &[]))
}

#[test]
fn bt23_085_on_play_protects_hudie_and_suspend_uses_single_color_cs_option_only() {
    let mut r = builder()
        .hand(0, &[ID, "CS-MONO-OPT", "CS-DUAL-OPT"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(8)
        .start();

    let hudie = r.place_on_field(0, "HUDIE", Some(0));

    assert!(r.play(0, 0).is_some());
    let _ = r.auto_resolve();

    let ryuji = r.perm_handle(0, 1);
    assert!(r.modifiers().has(hudie, ModifierType::ImmuneFromDPMinus));
    assert!(r.game.has_keyword(hudie, Keyword::Reboot));
    assert!(r.game.has_keyword(hudie, Keyword::Blocker));

    // Suspending Hudie offers suspending Ryuji to use a single-color [CS] Option.
    let mem_before = r.memory();
    r.game.suspend(hudie);
    r.game.drain_effect_queue();
    r.accept_optional_trigger().expect("accept suspend Ryuji");

    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(
        cands,
        vec!["CS-MONO-OPT".to_string()],
        "two-color [CS] Option must be excluded"
    );
    r.choose_prompt_card("CS-MONO-OPT", None).expect("use single-color CS Option");
    let _ = r.auto_resolve();

    assert!(r.game.players[0].battle_area[ryuji.index as usize].is_suspended);
    assert_eq!(r.memory(), mem_before, "Option used without paying cost");
    assert_eq!(r.trash_size(0), 1, "Option resolved and moved to trash");
}

#[test]
fn bt23_085_start_of_main_gains_1_memory_with_cs_digimon() {
    let mut r = builder()
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(2)
        .start();

    r.place_on_field(0, ID, Some(0));
    r.place_on_field(0, "HUDIE", Some(0));
    r.game.enter_main_phase();
    assert_eq!(r.memory(), 3);
}
