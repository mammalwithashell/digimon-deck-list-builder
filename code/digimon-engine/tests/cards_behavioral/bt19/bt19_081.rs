use digimon_dsl::compiled::{CompiledClause, CompiledDeclarativeClause, CompiledTiming};
use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT19-081";

fn digimon(id: &str, name: &str, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, 4);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(5000);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-081 YAML loads")
        .add_card(digimon("BF-DIGI", "Greymon", &["Dinosaur", "Blue Flare"]))
        .add_card(digimon("XH-DIGI", "Shoutmon", &["Mini Dragon", "Xros Heart"]))
        .add_card(digimon("PLAIN", "Agumon", &["Reptile"]))
        .deck(0, &["PLAIN"; 6])
        .deck(1, &["PLAIN"; 6])
        .memory(2)
}

fn choose_tamer(runner: &mut DebugRunner, handle: PermanentHandle) {
    let v = runner.pending_selection_view().expect("tamer selection");
    let action = encode_attack(0, handle.index as u16);
    assert!(v.valid_action_ids.contains(&action));
    runner.execute_action(0, action).expect("pick tamer");
}

#[test]
fn bt19_081_start_of_main_places_blue_flare_or_xros_heart_and_gains_memory() {
    let mut r = builder().hand(0, &["BF-DIGI", "XH-DIGI", "PLAIN"]).start();
    r.skip_mulligan();
    let kiriha = r.place_on_field(0, CARD_ID, Some(0));
    let mem_before = r.memory();

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(kiriha),
    );
    r.game.drain_effect_queue();
    if r.pending_selection().is_some() && r.prompt_card_candidates().is_empty() {
        r.accept_optional_trigger().expect("accept start of main");
    }

    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands.len(), 2);
    assert!(cands.contains(&"BF-DIGI".to_string()));
    assert!(cands.contains(&"XH-DIGI".to_string()));

    r.choose_prompt_card("XH-DIGI", None)
        .expect("pick Xros Heart Digimon");
    choose_tamer(&mut r, kiriha);
    r.auto_resolve().expect("finish gain memory");

    assert_eq!(r.memory(), mem_before + 1);
    assert_eq!(
        r.game.players[0].battle_area[kiriha.index as usize]
            .card_sources
            .len(),
        2
    );
}

#[test]
fn bt19_081_start_of_main_decline_gains_no_memory() {
    let mut r = builder().hand(0, &["BF-DIGI"]).start();
    r.skip_mulligan();
    let kiriha = r.place_on_field(0, CARD_ID, Some(0));
    let mem_before = r.memory();

    r.game.enqueue_triggered(
        EffectTiming::StartOfYourMainPhase,
        TriggerSource::Permanent(kiriha),
    );
    r.game.drain_effect_queue();
    r.decline_prompt().expect("decline start of main");
    r.auto_resolve().expect("finish decline");

    assert_eq!(r.memory(), mem_before);
    assert_eq!(
        r.game.players[0].battle_area[kiriha.index as usize]
            .card_sources
            .len(),
        1
    );
}

#[test]
fn bt19_081_declares_blue_flare_under_tamer_digixros_routing_and_security() {
    let r = builder().start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-081 compiles");

    assert!(compiled.effects.iter().any(|clause| matches!(
        clause,
        CompiledClause::Declarative(CompiledDeclarativeClause::CostReduction {
            when_any_ally_played: Some(predicate),
            optional: true,
            pay_cost,
            ..
        }) if format!("{predicate:?}").contains("Blue Flare")
            && format!("{predicate:?}").contains("digixros")
            && pay_cost
                .iter()
                .any(|step| format!("{step:?}").contains("AllowDigixrosMaterialZone"))
    )));

    assert!(compiled.effects.iter().any(|clause| matches!(
        clause,
        CompiledClause::Triggered(triggered)
            if triggered.when.contains(&CompiledTiming::OnSecurity)
    )));
}
