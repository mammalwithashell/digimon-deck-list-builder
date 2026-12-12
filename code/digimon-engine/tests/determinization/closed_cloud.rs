//! Exercise bounded real cloud-list decision prefixes, including parked effects.
//! The separate native pool probe checks full-game completion/truncation.
use super::support::*;
use digimon_engine::determinize::{beliefs::*, closed::materialize_closed};

fn assert_same_actor_observation(a: &digimon_engine::Game, b: &digimon_engine::Game, viewer: u8) {
    let registry = digimon_engine::card_registry::CardRegistry::from_cards(card_data());
    let profile = digimon_engine::observation::ObservationProfileId::StandardLiteV2;
    assert_eq!(digimon_engine::observation::build_observation_tensor(a, viewer, &registry, profile),
        digimon_engine::observation::build_observation_tensor(b, viewer, &registry, profile));
}

#[test]
fn printed_security_observers_have_direct_facts_and_require_runtime_reference_checks() {
    with_big_stack(|| {
        for (set, id) in [("ex12", "EX12-019"), ("bt26", "BT26-029")] {
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("cards")
                .join(set)
                .join(format!("{id}.yaml"));
            let compiled =
                digimon_dsl::compile::compile(&digimon_dsl::loader::load_file(&file).unwrap())
                    .unwrap();
            let mut checked = 0;
            for clause in &compiled.effects {
                if let digimon_dsl::compiled::CompiledClause::Triggered(c) = clause {
                    if c.when.iter().any(|t| {
                        matches!(
                            t,
                            digimon_dsl::compiled::CompiledTiming::OnOwnSecurityRemoved
                                | digimon_dsl::compiled::CompiledTiming::OnOpponentSecurityRemoved
                        )
                    }) {
                        // Syntax facts do not certify transitive callbacks. Checked worlds
                        // preserve a read obligation instead of silently returning None.
                        assert!(digimon_engine::dsl_cards::context_liveness::direct_references_unused(c), "{id}: {c:?}");
                        assert!(!digimon_engine::dsl_cards::context_liveness::ignores_event_card_identity(c), "{id}: {c:?}");
                        checked += 1;
                    }
                }
            }
            assert!(checked > 0);
        }
    });
}

/// Replay a recorded `{game_seed, cards, actions}` decision prefix, asserting
/// every recorded decision is the decision player's and legal.
pub(super) fn replay_fixture(fixture: &serde_json::Value) -> digimon_engine::Game {
    let cards: Vec<String> = serde_json::from_value(fixture["cards"].clone()).unwrap();
    let refs: Vec<_> = cards.iter().map(String::as_str).collect();
    let mut root = new_game_with(fixture["game_seed"].as_u64().unwrap(), &refs, &refs);
    root.enable_belief_knowledge().unwrap();
    root.turn_count = 1;
    for (i, step) in fixture["actions"].as_array().unwrap().iter().enumerate() {
        let p = step[0].as_u64().unwrap() as u8;
        let a = step[1].as_u64().unwrap() as u16;
        assert_eq!(decision_player(&root), p, "{}: decision {i} {step}", fixture["source"]);
        assert!(
            digimon_engine::build_action_mask(&root, p)[a as usize] > 0.5,
            "{}: decision {i} {step} is not legal",
            fixture["source"]
        );
        root.decode_action(a, p);
    }
    root
}

