use super::*;
use digimon_engine::search::{EvalRequest, Evaluation, PolicyValueFn};
use digimon_engine::selfplay::opponents::{HistoricalOpponents, OpponentEntry, OpponentManifest};
use digimon_engine::selfplay::run_self_play_with_opponents;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

fn manifest(probability: f64) -> OpponentManifest {
    OpponentManifest {
        schema: "search-opponent-pool-v1".into(),
        selfplay_probability: probability,
        opponents: vec![OpponentEntry {
            id: "old".into(),
            path: "old.onnx".into(),
            sha256: "a".repeat(64),
            metadata_sha256: "b".repeat(64),
            weight: 1.0,
            decks: None,
            mode: Default::default(),
            observation_profile: None,
        }],
        learner_decks: None,
    }
}

#[test]
fn assignments_are_weighted_paired_and_independent_of_chunks() {
    let mut pool = manifest(0.5);
    let mut other = pool.opponents[0].clone();
    other.id = "older".into();
    other.sha256 = "c".repeat(64);
    other.weight = 3.0;
    pool.opponents.push(other);
    pool.validate().unwrap();
    let assigned: Vec<_> = (0..2000).map(|i| pool.assignment(91, i)).collect();
    for i in (0..2000).step_by(2) {
        assert_eq!(assigned[i], assigned[i + 1]);
    }
    assert_eq!(
        assigned[77..121],
        (77..121)
            .map(|i| pool.assignment(91, i))
            .collect::<Vec<_>>()
    );
    let counts = [None, Some(0), Some(1)].map(|x| assigned.iter().filter(|&&a| a == x).count());
    assert!((850..1150).contains(&counts[0]));
    assert!(counts[2] > counts[1] * 2);
}

#[test]
fn invalid_pool_configuration_fails_closed() {
    for p in [f64::NAN, -0.1, 1.1] {
        assert!(manifest(p).validate().is_err());
    }
    let mut pool = manifest(0.0);
    pool.opponents[0].weight = 0.0;
    assert!(pool.validate().is_err());
    pool.opponents[0].weight = 1.0;
    pool.opponents.push(pool.opponents[0].clone());
    assert!(pool.validate().is_err());
    pool.opponents.clear();
    assert!(pool.validate().is_err());
}

