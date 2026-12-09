//! BT23-070 Belphemon (X Antibody) — Digimon, Lv.6, Purple, DP 14000, Cost 14.
//! Traits: Demon Lord, X Antibody, Seven Great Demon Lords.
//! <Rush>, <Piercing>
//! [When Digivolving] Delete all opponent's highest-level Digimon. Then, if [Belphemon] in sources,
//!   this Digimon attacks without suspending.
//! [End of Attack] May digivolve into [Belphemon: Sleep Mode] in trash, ignoring requirements and free.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Keyword, PlaySource};

const ID: &str = "BT23-070";

fn digimon(id: &str, name: &str, lv: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.level = Some(lv);
    c.dp = Some(dp);
    c.play_cost = 10;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT23-070 loads")
        .add_card(digimon("BELPHE-RAGE", "Belphemon: Rage Mode", 6, 13000, &["Demon Lord"]))
        .add_card(digimon("BELPHE-SLEEP", "Belphemon: Sleep Mode", 6, 12000, &["Demon Lord"]))
        .add_card(digimon("PLAIN-LV5", "PlainLv5", 5, 7000, &[]))
        .add_card(digimon("OPP-LV4", "OppLv4", 4, 4000, &[]))
        .add_card(digimon("OPP-LV6A", "OppLv6A", 6, 11000, &[]))
        .add_card(digimon("OPP-LV6B", "OppLv6B", 6, 12000, &[]))
        .add_card(digimon("FILL", "Filler", 3, 2000, &[]))
}

#[test]
fn bt23_070_when_digivolving_from_belphemon_deletes_all_highest_lv_and_attacks_unsuspended_then_end_of_attack_evolves() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .security(1, &["FILL"; 3])
        .memory(10)
        .start();

    let base = r.place_on_field(0, "BELPHE-RAGE", Some(0));
    r.place_on_field(1, "OPP-LV4", Some(0));
    r.place_on_field(1, "OPP-LV6A", Some(0));
    r.place_on_field(1, "OPP-LV6B", Some(0));
    r.inject_trash(0, "BELPHE-SLEEP");

    // Digivolve via alt path (Lv.6 Belphemon w/o X Antibody: cost 2).
    let mem_before = r.memory();
    assert!(r.game.digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    assert_eq!(r.memory(), mem_before - 2);
    assert!(r.game.has_keyword(base, Keyword::Rush));
    assert!(r.game.has_keyword(base, Keyword::Piercing));

    // Both Lv.6 opponent Digimon were deleted; Lv.4 survived.
    let opp_ids: Vec<&str> = r.game.players[1]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data))
        .collect();
    assert_eq!(opp_ids, vec!["OPP-LV4"]);

    // Forced attack without suspending is pending; auto-resolve attacks security and triggers End of Attack.
    assert!(r.pending_selection().is_some(), "forced attack without suspending should prompt");
    let _ = r.auto_resolve();

    // End of Attack evolved into Belphemon: Sleep Mode from trash for free, remaining unsuspended.
    assert!(!r.game.players[0].battle_area[base.index as usize].is_suspended);
    assert_eq!(
        r.game.players[0].battle_area[base.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "BELPHE-SLEEP"
    );
}

#[test]
fn bt23_070_when_digivolving_without_belphemon_source_does_not_force_attack() {
    let mut r = builder()
        .hand(0, &[ID])
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .security(1, &["FILL"; 3])
        .memory(10)
        .start();

    let base = r.place_on_field(0, "PLAIN-LV5", Some(0));
    r.place_on_field(1, "OPP-LV6A", Some(0));

    assert!(r.game.digivolve_from_hand(0, 0, base.index as usize, PlaySource::ByHand));
    assert_eq!(r.battle_area_size(1), 0, "still deletes highest level");
    assert!(r.pending_selection().is_none(), "no Belphemon source => no forced attack");
}
