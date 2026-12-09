//! BT23-084 Erika Mishima — Tamer, Green, Cost 4. Traits: Hudie, CS.
//! [Security] Play this card without paying the cost.
//! [Start of Your Main Phase] If you have a [CS] Digimon, gain 1 memory.
//! [End of Your Turn] By suspending this Tamer and returning 1 [Hudie] Digimon to hand,
//!   may play 1 Lv.3 [CS] Digimon from hand to your empty breeding area free.
//! Inherited: [Your Turn] While this Digimon is [Hudiemon], [Eater Legion] or [Eater EDEN], gains <Alliance>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT23-084";

fn digimon(id: &str, name: &str, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.level = Some(lv);
    c.dp = Some(1000 * lv as i32);
    c.play_cost = lv as u16;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-084 loads")
        .add_card(digimon("HUDIE-LV4", "Kabuterimon", 4, &["Hudie", "CS"]))
        .add_card(digimon("CS-LV3", "Tentomon", 3, &["Hudie", "CS"]))
        .add_card(digimon("CS-LV4", "OtherLv4", 4, &["CS"]))
        .add_card(digimon("HUDIEMON", "Hudiemon", 4, &["Hudie", "CS"]))
        .add_card(digimon("OTHER-TOP", "Kabuterimon", 4, &["CS"]))
        .add_card(digimon("FILL", "Filler", 3, &[]))
}

#[test]
fn bt23_084_end_of_turn_suspends_bounces_hudie_and_plays_lv3_cs_to_empty_breeding() {
    let mut r = builder()
        .hand(0, &["CS-LV3", "CS-LV4"])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(3)
        .start();

    let erika = r.place_on_field(0, ID, Some(0));
    r.place_on_field(0, "HUDIE-LV4", Some(0));

    // Start of Main Phase with CS Digimon gains 1 memory
    r.game.enter_main_phase();
    assert_eq!(r.memory(), 4);

    // Trigger End of Turn (turn ends when memory < 0; use end_turn via pass_turn)
    r.pass_turn();
    r.accept_optional_trigger().expect("accept Erika EoT");
    r.choose_prompt_card("HUDIE-LV4", None).expect("bounce HUDIE-LV4");
    // Only CS-LV3 offered for breeding (CS-LV4 is Lv.4 != 3)
    let cands: Vec<String> = r.prompt_card_candidates().into_iter().map(|(_, id)| id).collect();
    assert_eq!(cands, vec!["CS-LV3".to_string()]);
    r.choose_prompt_card("CS-LV3", None).expect("play CS-LV3 to breeding");
    let _ = r.auto_resolve();

    assert!(r.game.players[0].battle_area[erika.index as usize].is_suspended);
    assert_eq!(r.battle_area_size(0), 1, "HUDIE-LV4 bounced to hand");
    let breeding = r.game.players[0]
        .breeding_area
        .as_ref()
        .expect("CS-LV3 played to breeding area");
    assert_eq!(breeding.top_card().card_id(&r.game.card_data), "CS-LV3");
}

#[test]
fn bt23_084_inherited_grants_alliance_to_hudiemon_only_on_your_turn() {
    let mut r = builder()
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start();

    let hudiemon = r.place_stack(0, &[ID, "HUDIEMON"]);
    let other = r.place_stack(0, &[ID, "OTHER-TOP"]);

    assert!(r.game.has_keyword(hudiemon, Keyword::Alliance));
    assert!(!r.game.has_keyword(other, Keyword::Alliance));

    r.end_turn(); // opponent's turn
    assert!(!r.game.has_keyword(hudiemon, Keyword::Alliance), "[Your Turn] gate");
}