#[test]
fn native_pool_loader_rejects_changed_assets_and_current_model_aliases() {
    use digimon_engine::selfplay::opponents::file_sha256;
    let root = std::env::temp_dir().join(format!("history-hashes-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let current = root.join("current.onnx");
    let old = root.join("old.onnx");
    let meta = root.join("old.onnx.meta.json");
    let path = root.join("pool.json");
    std::fs::write(&current, "current").unwrap();
    std::fs::write(&old, "older").unwrap();
    std::fs::write(&meta, "metadata").unwrap();
    let mut pool = manifest(0.5);
    pool.opponents[0].sha256 = file_sha256(&old).unwrap();
    pool.opponents[0].metadata_sha256 = file_sha256(&meta).unwrap();
    std::fs::write(&path, serde_json::to_vec(&pool).unwrap()).unwrap();
    assert_eq!(
        OpponentManifest::load(&path, &current).unwrap().opponents[0].path,
        old
    );
    std::fs::write(&old, "changed").unwrap();
    assert!(OpponentManifest::load(&path, &current)
        .unwrap_err()
        .contains("hash mismatch"));
    std::fs::write(&old, "older").unwrap();
    std::fs::write(&meta, "changed").unwrap();
    assert!(OpponentManifest::load(&path, &current)
        .unwrap_err()
        .contains("hash mismatch"));
    std::fs::write(&current, "older").unwrap();
    assert!(OpponentManifest::load(&path, &current)
        .unwrap_err()
        .contains("aliases"));
}

struct CountingUniform(Arc<AtomicUsize>);
impl PolicyValueFn for CountingUniform {
    fn evaluate_batch(&mut self, requests: &[EvalRequest]) -> Vec<Evaluation> {
        self.0.fetch_add(requests.len(), Ordering::Relaxed);
        UniformEvaluator.evaluate_batch(requests)
    }
}

fn receipt(path: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(path.join("manifest.json")).unwrap()).unwrap()
}

#[test]
fn historical_seats_keep_search_targets_and_filter_only_opponent_rows() {
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(|| {
            let data = load_card_data();
            let decks = vec![
                D1.iter().map(|s| s.to_string()).collect(),
                D2.iter().map(|s| s.to_string()).collect(),
            ];
            let root =
                std::env::temp_dir().join(format!("historical-opponents-{}", std::process::id()));
            let mut config = SelfPlayConfig {
                games: 2,
                seed: 31,
                decision_cap: 40,
                shard_rows: 100000,
                evaluation_batch_size: 2,
                ..Default::default()
            };
            config.search.worlds = 2;
            config.search.search.simulations = 6;
            let baseline = root.join("baseline");
            run_self_play(
                &data,
                &decks,
                &[],
                &mut UniformEvaluator,
                &config,
                &baseline,
                "uniform",
            )
            .unwrap();
            let old_calls = Arc::new(AtomicUsize::new(0));
            let current_calls = Arc::new(AtomicUsize::new(0));
            let mut pool = HistoricalOpponents {
                manifest: manifest(0.0),
                evaluators: vec![Box::new(CountingUniform(old_calls.clone()))],
                policies: Vec::new(),
                profiles: Vec::new(),
            };
            let history = root.join("history");
            run_self_play_with_opponents(
                &data,
                &decks,
                &[],
                &mut CountingUniform(current_calls.clone()),
                &config,
                &history,
                "uniform",
                Some(&mut pool),
            )
            .unwrap();
            assert!(old_calls.load(Ordering::Relaxed) > 0);
            assert!(current_calls.load(Ordering::Relaxed) > 0);
            let old = receipt(&baseline);
            let new = receipt(&history);
            for key in [
                "wins",
                "decisions_total",
                "forced_decisions_total",
                "game_decks",
                "search",
            ] {
                assert_eq!(old[key], new[key], "{key}");
            }
            let records = new["opponent_games"].as_array().unwrap();
            for (i, r) in records.iter().enumerate() {
                assert_eq!(
                    r["learner_seat"].as_u64().unwrap() ^ r["first_player"].as_u64().unwrap(),
                    i as u64
                );
                let learner = r["learner_seat"].as_u64().unwrap() as usize;
                assert_eq!(r["training_rows_by_seat"][1 - learner], 0);
            }
            let b = baseline.join("shard-000");
            let h = history.join("shard-000");
            let ids = npy::read(&b.join("game_id.npy")).unwrap().as_i32().unwrap();
            let movers = npy::read(&b.join("mover.npy")).unwrap().as_u8().unwrap();
            let keep: Vec<_> = ids
                .iter()
                .zip(&movers)
                .enumerate()
                .filter_map(|(i, (&g, &m))| (records[g as usize]["learner_seat"] == m).then_some(i))
                .collect();
            for file in [
                "obs.npy",
                "z.npy",
                "terminated.npy",
                "mover.npy",
                "game_id.npy",
            ] {
                let source = npy::read(&b.join(file)).unwrap();
                let target = npy::read(&h.join(file)).unwrap();
                let width = source.body.len() / ids.len();
                let expected: Vec<u8> = keep
                    .iter()
                    .flat_map(|&i| source.body[i * width..(i + 1) * width].to_vec())
                    .collect();
                assert_eq!(target.body, expected, "{file}");
            }
            let offsets = npy::read(&b.join("policy_offsets.npy"))
                .unwrap()
                .as_i64()
                .unwrap();
            for file in ["policy_actions.npy", "policy_visits.npy"] {
                let source = npy::read(&b.join(file)).unwrap();
                let expected: Vec<u8> = keep
                    .iter()
                    .flat_map(|&i| {
                        source.body[offsets[i] as usize * 4..offsets[i + 1] as usize * 4].to_vec()
                    })
                    .collect();
                assert_eq!(npy::read(&h.join(file)).unwrap().body, expected, "{file}");
            }
            // Split at an odd boundary: assignments and emitted targets stay identical.
            let mut combined = Vec::new();
            for i in 0..2 {
                config.games = 1;
                config.game_start = i;
                let split = root.join(format!("split-{i}"));
                run_self_play_with_opponents(
                    &data,
                    &decks,
                    &[],
                    &mut UniformEvaluator,
                    &config,
                    &split,
                    "uniform",
                    Some(&mut pool),
                )
                .unwrap();
                assert_eq!(receipt(&split)["opponent_games"][0], records[i as usize]);
                combined.extend(npy::read(&split.join("shard-000/obs.npy")).unwrap().body);
            }
            assert_eq!(combined, npy::read(&h.join("obs.npy")).unwrap().body);
            // Optional pool with 100% current-current must be byte-identical.
            config.games = 2;
            config.game_start = 0;
            pool.manifest.selfplay_probability = 1.0;
            let noop = root.join("noop");
            run_self_play_with_opponents(
                &data,
                &decks,
                &[],
                &mut UniformEvaluator,
                &config,
                &noop,
                "uniform",
                Some(&mut pool),
            )
            .unwrap();
            for entry in std::fs::read_dir(&b).unwrap() {
                let entry = entry.unwrap();
                assert_eq!(
                    std::fs::read(entry.path()).unwrap(),
                    std::fs::read(noop.join("shard-000").join(entry.file_name())).unwrap()
                );
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn specialist_deck_restrictions_validate_closed() {
    let mut pool = manifest(0.5);
    let names: Vec<String> = ["A:sha256:1:slot1", "B:sha256:2:slot1", "C:sha256:3:slot1"]
        .map(String::from)
        .to_vec();
    // Generalist mode (`learner_decks == None`): opponent deck restrictions are allowed
    // for archetype-locked specialist opponents, while empty/blank lists still fail.
    pool.opponents[0].decks = Some(vec!["B".into()]);
    pool.validate().unwrap();
    assert_eq!(
        pool.generalist_opponent_decks(&names).unwrap(),
        vec![Some(vec![1])]
    );
    pool.opponents[0].decks = Some(vec!["Z".into()]);
    assert!(pool.generalist_opponent_decks(&names).is_err());
    pool.opponents[0].decks = Some(vec![]);
    assert!(pool.validate().is_err());
    pool.opponents[0].decks = Some(vec!["  ".into()]);
    assert!(pool.validate().is_err());
    pool.opponents[0].decks = None;
    assert_eq!(pool.generalist_opponent_decks(&names).unwrap(), vec![None]);

    // Specialist mode (`learner_decks == Some(...)`): excludes learner archetypes.
    pool.opponents[0].decks = Some(vec!["B".into()]);
    pool.learner_decks = Some(vec!["A".into()]);
    pool.validate().unwrap();
    pool.opponents[0].decks = Some(vec!["A".into()]);
    assert!(pool.validate().is_err());
    pool.opponents[0].decks = Some(vec![]);
    assert!(pool.validate().is_err());
    pool.opponents[0].decks = None;
    pool.learner_decks = Some(vec![]);
    assert!(pool.validate().is_err());
    pool.learner_decks = Some(vec!["A".into()]);
    let decks = pool.specialist_decks(&names).unwrap().unwrap();
    assert_eq!(decks.learner, vec![0]);
    assert_eq!(decks.selfplay, vec![1, 2]);
    assert_eq!(decks.per_opponent, vec![vec![1, 2]]);
    pool.opponents[0].decks = Some(vec!["C".into()]);
    assert_eq!(pool.specialist_decks(&names).unwrap().unwrap().per_opponent, vec![vec![2]]);
    pool.opponents[0].decks = Some(vec!["Z".into()]);
    assert!(pool.specialist_decks(&names).is_err());
}

#[test]
fn generalist_mode_locks_specialist_opponents_to_their_archetype() {
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(|| {
            let data = load_card_data();
            let decks = vec![
                D1.iter().map(|s| s.to_string()).collect(),
                D2.iter().map(|s| s.to_string()).collect(),
                D1.iter().map(|s| s.to_string()).collect(),
            ];
            let names = vec![
                "A:sha256:1:slot1".to_string(),
                "B:sha256:2:slot1".to_string(),
                "C:sha256:3:slot1".to_string(),
            ];
            let root = std::env::temp_dir()
                .join(format!("generalist-spec-decks-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let mut config = SelfPlayConfig {
                games: 12,
                seed: 53,
                decision_cap: 12,
                shard_rows: 100000,
                evaluation_batch_size: 2,
                ..Default::default()
            };
            config.search.worlds = 2;
            config.search.search.simulations = 4;

            let mut m = manifest(0.0);
            m.opponents[0].id = "spec_b".into();
            m.opponents[0].weight = 3.0;
            m.opponents[0].decks = Some(vec!["B".into()]);
            let mut gen_opp = m.opponents[0].clone();
            gen_opp.id = "gen_all".into();
            gen_opp.weight = 1.0;
            gen_opp.sha256 = "b".repeat(64);
            gen_opp.decks = None;
            m.opponents.push(gen_opp);

            let mut pool = HistoricalOpponents {
                manifest: m,
                evaluators: vec![Box::new(UniformEvaluator), Box::new(UniformEvaluator)],
                policies: Vec::new(),
                profiles: Vec::new(),
            };
            run_self_play_with_opponents(
                &data,
                &decks,
                &names,
                &mut UniformEvaluator,
                &config,
                &root,
                "uniform",
                Some(&mut pool),
            )
            .unwrap();
            let r = receipt(&root);
            let games = r["opponent_games"].as_array().unwrap();
            let pairs = r["game_decks"].as_array().unwrap();
            assert_eq!(games.len(), 12);
            let mut saw_spec_b = 0usize;
            let mut saw_gen_all = 0usize;
            let mut learner_decks_vs_spec = std::collections::HashSet::new();
            for (g, pair) in games.iter().zip(pairs) {
                let learner = g["learner_seat"].as_u64().expect("learner seat") as usize;
                let opp_id = g["opponent_id"].as_str().unwrap();
                if opp_id == "spec_b" {
                    saw_spec_b += 1;
                    assert_eq!(
                        pair[1 - learner],
                        1,
                        "specialist opponent spec_b must only pilot archetype B (deck 1)"
                    );
                    learner_decks_vs_spec.insert(pair[learner].as_u64().unwrap());
                } else if opp_id == "gen_all" {
                    saw_gen_all += 1;
                }
                assert_eq!(g["training_rows_by_seat"][1 - learner], 0);
            }
            assert!(saw_spec_b >= 4, "expected multiple pairs against spec_b, got {saw_spec_b}");
            assert!(saw_gen_all >= 2, "expected at least one pair against gen_all, got {saw_gen_all}");
            assert!(
                learner_decks_vs_spec.len() >= 2,
                "expected generalist learner to pilot multiple decks vs spec_b, got {:?}",
                learner_decks_vs_spec
            );
            let _ = std::fs::remove_dir_all(&root);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn specialist_learner_always_pilots_its_archetype_and_only_its_rows_train() {
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(|| {
            let data = load_card_data();
            let decks = vec![
                D1.iter().map(|s| s.to_string()).collect(),
                D2.iter().map(|s| s.to_string()).collect(),
            ];
            let names = vec!["A:sha256:1:slot1".to_string(), "B:sha256:2:slot1".to_string()];
            let root =
                std::env::temp_dir().join(format!("specialist-decks-{}", std::process::id()));
            let mut config = SelfPlayConfig {
                games: 6,
                seed: 47,
                decision_cap: 30,
                shard_rows: 100000,
                evaluation_batch_size: 2,
                ..Default::default()
            };
            config.search.worlds = 2;
            config.search.search.simulations = 4;
            let mut manifest = manifest(0.5);
            manifest.learner_decks = Some(vec!["A".into()]);
            let mut pool = HistoricalOpponents {
                manifest,
                evaluators: vec![Box::new(UniformEvaluator)],
                policies: Vec::new(),
                profiles: Vec::new(),
            };
            run_self_play_with_opponents(
                &data, &decks, &names, &mut UniformEvaluator, &config, &root, "uniform",
                Some(&mut pool),
            )
            .unwrap();
            let r = receipt(&root);
            let games = r["opponent_games"].as_array().unwrap();
            let pairs = r["game_decks"].as_array().unwrap();
            assert_eq!(games.len(), 6);
            let mut kinds = std::collections::HashSet::new();
            for (g, pair) in games.iter().zip(pairs) {
                let learner = g["learner_seat"].as_u64().expect("learner seat in every game") as usize;
                assert_eq!(pair[learner], 0, "learner pilots archetype A");
                assert_eq!(pair[1 - learner], 1, "no mirrors");
                assert_eq!(g["training_rows_by_seat"][1 - learner], 0);
                kinds.insert(g["opponent_id"].as_str().unwrap().to_string());
            }
            assert!(kinds.contains("current") || kinds.contains("old"));
        })
        .unwrap()
        .join()
        .unwrap();
}

struct MockLstmOpponent {
    resets: Arc<AtomicUsize>,
    calls: Arc<AtomicUsize>,
    step_in_game: usize,
}

impl digimon_engine::inference::OnnxPolicy for MockLstmOpponent {
    fn predict(
        &mut self,
        _obs: &[f32],
        mask: &[f32],
    ) -> Result<usize, digimon_engine::inference::InferenceError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let legal: Vec<usize> = mask
            .iter()
            .enumerate()
            .filter(|(_, &m)| m > 0.5)
            .map(|(i, _)| i)
            .collect();
        assert!(
            legal.len() > 1,
            "forced 1-action steps must not advance recurrent Seat-B state"
        );
        let pick = legal[self.step_in_game % legal.len()];
        self.step_in_game += 1;
        Ok(pick)
    }

    fn reset(&mut self) {
        self.resets.fetch_add(1, Ordering::Relaxed);
        self.step_in_game = 0;
    }
}

#[test]
fn policy_lstm_opponent_resets_per_game_and_emits_only_learner_rows() {
    use digimon_engine::selfplay::opponents::OpponentMode;
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(|| {
            let data = load_card_data();
            let decks = vec![
                D1.iter().map(|s| s.to_string()).collect(),
                D2.iter().map(|s| s.to_string()).collect(),
            ];
            let root =
                std::env::temp_dir().join(format!("policy-lstm-opponents-{}", std::process::id()));
            let mut config = SelfPlayConfig {
                games: 4,
                seed: 73,
                decision_cap: 40,
                shard_rows: 100000,
                evaluation_batch_size: 2,
                ..Default::default()
            };
            config.search.worlds = 2;
            config.search.search.simulations = 4;
            config.search.search.macro_substeps = 8;

            let mut m = manifest(0.0);
            m.opponents[0].mode = OpponentMode::PolicyLstm;

            // Missing OnnxPolicy runner must fail closed.
            let bad = HistoricalOpponents {
                manifest: m.clone(),
                evaluators: vec![Box::new(UniformEvaluator)],
                policies: Vec::new(),
                profiles: Vec::new(),
            };
            assert!(bad.validate().is_err());

            let resets = Arc::new(AtomicUsize::new(0));
            let lstm_calls = Arc::new(AtomicUsize::new(0));
            let unused_eval_calls = Arc::new(AtomicUsize::new(0));
            let mut pool = HistoricalOpponents {
                manifest: m,
                evaluators: vec![Box::new(CountingUniform(unused_eval_calls.clone()))],
                policies: vec![Some(Box::new(MockLstmOpponent {
                    resets: resets.clone(),
                    calls: lstm_calls.clone(),
                    step_in_game: 99,
                }))],
                profiles: Vec::new(),
            };
            pool.validate().unwrap();
            run_self_play_with_opponents(
                &data,
                &decks,
                &[],
                &mut UniformEvaluator,
                &config,
                &root,
                "uniform",
                Some(&mut pool),
            )
            .unwrap();
            assert_eq!(resets.load(Ordering::Relaxed), 4, "reset once per game");
            assert!(lstm_calls.load(Ordering::Relaxed) > 0, "lstm stepped Seat B");
            assert_eq!(
                unused_eval_calls.load(Ordering::Relaxed),
                0,
                "Seat-B policy_lstm must not invoke search evaluator"
            );
            let r = receipt(&root);
            assert_eq!(r["search"]["macro_substeps"], 8);
            let games = r["opponent_games"].as_array().unwrap();
            assert_eq!(games.len(), 4);
            for g in games {
                let learner = g["learner_seat"].as_u64().unwrap() as usize;
                assert_eq!(g["training_rows_by_seat"][1 - learner], 0);
                assert_eq!(g["searched_decisions_by_seat"][1 - learner], 0);
                assert!(g["training_rows_by_seat"][learner].as_u64().unwrap() > 0);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

struct CheckingProfilePolicy {
    expected_obs_len: usize,
    calls: Arc<AtomicUsize>,
}

impl digimon_engine::inference::OnnxPolicy for CheckingProfilePolicy {
    fn predict(
        &mut self,
        obs: &[f32],
        mask: &[f32],
    ) -> Result<usize, digimon_engine::inference::InferenceError> {
        assert_eq!(
            obs.len(),
            self.expected_obs_len,
            "cross-profile opponent received wrong obs width"
        );
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(mask
            .iter()
            .enumerate()
            .find(|(_, &m)| m > 0.5)
            .map(|(i, _)| i)
            .unwrap_or(62))
    }

    fn reset(&mut self) {}
}

#[test]
fn cross_profile_v3_learner_vs_frozen_v2_opponent_and_v3_shard_sidecars() {
    use digimon_engine::observation::ObservationProfileId;
    use digimon_engine::selfplay::opponents::OpponentMode;
    use digimon_engine::tensor_profiles::standard::{v2_lite, v3};

    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(|| {
            let data = load_card_data();
            let decks = vec![
                D1.iter().map(|s| s.to_string()).collect(),
                D2.iter().map(|s| s.to_string()).collect(),
            ];
            let names = vec!["Alpha:sha256:001".to_string(), "Beta:sha256:002".to_string()];
            let root =
                std::env::temp_dir().join(format!("cross-profile-v3-v2-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let mut config = SelfPlayConfig {
                games: 2,
                seed: 101,
                decision_cap: 30,
                shard_rows: 100000,
                evaluation_batch_size: 2,
                ..Default::default()
            };
            config.search.worlds = 2;
            config.search.search.simulations = 4;
            config.search.search.observation_profile = ObservationProfileId::StandardV3;

            let mut m = manifest(0.0);
            m.opponents[0].mode = OpponentMode::PolicyLstm;
            m.opponents[0].observation_profile = Some("standard_lite_v2".into());

            let opp_calls = Arc::new(AtomicUsize::new(0));
            let mut pool = HistoricalOpponents {
                manifest: m,
                evaluators: vec![Box::new(UniformEvaluator)],
                policies: vec![Some(Box::new(CheckingProfilePolicy {
                    expected_obs_len: v2_lite::TENSOR_SIZE,
                    calls: opp_calls.clone(),
                }))],
                profiles: vec![ObservationProfileId::StandardLiteV2],
            };
            pool.validate().unwrap();
            let stats = run_self_play_with_opponents(
                &data,
                &decks,
                &names,
                &mut UniformEvaluator,
                &config,
                &root,
                "uniform",
                Some(&mut pool),
            )
            .unwrap();
            assert!(opp_calls.load(Ordering::Relaxed) > 0, "v2 opponent acted");
            assert!(stats.rows > 0, "v3 learner emitted training rows");

            let r = receipt(&root);
            assert_eq!(r["obs_dim"], v3::TENSOR_SIZE);
            assert_eq!(r["observation_profile"], "standard_v3");
            let shard0 = root.join("shard-000");
            for sidecar in [
                "root_q.npy",
                "sec_margin.npy",
                "turns_remaining.npy",
                "opp_archetype_id.npy",
            ] {
                assert!(
                    shard0.join(sidecar).exists(),
                    "missing v3 sidecar {sidecar}"
                );
            }
            let _ = std::fs::remove_dir_all(&root);
        })
        .unwrap()
        .join()
        .unwrap();
}
