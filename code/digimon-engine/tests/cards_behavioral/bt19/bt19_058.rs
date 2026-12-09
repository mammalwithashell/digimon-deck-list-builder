use digimon_dsl::compiled::CompiledAltPathKind;
use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT19-058";

fn digimon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.dp = Some(8000);
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Black];
    c.play_cost = 3;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-058 YAML loads")
        .add_card(digimon("TOP-LV5", "DarkKnightmon", 5))
        .add_card(tamer("NENE", "Nene Amano"))
        .deck(0, &["TOP-LV5"; 6])
        .deck(1, &["TOP-LV5"; 6])
        .memory(5)
}

fn choose_tamer(runner: &mut DebugRunner, handle: PermanentHandle) {
    let v = runner.pending_selection_view().expect("save tamer prompt");
    let action = encode_attack(0, handle.index as u16);
    assert!(v.valid_action_ids.contains(&action));
    runner.execute_action(0, action).expect("pick save tamer");
}

#[test]
fn bt19_058_metadata_and_blocker_keywords() {
    let mut r = builder().start();
    r.skip_mulligan();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-058 compiled");
    assert_eq!(
        (compiled.level, compiled.dp, compiled.cost),
        (Some(4), Some(4000), Some(4))
    );
    assert_eq!(
        compiled
            .alt_paths
            .iter()
            .filter(|p| p.kind == CompiledAltPathKind::Digivolve)
            .count(),
        2
    );

    let skull = r.place_on_field(0, CARD_ID, Some(0));
    assert!(r.game.has_keyword(skull, Keyword::Blocker));

    let carrier = r.place_stack(0, &[CARD_ID, "TOP-LV5"]);
    assert!(r.game.has_keyword(carrier, Keyword::Blocker));
}

#[test]
fn bt19_058_on_deletion_save_places_under_tamer_or_declines() {
    let mut r = builder().start();
    r.skip_mulligan();
    let nene = r.place_on_field(0, "NENE", Some(0));
    let skull = r.place_on_field(0, CARD_ID, Some(0));

    r.game
        .delete_permanent_with_cause(skull, ReplacementCause::OpponentEffect);
    choose_tamer(&mut r, nene);
    r.auto_resolve().expect("finish save");

    let stack = &r.game.players[0].battle_area[nene.index as usize].card_sources;
    assert_eq!(stack.len(), 2);
    assert_eq!(stack[0].card_id(&r.game.card_data), CARD_ID);

    // Declining <Save> keeps SkullKnightmon in trash.
    let mut r2 = builder().start();
    r2.skip_mulligan();
    let nene2 = r2.place_on_field(0, "NENE", Some(0));
    let skull2 = r2.place_on_field(0, CARD_ID, Some(0));
    r2.game
        .delete_permanent_with_cause(skull2, ReplacementCause::OpponentEffect);
    r2.decline_prompt().expect("decline save");
    r2.auto_resolve().expect("finish decline");

    assert_eq!(
        r2.game.players[0].battle_area[nene2.index as usize]
            .card_sources
            .len(),
        1
    );
    assert!(r2.game.players[0]
        .trash
        .iter()
        .any(|c| c.card_id(&r2.game.card_data) == CARD_ID));
}