/// The closed-world checks shared by the security-observer and
/// link-continuation fixtures: the materialized world exists, is independent
/// of the opponent's unseen composition, and resolves the next decision the
/// same way.
pub(super) fn check_closed_fixture(
    root: &digimon_engine::Game,
    cards: Vec<String>,
    label: &str,
) {
    let viewer = decision_player(root);
    let memory = root.belief_knowledge(viewer).unwrap().clone();
    let prior = WeightedDeckPrior::new(
        PriorSnapshot::new(
            "standard",
            label,
            cards.iter().cloned().collect(),
            vec![CandidateDeck { cards, weight: 1.0 }],
            0.1,
            128,
        )
        .unwrap(),
    )
    .unwrap();
    let a = materialize_closed(root, viewer, &memory, &prior, 88).unwrap_or_else(|e| {
        panic!(
            "{e}; queue={:?}; frames={:?}",
            root.effect_queue, root.pending_selection_resume
        )
    });
    let known: std::collections::HashSet<_> = serde_json::to_value(&memory).unwrap()["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["instance"].as_u64().unwrap() as u16)
        .collect();
    let mut changed = root.clone();
    let replacement = changed
        .card_data
        .iter()
        .position(|c| c.card_id == "ST1-02")
        .unwrap();
    let opp = &mut changed.players[(1 - viewer) as usize];
    for c in opp
        .hand
        .iter_mut()
        .chain(&mut opp.deck)
        .chain(&mut opp.security)
    {
        if !known.contains(&c.card_index) {
            c.data_index = replacement;
        }
    }
    opp.original_deck.clear();
    assert_same_actor_observation(root, &changed, viewer);
    let b = materialize_closed(&changed, viewer, &memory, &prior, 88).unwrap();
    assert_eq!(full_zone_dump(&a), full_zone_dump(&b));
    let mask = digimon_engine::build_action_mask(&a, viewer);
    assert_eq!(mask, digimon_engine::build_action_mask(root, viewer));
    let action = mask
        .iter()
        .enumerate()
        .find(|(i, v)| **v > 0.5 && *i != digimon_engine::action::PASS as usize)
        .unwrap()
        .0 as u16;
    let mut a = a;
    let mut b = b;
    a.decode_action(action, viewer);
    b.decode_action(action, viewer);
    assert_eq!(a.to_scenario(), b.to_scenario());
}

fn check_fixture_file(text: &str, label: &str) {
    let fixtures: serde_json::Value = serde_json::from_str(text).unwrap();
    for fixture in fixtures.as_array().unwrap() {
        let root = replay_fixture(fixture);
        let cards: Vec<String> = serde_json::from_value(fixture["cards"].clone()).unwrap();
        check_closed_fixture(&root, cards, label);
    }
}

/// Recorded prefixes end with a security-removal observer queued or parked
/// (regenerate with `fixture_regen`, see that module).
#[test]
fn queued_and_optional_security_observers_discard_only_unused_private_references() {
    with_big_stack(|| {
        check_fixture_file(
            include_str!("fixtures/security-observer-contexts.json"),
            "security-observer-regression",
        )
    });
}

/// Recorded prefixes end inside a parked link selection continuation
/// (regenerate with `fixture_regen`, see that module).
#[test]
fn link_selection_continuations_are_composition_independent_and_resolve() {
    with_big_stack(|| {
        check_fixture_file(
            include_str!("fixtures/link-continuations.json"),
            "link-continuation-regression",
        )
    });
}

#[test]
fn ordered_stack_return_routes_eggs_to_the_egg_deck_without_corrupting_counts() {
    with_big_stack(|| {
        use digimon_dsl::compiled::{
            CompiledBindingRef, CompiledFormula, CompiledStackPosition, CompiledStep,
        };
        use digimon_engine::{
            dsl_cards::{bindings::Bindings, step::run_steps},
            effect_context::EffectContext,
            permanent::{Permanent, PermanentHandle},
        };
        let mut g = new_game_with(91, D1, D1);
        let egg = g.players[1].digitama_deck.pop().unwrap();
        let egg_handle = egg.handle();
        let top = g.players[1].hand.pop().unwrap();
        // In a combined stack an egg can be above the retained base card.
        let base = g.players[1].hand.pop().unwrap();
        let mut stack = Permanent::new(base, 0);
        stack.digivolve(egg, 0);
        stack.digivolve(top, 0);
        g.players[1].battle_area.push(stack);
        let deck_count = g.players[1].deck.len();
        let egg_count = g.players[1].digitama_deck.len();
        g.enable_belief_knowledge().unwrap();
        g.mulligan_pending.clear();
        g.current_phase = digimon_engine::enums::GamePhase::Main;
        let source = g.players[0].hand[0].handle();
        let mut bindings = Bindings::new();
        bindings.insert_permanent(
            "target",
            PermanentHandle {
                player: 1,
                index: 0,
            },
        );
        run_steps(
            &[CompiledStep::ReturnTopStackedToDeck {
                targets: CompiledBindingRef::Named("target".into()),
                count: CompiledFormula::Literal(2),
                position: CompiledStackPosition::Top,
                prompt: "Order both".into(),
            }],
            &mut EffectContext::new(&mut g, source, None, 0),
            &mut bindings,
        );
        for _ in 0..4 {
            if g.pending_selection.is_none() {
                break;
            }
            let p = decision_player(&g);
            let mask = digimon_engine::build_action_mask(&g, p);
            let action = mask.iter().position(|v| *v > 0.5).unwrap() as u16;
            g.decode_action(action, p);
        }
        assert_eq!(g.players[1].deck.len(), deck_count + 1);
        assert_eq!(g.players[1].digitama_deck.len(), egg_count + 1);
        assert!(g.players[1]
            .deck
            .iter()
            .all(|c| c.card_kind(&g.card_data) != digimon_engine::enums::CardKind::DigiEgg));
        let cards: Vec<_> = D1.iter().map(|c| c.to_string()).collect();
        let prior = WeightedDeckPrior::new(
            PriorSnapshot::new(
                "standard",
                "egg-route-regression",
                cards.iter().cloned().collect(),
                vec![CandidateDeck { cards, weight: 1.0 }],
                0.1,
                128,
            )
            .unwrap(),
        )
        .unwrap();
        for viewer in 0..2 {
            for seed in [1, 4, 7, 88] {
                let world = materialize_closed(
                    &g,
                    viewer,
                    g.belief_knowledge(viewer).unwrap(),
                    &prior,
                    seed,
                )
                .unwrap();
                assert_eq!(
                    world.players[1].digitama_deck.last().unwrap().handle(),
                    egg_handle
                );
            }
        }
    });
}

/// Every belief fact that carries a position (a known card, or a concealed
/// placement) must name the place its card really occupies in the deck,
/// security stack or Digi-Egg deck. Returns how many facts were checked.
pub(super) fn assert_belief_positions_match_zones(
    game: &digimon_engine::Game,
    context: &str,
) -> usize {
    let mut checked = 0;
    for seat in 0..2 {
        let facts = serde_json::to_value(game.belief_knowledge(seat).unwrap()).unwrap();
        for fact in facts["cards"]
            .as_array()
            .unwrap()
            .iter()
            .chain(facts["concealed_positions"].as_array().unwrap())
            .filter(|c| !c["position"].is_null())
        {
            let owner = fact["owner"].as_u64().unwrap() as usize;
            let zone = match fact["zone"].as_str().unwrap() {
                "deck" => &game.players[owner].deck,
                "security" => &game.players[owner].security,
                "digitama" => &game.players[owner].digitama_deck,
                _ => continue,
            };
            let actual = zone
                .iter()
                .rev()
                .position(|c| c.card_index == fact["instance"].as_u64().unwrap() as u16);
            assert_eq!(
                actual,
                Some(fact["position"].as_u64().unwrap() as usize),
                "{context}, seat {seat}, stale {fact}"
            );
            checked += 1;
        }
    }
    checked
}

/// The closed world for the decision player of a Chronomon-history state.
pub(super) fn materialize_chronomon_history_world(
    game: &digimon_engine::Game,
    cards: &[String],
) -> Result<digimon_engine::Game, String> {
    let prior = WeightedDeckPrior::new(
        PriorSnapshot::new(
            "standard",
            "native-security-history",
            cards.iter().cloned().collect(),
            vec![CandidateDeck {
                cards: cards.to_vec(),
                weight: 1.0,
            }],
            0.1,
            128,
        )
        .unwrap(),
    )
    .unwrap();
    let viewer = decision_player(game);
    materialize_closed(
        game,
        viewer,
        game.belief_knowledge(viewer).unwrap(),
        &prior,
        88,
    )
}

/// A recorded Chronomon mirror game (regenerate with `fixture_regen`, see that
/// module): the belief positions stay true after every decision, and the
/// final state has a closed world.
#[test]
fn native_chronomon_security_history_positions_remain_consistent() {
    with_big_stack(|| {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/chronomon-security-history.json")).unwrap();
        let cards: Vec<String> = serde_json::from_value(fixture["cards"].clone()).unwrap();
        let refs: Vec<_> = cards.iter().map(String::as_str).collect();
        let mut game = new_game_with(fixture["game_seed"].as_u64().unwrap(), &refs, &refs);
        game.enable_belief_knowledge().unwrap();
        game.turn_count = 1;
        for (decision, step) in fixture["actions"].as_array().unwrap().iter().enumerate() {
            let player = step[0].as_u64().unwrap() as u8;
            let action = step[1].as_u64().unwrap() as u16;
            assert_eq!(decision_player(&game), player, "decision {decision} {step}");
            assert!(
                digimon_engine::build_action_mask(&game, player)[action as usize] > 0.5,
                "decision {decision} {step}"
            );
            game.decode_action(action, player);
            assert_belief_positions_match_zones(&game, &format!("after decision {decision} {step}"));
        }
        materialize_chronomon_history_world(&game, &cards).unwrap();
    });
}

#[test]
fn event_card_liveness_proof_rejects_context_reads_and_unaudited_shapes() {
    use digimon_dsl::compiled::*;
    use digimon_engine::dsl_cards::context_liveness::ignores_event_card_identity as safe;
    let mut clause = CompiledTriggeredClause {
        when: vec![CompiledTiming::OnOwnSecurityRemoved],
        scope: CompiledScope::FaceUp,
        active_when: None,
        condition: None,
        trigger_if: None,
        timing_conditions: vec![],
        optional: true,
        outer_prompt: false,
        requires_target_to_activate: false,
        opt_group: None,
        once_per_turn: false,
        as_option_effect: false,
        max_per_turn: None,
        process: vec![CompiledStep::GainMemory(1)],
        summary: None,
        summary_key: None,
    };
    assert!(digimon_engine::dsl_cards::context_liveness::direct_references_unused(&clause));
    assert!(!safe(&clause), "memory changes can invoke opaque UntilCondition readers");
    clause.process.clear();
    assert!(safe(&clause), "the empty context-independent clause retains its certificate");
    clause.process = vec![CompiledStep::GainMemory(1)];
    clause.condition = Some(CompiledPredicate {
        event_card_name_contains: Some("Greymon".into()),
        ..Default::default()
    });
    assert!(!safe(&clause));
    clause.condition = None;
    clause.process = vec![CompiledStep::EffectInitiatedDigivolve {
        target: CompiledBindingRef::EventCard,
        from_hand: CompiledBindingRef::Named("selected".into()),
        cost: CompiledCostDelta::Free,
        ignore_requirements: false,
        ignore_level: false,
        source_treated_as: None,
    }];
    assert!(!safe(&clause));
    clause.process = vec![CompiledStep::If {
        condition: CompiledPredicate::default(),
        then: vec![],
        else_branch: vec![],
    }];
    assert!(
        !safe(&clause),
        "unreviewed variants remain strict, even when empty"
    );
    clause.process = vec![CompiledStep::GainMemory(1)];
    clause.when = vec![CompiledTiming::OnPlay];
    assert!(!safe(&clause), "implicit timing gates also require review");
    assert!(
        !digimon_engine::effect::EffectBuilder::new(
            digimon_engine::card_source::CardHandle(0),
            digimon_engine::enums::EffectTiming::OnOwnSecurityRemoved
        )
        .build()
        .ignores_event_card_identity
    );
}

#[test]
fn identity_independent_queued_observer_does_not_keep_a_concealed_event_card() {
    with_big_stack(|| {
        use digimon_engine::{
            enums::{EffectTiming, Zone},
            permanent::{Permanent, PermanentHandle},
            selection::TriggerSource,
            trigger_context::{EventSubject, TriggerContext},
        };
        let rows: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../data/training_pools/ex13-20261026/distinct_training_decks.json"
        ))
        .unwrap();
        let cards: Vec<String> = serde_json::from_value(rows[2]["cards"].clone()).unwrap();
        let refs: Vec<_> = cards.iter().map(String::as_str).collect();
        let prior = WeightedDeckPrior::new(
            PriorSnapshot::new(
                "standard",
                "queued-context-regression",
                cards.iter().cloned().collect(),
                vec![CandidateDeck {
                    cards: cards.clone(),
                    weight: 1.0,
                }],
                0.1,
                128,
            )
            .unwrap(),
        )
        .unwrap();
        let mut g = new_game_with(92, &refs, &refs);
        let index = g.players[0]
            .hand
            .iter()
            .position(|c| c.card_id(&g.card_data) == "BT24-084")
            .or_else(|| {
                let i = g.players[0]
                    .deck
                    .iter()
                    .position(|c| c.card_id(&g.card_data) == "BT24-084")
                    .unwrap();
                let c = g.players[0].deck.remove(i);
                g.players[0].hand.push(c);
                Some(g.players[0].hand.len() - 1)
            })
            .unwrap();
        let card = g.players[0].hand.remove(index);
        g.players[0].battle_area.push(Permanent::new(card, 0));
        // Drive a real selection/evolution, including its cost and trigger chain.
        let index = g.players[0]
            .deck
            .iter()
            .position(|c| c.card_id(&g.card_data) == "BT24-034")
            .unwrap();
        let base = g.players[0].deck.remove(index);
        g.players[0].battle_area.push(Permanent::new(base, 0));
        let index = g.players[0]
            .deck
            .iter()
            .position(|c| c.card_id(&g.card_data) == "BT26-029")
            .unwrap();
        let evolution = g.players[0].deck.remove(index);
        g.players[0].hand.push(evolution);
        let hidden = g.players[1].hand[0].handle();
        g.enable_belief_knowledge().unwrap();
        g.mulligan_pending.clear();
        g.current_phase = digimon_engine::enums::GamePhase::Main;
        let mut context = TriggerContext::default();
        context.event_card = (Some(hidden)).into();
        context.target_card = (Some(hidden)).into();
        context.subject = (Some(EventSubject::Card {
            card: hidden,
            zone: Zone::Hand,
        })).into();
        context.affected_player = Some(0);
        g.enqueue_triggered(
            EffectTiming::OnOwnSecurityRemoved,
            TriggerSource::Permanent(PermanentHandle {
                player: 0,
                index: 0,
            }),
        );
        assert!(!g.effect_queue.is_empty());
        g.effect_queue[0].trigger_context = Some(context);
        let memory = g.belief_knowledge(0).unwrap().clone();
        let mut parked = g.clone();
        parked.drain_effect_queue();
        assert!(parked.pending_selection.is_some());
        materialize_closed(&parked, 0, parked.belief_knowledge(0).unwrap(), &prior, 88).unwrap();
        let a = materialize_closed(&g, 0, &memory, &prior, 88).unwrap();
        let mut changed = g.clone();
        changed.players[1].hand[0].data_index = changed
            .card_data
            .iter()
            .position(|c| c.card_id == "ST1-02")
            .unwrap();
        changed.players[1].original_deck.clear();
        let b = materialize_closed(&changed, 0, &memory, &prior, 88).unwrap();
        assert_eq!(full_zone_dump(&a), full_zone_dump(&b));
        assert!(g.effect_queue[0]
            .trigger_context
            .as_ref()
            .unwrap()
            .event_card.read()
            .is_some());
        // Projection removes the handle, but an actual read must fail; None
        // would silently alter event-presence and target fallback semantics.
        let projected = a.effect_queue[0].trigger_context.as_ref().unwrap();
        assert!(std::panic::catch_unwind(|| projected.event_card.read()).is_err());
        assert!(std::panic::catch_unwind(|| projected.target_card.read()).is_err());
        assert!(std::panic::catch_unwind(|| projected.subject.read()).is_err());
        assert!(!format!("{projected:?}").contains(&format!("{hidden:?}")));
        // Hold the hypothetical physical state fixed so a draw is not a confounder.
        let mut original = a.clone();
        original.effect_queue[0].trigger_context = g.effect_queue[0].trigger_context.clone();
        let mut sampled = a;
        original.drain_effect_queue();
        sampled.drain_effect_queue();
        for _ in 0..16 {
            let player = decision_player(&original);
            let ma = digimon_engine::build_action_mask(&original, player);
            let mb = digimon_engine::build_action_mask(&sampled, player);
            assert_eq!(ma, mb);
            let Some(action) = ma
                .iter()
                .enumerate()
                .find(|(a, v)| **v > 0.5 && *a != digimon_engine::action::PASS as usize)
                .map(|(a, _)| a)
                .or_else(|| ma.iter().position(|v| *v > 0.5))
            else {
                break;
            };
            if original.pending_selection.is_none() {
                break;
            }
            original.decode_action(action as u16, player);
            sampled.decode_action(action as u16, player);
            assert_eq!(
                original.players[0].battle_area[0].is_suspended,
                sampled.players[0].battle_area[0].is_suspended
            );
        }
        assert_eq!(original.to_scenario(), sampled.to_scenario());
        assert!(sampled.players[0].battle_area[0].is_suspended);
        assert!(sampled.players[0].battle_area[1].card_sources.len() > 1);
    });
}

