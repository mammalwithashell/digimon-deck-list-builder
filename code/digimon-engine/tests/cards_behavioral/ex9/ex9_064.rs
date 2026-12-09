//! EX9-064 Megadramon — behavioral tests.
//!
//! Printed:
//!   [Digivolve] Lv.4 w/[Cyborg]/[DM] trait: Cost 3
//!   When this card would be played, by trashing 1 [Cyborg] or [Ver.4] trait
//!     card from your hand, reduce the play cost by 2.
//!   [On Play] [When Digivolving] By placing 1 Digimon card from your trash
//!     face down as this Digimon's bottom digivolution card, delete 2 of your
//!     opponent's play cost 4 or lower Digimon. For each of this Digimon's
//!     face-down digivolution cards, add 1 to this effect's play cost maximum.
//!   Inherited: [End of Attack] [Once Per Turn] By unsuspending this Digimon,
//!     delete 1 of your Digimon with the lowest level.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

fn mon(
    id: &str,
    name: &str,
    level: u8,
    color: CardColor,
    cost: u16,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex9_064_on_play_deletes_2_scaling_by_face_down_sources_and_inherited_eoa_unsuspend_delete() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX9-064")
        .expect("EX9-064 loads")
        .add_card(mon("TRASH-MON", "TrashMon", 3, CardColor::Purple, 3, 2000, &[]))
        .add_card(mon("OPP-C5-A", "Opp5A", 4, CardColor::Blue, 5, 5000, &[]))
        .add_card(mon("OPP-C5-B", "Opp5B", 4, CardColor::Blue, 5, 5000, &[]))
        .add_card(mon("OPP-C7", "Opp7", 5, CardColor::Blue, 7, 7000, &[]))
        .add_card(mon("HOST-6", "Host6", 6, CardColor::Purple, 12, 12000, &[]))
        .add_card(mon("ALLY-3", "Ally3", 3, CardColor::Purple, 3, 2000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let mega = r.place_on_field(0, "EX9-064", Some(0));
    r.inject_trash(0, "TRASH-MON");
    r.place_on_field(1, "OPP-C5-A", Some(0));
    r.place_on_field(1, "OPP-C5-B", Some(0));
    r.place_on_field(1, "OPP-C7", Some(0));

    // Fire [On Play]: placing 1 Digimon face down -> play cost max = 4 + 1 = 5.
    // Both cost-5 opponent Digimon must be selectable and deleted; cost-7 survives!
    r.fire_on_play(0, mega.index as usize);
    let trash_sel = r.pending_selection_view().expect("trash pick");
    let pick_trash = *trash_sel.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick_trash).unwrap();

    let s1 = r.pending_selection_view().expect("pick 1 of 2 opp Digimon cost <= 5");
    let non_pass_1: Vec<u16> = s1.valid_action_ids.iter().copied().filter(|&a| a != PASS).collect();
    assert_eq!(non_pass_1.len(), 2, "only the two cost-5 Digimon qualify");
    r.execute_action(0, non_pass_1[0]).unwrap();
    let s2 = r.pending_selection_view().expect("pick 2 of 2 opp Digimon cost <= 5");
    let pick2 = *s2.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r.execute_action(0, pick2).unwrap();
    if r.pending_selection_view().is_some() {
        r.execute_action(0, PASS).unwrap();
    }

    assert_eq!(
        r.battle_area_size(1),
        1,
        "only the cost-7 Digimon should remain on opponent's field"
    );

    // Inherited [End of Attack][OPT]: unsuspend this Digimon -> delete 1 own lowest-level Digimon.
    let host = r.place_stack(0, &["EX9-064", "HOST-6"]);
    let _ally3 = r.place_on_field(0, "ALLY-3", Some(0));
    r.game.players[0].battle_area[host.index as usize].is_suspended = true;

    r.game.enqueue_triggered(
        EffectTiming::EndOfAttack,
        TriggerSource::Permanent(host),
    );
    r.game.drain_effect_queue();

    // Accept the optional [End of Attack] clause.
    r.accept_optional_trigger().expect("accept inherited [End of Attack]");
    let del_sel = r
        .pending_selection_view()
        .expect("must prompt to delete own lowest-level Digimon");
    assert_eq!(del_sel.valid_action_ids.len(), 1, "only Lv.3 ALLY-3 has lowest level");
    r.execute_action(0, del_sel.valid_action_ids[0]).unwrap();

    assert!(
        !r.game.players[0].battle_area[host.index as usize].is_suspended,
        "host must be unsuspended"
    );
    assert!(
        !r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "ALLY-3"),
        "lowest-level ally must be deleted"
    );
}
