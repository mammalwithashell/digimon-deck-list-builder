//! BT18-049 Zephyrmon — Digimon, Lv.4, Green/Red, DP 7000, Cost 6, Hybrid.
//! Digivolve: Green/Red Lv.3: 4; Green/Red Tamer: 4; [Zoe Orimoto]: 3; [Kazemon]: 1.
//! <Piercing>
//! [On Play][When Digivolving] 1 of your Digimon gets +3000 DP until end of opp turn.
//! Inherited: <Piercing>.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword};

fn digi(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![CardColor::Green];
    c.dp = Some(dp);
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT18-049")
        .expect("BT18-049 YAML loads")
        .add_card(digi("ALLY", "Terriermon", 3, 2000))
        .add_card(digi("TOP", "JetSilphymon", 5, 7000))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .memory(10)
}

#[test]
fn bt18_049_on_play_buffs_own_digimon_by_3000_dp_until_end_of_opp_turn() {
    let mut r = builder().hand(0, &["BT18-049"]).start();
    r.set_first_player(0);
    let ally = r.place_on_field(0, "ALLY", Some(0));

    r.play(0, 0).expect("play Zephyrmon");
    let view = r.pending_selection_view().expect("choose Digimon for +3000 DP");
    // Choose slot 0 (ALLY).
    r.execute_action(0, view.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.effective_dp(ally), Some(5000), "+3000 DP applied on own turn");
    r.pass_turn();
    assert_eq!(r.effective_dp(ally), Some(5000), "persists through opponent's turn");
    r.pass_turn();
    assert_eq!(r.effective_dp(ally), Some(2000), "expires after opponent's turn");
}

#[test]
fn bt18_049_grants_piercing_both_face_up_and_inherited() {
    let mut r = builder().start();
    let standalone = r.place_on_field(0, "BT18-049", Some(0));
    let inherited = r.place_stack(0, &["BT18-049", "TOP"]);
    assert!(r.game.has_keyword(standalone, Keyword::Piercing));
    assert!(r.game.has_keyword(inherited, Keyword::Piercing));
}
