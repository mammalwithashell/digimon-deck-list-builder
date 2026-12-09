use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT19-020";

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Blue];
    c.play_cost = 3;
    c
}

fn digimon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(7000);
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-020 YAML loads")
        .add_card(tamer("KIRIHA", "Kiriha Aonuma"))
        .add_card(tamer("OTHER-TAMER", "Taiki Kudo"))
        .add_card(digimon("TOP-LV5", "MetalGreymon", 5))
        .deck(0, &["TOP-LV5"; 6])
        .deck(1, &["TOP-LV5"; 6])
        .memory(5)
}

fn choose_tamer(runner: &mut DebugRunner, handle: PermanentHandle) {
    let v = runner.pending_selection_view().expect("tamer selection");
    let action = encode_attack(0, handle.index as u16);
    assert!(v.valid_action_ids.contains(&action));
    runner.execute_action(0, action).expect("pick save tamer");
}

#[test]
fn bt19_020_has_rush_and_inherited_reboot() {
    let mut r = builder().start();
    r.skip_mulligan();
    let greymon = r.place_on_field(0, CARD_ID, Some(0));
    assert!(r.game.has_keyword(greymon, Keyword::Rush));

    let carrier = r.place_stack(0, &[CARD_ID, "TOP-LV5"]);
    assert!(r.game.has_keyword(carrier, Keyword::Reboot));
}

#[test]
fn bt19_020_on_deletion_plays_kiriha_then_saves_under_him() {
    let mut r = builder().hand(0, &["KIRIHA", "OTHER-TAMER"]).start();
    r.skip_mulligan();
    let greymon = r.place_on_field(0, CARD_ID, Some(0));

    r.game
        .delete_permanent_with_cause(greymon, ReplacementCause::OpponentEffect);

    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["KIRIHA".to_string()]);
    r.choose_prompt_card("KIRIHA", None)
        .expect("play Kiriha free");

    let kiriha_idx = r.game.players[0]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == "KIRIHA")
        .expect("Kiriha should now be on field");
    let kiriha = PermanentHandle {
        player: 0,
        index: kiriha_idx as u8,
    };
    choose_tamer(&mut r, kiriha);
    r.auto_resolve().expect("finish save");

    let stack = &r.game.players[0].battle_area[kiriha_idx].card_sources;
    assert_eq!(stack.len(), 2);
    assert_eq!(stack[0].card_id(&r.game.card_data), CARD_ID);
}

#[test]
fn bt19_020_on_deletion_with_two_tamers_skips_play_but_still_saves() {
    let mut r = builder().hand(0, &["KIRIHA"]).start();
    r.skip_mulligan();
    let t1 = r.place_on_field(0, "OTHER-TAMER", Some(0));
    let _t2 = r.place_on_field(0, "OTHER-TAMER", Some(0));
    let greymon = r.place_on_field(0, CARD_ID, Some(0));

    r.game
        .delete_permanent_with_cause(greymon, ReplacementCause::OpponentEffect);

    // Should go directly to Save tamer selection (Kiriha stays in hand).
    choose_tamer(&mut r, t1);
    r.auto_resolve().expect("finish save");

    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "KIRIHA"));
    assert_eq!(
        r.game.players[0].battle_area[t1.index as usize]
            .card_sources
            .len(),
        2
    );
}
