use digimon_dsl::compiled::CompiledAltPathKind;
use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT19-025";

fn digimon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(dp);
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
    let mut zeig = digimon("ZEIG-LV6", "ZeigGreymon", 6, 11000, &["Cyborg", "Blue Flare"]);
    zeig.evo_costs = vec![EvoCost {
        card_color: CardColor::Blue as u8,
        level: 5,
        memory_cost: 3,
    }];

    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-025 YAML loads")
        .add_card(zeig)
        .add_card(digimon("BF-LV4", "Greymon", 4, 5000, &["Dinosaur", "Blue Flare"]))
        .add_card(digimon("BF-LV5", "Cyberdramon", 5, 7000, &["Cyborg", "Blue Flare"]))
        .add_card(digimon("NON-BF-LV4", "Garurumon", 4, 5000, &["Beast"]))
        .add_card(digimon("OPP-LV3", "Agumon", 3, 2000, &["Reptile"]))
        .add_card(digimon("OPP-LV4", "Greymon", 4, 5000, &["Dinosaur"]))
        .add_card(tamer("KIRIHA", "Kiriha Aonuma"))
        .deck(0, &["OPP-LV3"; 6])
        .deck(1, &["OPP-LV3"; 6])
        .memory(5)
}

#[test]
fn bt19_025_metadata_digixros_and_material_save() {
    let r = builder().start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-025 compiled");
    assert_eq!((compiled.level, compiled.dp, compiled.cost), (Some(5), Some(7000), Some(7)));
    assert!(compiled
        .alt_paths
        .iter()
        .any(|p| p.kind == CompiledAltPathKind::DigiXros && p.materials.len() == 2));
}

#[test]
fn bt19_025_on_play_grants_rush_for_the_turn() {
    let mut r = builder().start();
    r.skip_mulligan();
    let mg = r.place_on_field(0, CARD_ID, Some(0));
    assert!(!r.game.has_keyword(mg, Keyword::Rush));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(mg));
    r.game.drain_effect_queue();
    assert!(r.game.has_keyword(mg, Keyword::Rush));
}

#[test]
fn bt19_025_when_attacking_dedigivolves_then_digivolves_from_under_tamer() {
    let mut r = builder().start();
    r.skip_mulligan();
    let mg = r.place_on_field(0, CARD_ID, Some(0));
    let kiriha = r.place_on_field(0, "KIRIHA", Some(0));
    r.push_source(kiriha, "ZEIG-LV6");
    let opp = r.place_stack(1, &["OPP-LV3", "OPP-LV4"]);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(mg));
    r.game.drain_effect_queue();

    // Step 1: De-Digivolve 1 on opp stack.
    let v = r.pending_selection_view().expect("choose dedigivolve target");
    let action = encode_attack(0, opp.index as u16);
    assert!(v.valid_action_ids.contains(&action));
    r.execute_action(0, action).expect("pick opp target");
    if r.pending_is_count_declaration() {
        r.declare_max_count().expect("declare 1");
    }

    // Step 2: digivolve into ZEIG-LV6 from under Kiriha free.
    let mem_before = r.memory();
    r.choose_prompt_card("ZEIG-LV6", None)
        .expect("choose ZeigGreymon from under Tamer");
    r.auto_resolve().expect("finish digivolve");

    assert_eq!(r.game.players[1].battle_area[opp.index as usize].card_sources.len(), 1);
    assert_eq!(
        r.game.players[0].battle_area[mg.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "ZEIG-LV6"
    );
    assert_eq!(r.memory(), mem_before);
}

#[test]
fn bt19_025_inherited_end_of_attack_plays_lv4_or_lower_blue_flare_from_under_tamer() {
    let mut r = builder().start();
    r.skip_mulligan();
    let carrier = r.place_stack(0, &[CARD_ID, "ZEIG-LV6"]);
    let kiriha = r.place_on_field(0, "KIRIHA", Some(0));
    r.push_source(kiriha, "BF-LV4");
    r.push_source(kiriha, "BF-LV5");
    r.push_source(kiriha, "NON-BF-LV4");

    r.game
        .enqueue_triggered(EffectTiming::EndOfAttack, TriggerSource::Permanent(carrier));
    r.game.drain_effect_queue();

    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["BF-LV4".to_string()]);
    r.choose_prompt_card("BF-LV4", None)
        .expect("play BF-LV4 free");
    r.auto_resolve().expect("finish play");

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "BF-LV4"));
}