#[test]
fn cloud_pool_continuations_are_composition_independent_and_resolve() {
    let rows: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../data/training_pools/ex13-20261026/distinct_training_decks.json"
    ))
    .unwrap();
    let rows = rows.as_array().unwrap();
    let focus = std::env::var("DIGIMON_BELIEF_TEST_CASE")
        .ok()
        .map(|v| v.parse::<usize>().unwrap());
    let tasks: Vec<(usize, u64, String, Vec<String>)> = rows
        .iter()
        .enumerate()
        .filter(|(case, _)| focus.is_none_or(|f| f == *case))
        .flat_map(|(case, row)| {
            let archetype = row["archetype"].as_str().unwrap_or("").to_string();
            let cards: Vec<String> = serde_json::from_value(row["cards"].clone()).unwrap();
            [0u64, 1000]
                .into_iter()
                .map(move |offset| (case, offset, archetype.clone(), cards.clone()))
        })
        .collect();
    let selected = tasks.len();
    let workers = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4)
        .clamp(1, 8)
        .min(selected.max(1));
    let next_task = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::<(usize, u64, usize, Vec<String>)>::with_capacity(
        selected,
    ));

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let tasks_ref = &tasks;
            let next_ref = &next_task;
            let results_ref = &results;
            handles.push(
                std::thread::Builder::new()
                    .stack_size(256 * 1024 * 1024)
                    .spawn_scoped(scope, move || {
                        loop {
                            let idx = next_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if idx >= tasks_ref.len() {
                                break;
                            }
                            let (case, offset, archetype, cards) = &tasks_ref[idx];
                            let (case, offset) = (*case, *offset);
                            let mut local_failures = Vec::new();
                            let mut local_checked = 0usize;
                            let refs: Vec<&str> = cards.iter().map(String::as_str).collect();
                            let prior = WeightedDeckPrior::new(
                                PriorSnapshot::new(
                                    "standard",
                                    "cloud-continuation-regression",
                                    cards.iter().cloned().collect(),
                                    vec![CandidateDeck {
                                        cards: cards.clone(),
                                        weight: 1.0,
                                    }],
                                    0.1,
                                    128,
                                )
                                .unwrap(),
                            )
                            .unwrap();
                            let mut game =
                                new_game_with(20261029 + case as u64 + offset, &refs, &refs);
                            game.enable_belief_knowledge().unwrap();
                            let mut rng = Lcg(1949 + case as u64 + offset);
                            let replacement = game
                                .card_data
                                .iter()
                                .position(|c| c.card_id == "ST1-02")
                                .unwrap();
                            for decision in 0..128 {
                                if game.game_over {
                                    break;
                                }
                                let viewer = decision_player(&game);
                                let memory = game.belief_knowledge(viewer).unwrap().clone();
                                let seed = decision as u64 + 999;
                                let world =
                                    match materialize_closed(&game, viewer, &memory, &prior, seed) {
                                        Ok(w) => w,
                                        Err(e) => {
                                            let locate = |handle| {
                                                game.players.iter().find_map(|p| {
                                                    [
                                                        ("hand", &p.hand),
                                                        ("deck", &p.deck),
                                                        ("security", &p.security),
                                                        ("trash", &p.trash),
                                                    ]
                                                    .into_iter()
                                                    .find_map(|(zone, cards)| {
                                                        cards
                                                            .iter()
                                                            .position(|c| c.handle() == handle)
                                                            .map(|index| (p.id, zone, index))
                                                    })
                                                })
                                            };
                                            if e.contains("position") {
                                                for (owner, instance, zone, pos) in
                                                    memory.positioned_facts()
                                                {
                                                    eprintln!(
                                                        "position forensic owner={owner} instance={instance} zone={zone:?} pos={pos} location={:?} deck_counts={:?}",
                                                        locate(digimon_engine::card_source::CardHandle(instance)),
                                                        game.players.iter().map(|p| (p.deck.len(), p.security.len())).collect::<Vec<_>>()
                                                    );
                                                }
                                            }
                                            if e.contains("effect queue") {
                                                for q in game.effect_queue.iter() {
                                                    eprintln!(
                                                        "queue forensic source={:?} controller={} card={} location={:?} attribution={:?}",
                                                        q.source_card, q.controller, q.card_id, locate(q.source_card), q.attribution_source_card
                                                    );
                                                }
                                            }
                                            let location = match game
                                                .pending_selection_resume
                                                .as_ref()
                                                .and_then(|s| s.frames.last())
                                            {
                                                Some(digimon_engine::resume::ResumeFrame::RunTail {
                                                    prov,
                                                    ..
                                                }) => format!(
                                                    " source location {:?}",
                                                    locate(prov.source_card)
                                                ),
                                                _ => String::new(),
                                            };
                                            eprintln!("case {case} decision {decision}: {e}{location}");
                                            if let Some(
                                                digimon_engine::resume::ResumeFrame::RunTail {
                                                    trigger_context: Some(c),
                                                    ..
                                                },
                                            ) = game
                                                .pending_selection_resume
                                                .as_ref()
                                                .and_then(|s| s.frames.last())
                                            {
                                                for h in [
                                                    c.source_effect
                                                        .and_then(|e| e.source_card.read()),
                                                    c.target_card.read(),
                                                    c.event_card.read(),
                                                    c.event_source_card,
                                                    c.event_host_card,
                                                ]
                                                .into_iter()
                                                .flatten()
                                                {
                                                    eprintln!(
                                                        "context forensic handle={h:?} location={:?}",
                                                        locate(h)
                                                    );
                                                }
                                            }
                                            local_failures.push(format!(
                                                "case {case} offset {offset} \"{archetype}\" decision {decision}: {e}; frame {:?}",
                                                game.pending_selection_resume
                                            ));
                                            break;
                                        }
                                    };
                                // Corrupt only the source's UNENTITLED opposing composition. The
                                // same restricted evidence and seed must still give the same world.
                                let mut other = game.clone();
                                let known: std::collections::HashSet<u16> =
                                    memory.known_instances().collect();
                                {
                                    let opp = &mut other.players[(1 - viewer) as usize];
                                    for c in opp
                                        .hand
                                        .iter_mut()
                                        .chain(&mut opp.deck)
                                        .chain(&mut opp.security)
                                    {
                                        if !known.contains(&c.card_index) {
                                            c.data_index = replacement;
                                        }
                                    }
                                    for c in opp
                                        .battle_area
                                        .iter_mut()
                                        .chain(opp.breeding_area.iter_mut())
                                        .flat_map(|p| {
                                            p.card_sources.iter_mut().chain(&mut p.linked_cards)
                                        })
                                        .filter(|c| c.face_down && !known.contains(&c.card_index))
                                    {
                                        c.data_index = replacement;
                                    }
                                    opp.original_deck.clear();
                                }
                                let alternate =
                                    materialize_closed(&other, viewer, &memory, &prior, seed)
                                        .unwrap();
                                assert_eq!(full_zone_dump(&world), full_zone_dump(&alternate));
                                assert_eq!(world.to_scenario(), alternate.to_scenario());
                                let mask = digimon_engine::build_action_mask(&game, viewer);
                                let action = rng.pick(&mask).expect("nonterminal legal decision");
                                let mut a = world;
                                let mut b = alternate;
                                a.decode_action(action, viewer);
                                b.decode_action(action, viewer);
                                assert_eq!(a.to_scenario(), b.to_scenario());
                                local_checked += 1;
                                game.decode_action(action, viewer);
                                for seat in 0..2 {
                                    let ledger = game.belief_knowledge(seat).unwrap();
                                    for (owner, instance, zone, position) in
                                        ledger.positioned_facts()
                                    {
                                        let cards = match zone {
                                            KnowledgeZone::Deck => &game.players[owner as usize].deck,
                                            KnowledgeZone::Security => {
                                                &game.players[owner as usize].security
                                            }
                                            KnowledgeZone::Digitama => {
                                                &game.players[owner as usize].digitama_deck
                                            }
                                            _ => continue,
                                        };
                                        let actual = cards
                                            .iter()
                                            .rev()
                                            .position(|c| c.card_index == instance);
                                        assert_eq!(
                                            actual,
                                            Some(position),
                                            "case {case} offset {offset} decision {decision} action {action} seat {seat} stale fact owner={owner} instance={instance} zone={zone:?} pos={position}"
                                        );
                                    }
                                }
                            }
                            results_ref.lock().unwrap().push((
                                case,
                                offset,
                                local_checked,
                                local_failures,
                            ));
                        }
                    })
                    .expect("spawn closed_cloud worker"),
            );
        }
        for h in handles {
            h.join().expect("closed_cloud worker panicked");
        }
    });

    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(case, offset, _, _)| (*case, *offset));
    let mut checked = 0usize;
    let mut failures = Vec::new();
    for (_, _, local_checked, local_failures) in results {
        checked += local_checked;
        failures.extend(local_failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        selected > 0 && checked >= selected * 2,
        "every selected list must exercise both seats"
    );
}
