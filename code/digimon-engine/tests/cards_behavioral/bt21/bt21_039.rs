//! BT21-039 Gryphonmon — Digimon, Lv.6, Blue/Green, Cost 12, DP 12000.
//! Traits: Mythical Beast, WG, Avian ((Rule) Trait: Has [Avian] Type.).
//!
//! [Digivolve] Lv.5 w/[WG] trait: Cost 3
//! [DNA Digivolve] Blue/yellow Lv.5 + green/red Lv.5: Cost 0
//! <Alliance>
//! [When Digivolving] You may play 1 level 4 or lower Digimon card with the
//! [WG] trait from your hand without paying the cost.
//! [When Attacking] [Once Per Turn] 1 of your other Digimon may digivolve into
//! a Digimon card with the [WG] trait in the hand without paying the cost.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::{encode_digivolve, DNA_DIGIVOLVE_START};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::selection::SelectionKind;

fn make_lv5(id: &str, color: CardColor, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![color];
    c.level = Some(5);
    c.dp = Some(7000);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn make_wg_lv4_evo(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Blue];
    c.level = Some(4);
    c.dp = Some(5000);
    c.play_cost = 5;
    c.traits = vec!["WG".to_string()];
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Blue as u8,
        level: 3,
        memory_cost: 2,
    }];
    c
}

fn make_blue_lv3(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.colors = vec![CardColor::Blue];
    c.level = Some(3);
    c.dp = Some(2000);
    c
}

fn make_non_digimon_sec(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c
}

#[test]
fn bt21_039_dna_digivolves_from_yellow_lv5_and_red_lv5_for_cost_0() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-039")
        .expect("BT21-039 registered")
        .add_card(make_lv5("YELLOW-LV5", CardColor::Yellow, &[]))
        .add_card(make_lv5("RED-LV5", CardColor::Red, &[]))
        .add_card(make_blue_lv3("FILLER"))
        .hand(0, &["BT21-039"])
        .deck(0, &["FILLER", "FILLER"])
        .memory(3)
        .start();

    r.place_on_field(0, "YELLOW-LV5", Some(0));
    r.place_on_field(0, "RED-LV5", Some(0));

    let dna_act = DNA_DIGIVOLVE_START;
    assert_eq!(
        build_action_mask(&r.game, 0)[dna_act as usize],
        1.0,
        "DNA digivolve legal from Yellow Lv.5 + Red Lv.5"
    );

    r.game.decode_action(dna_act, 0);
    // Select first material (blue/yellow Lv.5) then second material (green/red Lv.5).
    let m1 = r.pending_selection_view().expect("first DNA material");
    r.execute_action(0, m1.valid_action_ids[0]).unwrap();
    let m2 = r.pending_selection_view().expect("second DNA material");
    r.execute_action(0, m2.valid_action_ids[0]).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 3, "DNA digivolve costs 0");
    assert_eq!(r.battle_area_size(0), 1);
    let gryph = r.perm_handle(0, 0);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "BT21-039"
    );
    assert!(r.game.has_keyword(gryph, Keyword::Alliance));
}

#[test]
fn bt21_039_when_digivolving_plays_lv4_or_lower_wg_from_hand_free() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-039")
        .expect("BT21-039 registered")
        .add_card(make_lv5("RED-WG-LV5", CardColor::Red, &["WG"]))
        .add_card(make_wg_lv4_evo("WG-LV4"))
        .add_card(make_lv5("WG-LV5-HAND", CardColor::Blue, &["WG"]))
        .hand(0, &["BT21-039", "WG-LV4", "WG-LV5-HAND"])
        .deck(0, &["WG-LV5-HAND", "WG-LV5-HAND"])
        .memory(5)
        .start();

    let base = r.place_on_field(0, "RED-WG-LV5", Some(0));
    r.game.decode_action(encode_digivolve(0, base.index as u16), 0);

    // Only WG-LV4 (Lv.4 or lower + WG) is offered; WG-LV5-HAND is excluded.
    r.assert_prompt(SelectionKind::Hand, true, 0);
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(offered, vec!["WG-LV4".to_string()]);

    r.choose_prompt_card("WG-LV4", None).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 2, "paid 3 for alt digivolve, 0 for played WG-LV4");
    assert_eq!(r.battle_area_size(0), 2);
}

#[test]
fn bt21_039_when_attacking_opt_digivolves_other_digimon_into_wg_free() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-039")
        .expect("BT21-039 registered")
        .add_card(make_blue_lv3("OTHER-LV3"))
        .add_card(make_wg_lv4_evo("WG-LV4"))
        .add_card(make_non_digimon_sec("SEC"))
        .hand(0, &["WG-LV4"])
        .security(1, &["SEC", "SEC"])
        .deck(0, &["OTHER-LV3", "OTHER-LV3"])
        .memory(5)
        .start();

    let gryph = r.place_on_field(0, "BT21-039", Some(0));
    let ally = r.place_on_field(0, "OTHER-LV3", Some(0));

    r.attack_player(gryph, 1, false);
    // Gryphonmon has <Alliance> AND [When Attacking]; decline Alliance or handle trigger order if prompted.
    while let Some(view) = r.pending_selection_view() {
        if view.kind == SelectionKind::OwnField {
            let offered: Vec<String> = r
                .prompt_card_candidates()
                .into_iter()
                .map(|(_, id)| id)
                .collect();
            if offered.contains(&"OTHER-LV3".to_string())
                && view.prompt.to_lowercase().contains("digivolve")
            {
                r.choose_prompt_card("OTHER-LV3", None).unwrap();
                continue;
            }
            // Decline Alliance so OTHER-LV3 stays available / we test WA directly.
            r.decline_prompt().unwrap();
        } else if view.kind == SelectionKind::Hand {
            r.choose_prompt_card("WG-LV4", None).unwrap();
        } else {
            // Trigger order or other prompt: pick first valid option.
            r.execute_action(0, view.valid_action_ids[0]).unwrap();
        }
    }

    assert_eq!(
        r.game.players[0].battle_area[ally.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "WG-LV4",
        "OTHER-LV3 digivolved into WG-LV4 without paying the cost"
    );
    assert_eq!(r.memory(), 5, "digivolve was free");
}
