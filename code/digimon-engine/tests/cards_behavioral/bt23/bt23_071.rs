//! BT23-071 Dullahamon — Digimon, Lv.7, Purple, DP 14000, Cost 14.
//! Traits: Ghost, LIBERATOR.
//! Alt digivolve: While you have [Violet Inboots], [Phantomon]: Cost 6.
//! <Piercing>, <Security A. +1>, <Execute>
//! [When Digivolving] Delete 1 opponent highest-level Digimon. If didn't delete, +5000 DP for the turn.
//! [On Deletion] May free-play 1 Lv.6 or lower [Ghost] Digimon from trash.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword, PlaySource};

const ID: &str = "BT23-071";

fn digimon(id: &str, name: &str, lv: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(lv);
    c.dp = Some(1000 * lv as i32);
    c.play_cost = lv as u16;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Purple];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-071 loads")
        .add_card(tamer("VIOLET", "Violet Inboots"))
        .add_card(digimon("PHANTOM", "Phantomon", 5, &["Ghost", "LIBERATOR"]))
        .add_card(digimon("GHOST-LV6", "Necromon", 6, &["Ghost", "LIBERATOR"]))
        .add_card(digimon("OPP-LV4", "OppLv4", 4, &[]))
        .add_card(digimon("OPP-LV6", "OppLv6", 6, &[]))
        .add_card(digimon("FILL", "Filler", 3, &[]))
}

#[test]
fn bt23_071_alt_digivolve_from_phantomon_with_violet_deletes_highest_level_no_dp_buff() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();

    r.place_on_field(0, "VIOLET", Some(0));
    let ph = r.place_on_field(0, "PHANTOM", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV6", Some(0));

    let mem_before = r.memory();
    assert!(r.game.digivolve_from_hand(0, 0, ph.index as usize, PlaySource::ByHand));
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), mem_before - 6, "alt digivolve cost 6");
    assert!(r.game.has_keyword(ph, Keyword::Piercing));
    assert!(r.game.has_keyword(ph, Keyword::Execute));

    // Only OPP-LV6 (highest level) deleted; OPP-LV4 remains; no +5000 DP since it deleted.
    let opp_ids: Vec<&str> = r.game.players[1]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert_eq!(opp_ids, vec!["OPP-LV4"]);
    assert_eq!(r.effective_dp(ph), Some(14000));
}

#[test]
fn bt23_071_when_digivolving_no_opponent_digimon_gains_5000_dp_and_on_deletion_plays_ghost_lv6() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .memory(10)
        .start();

    let base = r.place_on_field(0, "GHOST-LV6", Some(0));
    assert!(r.game.digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    let _ = r.auto_resolve();

    // Did not delete -> +5000 DP (14000 + 5000 = 19000) for the turn.
    assert_eq!(r.effective_dp(base), Some(19000));

    // On Deletion plays Lv.6 or lower Ghost from trash (GHOST-LV6 is now in trash from deletion).
    r.game.delete_permanent_with_effects(base);
    r.game.drain_effect_queue();
    r.choose_prompt_card("GHOST-LV6", None).expect("play GHOST-LV6");
    let _ = r.auto_resolve();
    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0].top_card().card_id(&r.game.card_data),
        "GHOST-LV6"
    );
}
