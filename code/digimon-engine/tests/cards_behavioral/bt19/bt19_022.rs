use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT19-022";

fn digimon(id: &str, name: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(5000);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Blue];
    c.play_cost = 3;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-022 YAML loads")
        .add_card(digimon("BF-TRASH", "Gaossmon", 3, &["Reptile", "Blue Flare"]))
        .add_card(digimon("NON-BF", "Gabumon", 3, &["Reptile"]))
        .add_card(digimon("TOP-LV5", "MetalGreymon", 5, &["Cyborg", "Blue Flare"]))
        .add_card(tamer("KIRIHA", "Kiriha Aonuma"))
        .deck(0, &["NON-BF"; 6])
        .deck(1, &["NON-BF"; 6])
        .memory(5)
}

fn choose_tamer(runner: &mut DebugRunner, handle: PermanentHandle) {
    let v = runner.pending_selection_view().expect("tamer selection");
    let action = encode_attack(0, handle.index as u16);
    assert!(v.valid_action_ids.contains(&action));
    runner.execute_action(0, action).expect("pick tamer");
}

#[test]
fn bt19_022_has_blocker_and_inherited_blocker() {
    let mut r = builder().start();
    r.skip_mulligan();
    let mail = r.place_on_field(0, CARD_ID, Some(0));
    assert!(r.game.has_keyword(mail, Keyword::Blocker));

    let carrier = r.place_stack(0, &[CARD_ID, "TOP-LV5"]);
    assert!(r.game.has_keyword(carrier, Keyword::Blocker));
}

#[test]
fn bt19_022_on_deletion_places_blue_flare_from_trash_then_saves() {
    let mut r = builder().start();
    r.skip_mulligan();
    r.inject_trash(0, "BF-TRASH");
    r.inject_trash(0, "NON-BF");
    let kiriha = r.place_on_field(0, "KIRIHA", Some(0));
    let mail = r.place_on_field(0, CARD_ID, Some(0));

    r.game
        .delete_permanent_with_cause(mail, ReplacementCause::OpponentEffect);

    // Trash selection should offer Blue Flare Digimon (BF-TRASH and deleted BT19-022), not NON-BF.
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert!(cands.iter().any(|id| id == "BF-TRASH"));
    assert!(!cands.iter().any(|id| id == "NON-BF"));

    r.choose_prompt_card("BF-TRASH", None)
        .expect("choose BF-TRASH");
    choose_tamer(&mut r, kiriha);

    // Then, <Save>: place MailBirdramon under Kiriha as well.
    choose_tamer(&mut r, kiriha);
    r.auto_resolve().expect("finish save");

    let stack = &r.game.players[0].battle_area[kiriha.index as usize].card_sources;
    assert_eq!(stack.len(), 3);
    assert!(stack.iter().any(|c| c.card_id(&r.game.card_data) == "BF-TRASH"));
    assert!(stack.iter().any(|c| c.card_id(&r.game.card_data) == CARD_ID));
}

#[test]
fn bt19_022_on_deletion_decline_trash_still_allows_save() {
    let mut r = builder().start();
    r.skip_mulligan();
    r.inject_trash(0, "BF-TRASH");
    let kiriha = r.place_on_field(0, "KIRIHA", Some(0));
    let mail = r.place_on_field(0, CARD_ID, Some(0));

    r.game
        .delete_permanent_with_cause(mail, ReplacementCause::OpponentEffect);
    r.decline_prompt().expect("decline trash placement");
    choose_tamer(&mut r, kiriha);
    r.auto_resolve().expect("finish save");

    let stack = &r.game.players[0].battle_area[kiriha.index as usize].card_sources;
    assert_eq!(stack.len(), 2);
    assert_eq!(stack[0].card_id(&r.game.card_data), CARD_ID);
}
