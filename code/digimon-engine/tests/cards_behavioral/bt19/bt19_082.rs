use digimon_dsl::compiled::{CompiledClause, CompiledTiming};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT19-082";

fn digimon(id: &str, name: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(6000);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-082 YAML loads")
        .add_card(digimon("AQUATIC-LV4", "Shellmon", 4, &["Mollusk", "Aquatic"]))
        .add_card(digimon("SEA-LV5", "Whamon", 5, &["Sea Animal"]))
        .add_card(digimon("AQUA-LV6", "Plesiomon", 6, &["Plesiosaur", "Aquatic"]))
        .add_card(digimon("PLAIN-LV4", "Greymon", 4, &["Dinosaur"]))
        .add_card({
            let mut s = digimon("WEAK-SEC", "WeakSec", 3, &[]);
            s.dp = Some(500);
            s
        })
        .deck(0, &["PLAIN-LV4"; 6])
        .deck(1, &["PLAIN-LV4"; 6])
        .security(1, &["WEAK-SEC"; 3])
        .memory(2)
}

#[test]
fn bt19_082_start_of_turn_sets_memory_to_three_when_two_or_less() {
    let mut r = builder().memory(1).start();
    r.skip_mulligan();
    let yao = r.place_on_field(0, CARD_ID, Some(0));

    r.game
        .enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(yao));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3);

    // Already >= 3: unchanged.
    let mut r2 = builder().memory(5).start();
    r2.skip_mulligan();
    let yao2 = r2.place_on_field(0, CARD_ID, Some(0));
    r2.game
        .enqueue_triggered(EffectTiming::StartOfYourTurn, TriggerSource::Permanent(yao2));
    r2.game.drain_effect_queue();
    assert_eq!(r2.memory(), 5);
}

#[test]
fn bt19_082_on_aqua_attack_suspends_and_tucks_lv5_or_lower_aqua_or_sea_animal() {
    let mut r = builder()
        .hand(0, &["SEA-LV5", "AQUA-LV6", "PLAIN-LV4"])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);
    r.set_turn(2);
    let yao = r.place_on_field(0, CARD_ID, Some(0));
    let attacker = r.place_on_field(0, "AQUATIC-LV4", Some(0));

    r.attack_player(attacker, 1, false);
    assert!(r.pending_selection().is_some());
    r.accept_optional_trigger().expect("accept suspending Yao");

    // Yao is now suspended; hand prompt offers only SEA-LV5 (AQUA-LV6 is Lv.6, PLAIN-LV4 lacks trait).
    assert!(r.game.players[0].battle_area[yao.index as usize].is_suspended);
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["SEA-LV5".to_string()]);

    r.choose_prompt_card("SEA-LV5", None)
        .expect("tuck SEA-LV5 as bottom source");
    r.auto_resolve().expect("finish attack");

    let stack = &r.game.players[0].battle_area[attacker.index as usize].card_sources;
    assert_eq!(stack.len(), 2);
    assert_eq!(stack[0].card_id(&r.game.card_data), "SEA-LV5");
}

#[test]
fn bt19_082_does_not_trigger_on_non_aqua_attacker_and_has_security_clause() {
    let mut r = builder().hand(0, &["SEA-LV5"]).start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);
    r.set_turn(2);
    let yao = r.place_on_field(0, CARD_ID, Some(0));
    let plain = r.place_on_field(0, "PLAIN-LV4", Some(0));

    r.attack_player(plain, 1, false);
    assert!(!r.game.players[0].battle_area[yao.index as usize].is_suspended);
    assert_eq!(
        r.game.players[0].battle_area[plain.index as usize]
            .card_sources
            .len(),
        1
    );

    let compiled = r.compiled_card(CARD_ID).expect("BT19-082 compiles");
    assert!(compiled.effects.iter().any(|clause| matches!(
        clause,
        CompiledClause::Triggered(t) if t.when.contains(&CompiledTiming::OnSecurity)
    )));
}
