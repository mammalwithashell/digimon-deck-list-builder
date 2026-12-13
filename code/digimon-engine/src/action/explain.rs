use serde::{Deserialize, Serialize};

use crate::action::main_effect_select;
use crate::action::space::{
    decode_attack, decode_breeding_source_select, decode_digivolve, decode_field_effect,
    decode_source_select, ACTION_SPACE_SIZE, ATTACK_END, ATTACK_START, BREEDING_SOURCE_SELECT_END,
    BREEDING_SOURCE_SELECT_START, BREEDING_TARGET, DIGIVOLVE_END, DIGIVOLVE_START,
    DNA_DIGIVOLVE_END, DNA_DIGIVOLVE_START, FIELD_EFFECT_END, FIELD_EFFECT_SLOT_FOR_LINK,
    FIELD_EFFECT_SLOT_FOR_MAIN, FIELD_EFFECT_START, HAND_EFFECT_END, HAND_EFFECT_START, HATCH,
    MOVE_FROM_BREEDING, PASS, PLAY_HAND_END, PLAY_HAND_START, SECURITY_TARGET, SOURCE_SELECT_END,
    SOURCE_SELECT_START, TRASH_EFFECT_END, TRASH_EFFECT_START,
};
use crate::card_source::CardSource;
use crate::enums::{GamePhase, PlayerId};
use crate::game::Game;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Play,
    HandEffect,
    Hatch,
    Move,
    Pass,
    DnaDigivolve,
    Attack,
    Digivolve,
    FieldEffect,
    TrashEffect,
    SourceSelect,
    Selection,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionZone {
    Hand,
    Battle,
    Breeding,
    Security,
    Trash,
    Source,
    Revealed,
    EffectChoice,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionExplanation {
    pub action_id: u16,
    pub player_id: PlayerId,
    pub phase: String,
    pub kind: ActionKind,
    pub label: String,
    pub source_zone: Option<ActionZone>,
    pub source_index: Option<u16>,
    pub target_zone: Option<ActionZone>,
    pub target_index: Option<u16>,
    pub card_id: Option<String>,
    pub card_name: Option<String>,
    /// For `[Main]`-activated effects (field, hand, trash, breeding
    /// `<Training>`), the name of the *matched* effect (e.g. `"Digiburst"`),
    /// resolved by mirroring the mask builder's first-match-wins selection via
    /// [`crate::action::main_effect_select`]. `None` for non-effect actions or
    /// when the matched effect carries no printed name.
    pub effect_name: Option<String>,
}

pub fn explain_action(game: &Game, player_id: PlayerId, action_id: u16) -> ActionExplanation {
    if action_id as usize >= ACTION_SPACE_SIZE {
        return base(
            game,
            player_id,
            action_id,
            ActionKind::Unknown,
            format!("Unknown action {action_id}"),
        );
    }

    match game.current_phase {
        GamePhase::Mulligan => explain_mulligan(game, player_id, action_id),
        GamePhase::Breeding => explain_breeding(game, player_id, action_id),
        GamePhase::Main => explain_main(game, player_id, action_id),
        GamePhase::EndOfTurnAction => explain_end_of_turn(game, player_id, action_id),
        GamePhase::SelectTarget
        | GamePhase::SelectMaterial
        | GamePhase::SelectTrash
        | GamePhase::SelectSource
        | GamePhase::SelectHand
        | GamePhase::SelectReveal
        | GamePhase::SelectSecurity
        | GamePhase::EffectChoice
        | GamePhase::BlockTiming
        | GamePhase::CounterTiming
        | GamePhase::AllianceTiming
        | GamePhase::SelectUnion
        | GamePhase::SelectPermutation
        | GamePhase::SelectBudgeted
        | GamePhase::SelectBreedingPermanent
        | GamePhase::SelectPlayOrder => explain_selection(game, player_id, action_id),
        GamePhase::Unsuspend | GamePhase::Draw | GamePhase::EndTurn | GamePhase::GameOver => base(
            game,
            player_id,
            action_id,
            ActionKind::Unknown,
            format!("No action in {:?}", game.current_phase),
        ),
    }
}

fn base(
    game: &Game,
    player_id: PlayerId,
    action_id: u16,
    kind: ActionKind,
    label: String,
) -> ActionExplanation {
    ActionExplanation {
        action_id,
        player_id,
        phase: format!("{:?}", game.current_phase),
        kind,
        label,
        source_zone: None,
        source_index: None,
        target_zone: None,
        target_index: None,
        card_id: None,
        card_name: None,
        effect_name: None,
    }
}

/// Fold a resolved `[Main]` effect name into an explanation: stamps
/// `effect_name` and rewrites the label to `"Activate {card}: {effect}"` when a
/// name is present (the spec requires the label to include the effect name).
/// When `name` is `None` the explanation is returned unchanged, preserving the
/// zone-based fallback label.
fn finalize_main_effect(mut e: ActionExplanation, name: Option<String>) -> ActionExplanation {
    if let Some(eff) = name {
        e.label = match &e.card_name {
            Some(card) => format!("Activate {card}: {eff}"),
            None => format!("Activate {eff}"),
        };
        e.effect_name = Some(eff);
    }
    e
}

/// Resolve the matched effect name for a `FIELD_EFFECT` action, but only for the
/// `[Main]` sub-slot (`FIELD_EFFECT_SLOT_FOR_MAIN`). Other sub-slots (DigiLink,
/// Overclock) and delayed-Option activations are not card-`[Main]` effects, so
/// they return `None` and fall back to the source-card label.
fn resolve_field_main_name(
    game: &Game,
    player_id: PlayerId,
    perm: u16,
    effect: u16,
) -> Option<String> {
    if effect != FIELD_EFFECT_SLOT_FOR_MAIN {
        return None;
    }
    if perm == BREEDING_TARGET {
        main_effect_select::breeding_training_match(game, player_id).and_then(|m| m.name_opt())
    } else {
        main_effect_select::field_main_match(game, player_id, perm as usize)
            .and_then(|m| m.name_opt())
    }
}

fn apply_card_context(
    mut explanation: ActionExplanation,
    game: &Game,
    card: &CardSource,
) -> ActionExplanation {
    explanation.card_id = Some(card.card_id(&game.card_data).to_string());
    explanation.card_name = Some(card.card_name(&game.card_data).to_string());
    explanation
}

fn with_hand_card(
    explanation: ActionExplanation,
    game: &Game,
    player_id: PlayerId,
    hand_idx: usize,
) -> ActionExplanation {
    if let Some(card) = game.player(player_id).hand.get(hand_idx) {
        apply_card_context(explanation, game, card)
    } else {
        explanation
    }
}

fn explain_mulligan(game: &Game, player_id: PlayerId, action_id: u16) -> ActionExplanation {
    match action_id {
        0 => base(
            game,
            player_id,
            action_id,
            ActionKind::Selection,
            "Keep opening hand".to_string(),
        ),
        1 => base(
            game,
            player_id,
            action_id,
            ActionKind::Selection,
            "Mulligan opening hand".to_string(),
        ),
        _ => base(
            game,
            player_id,
            action_id,
            ActionKind::Unknown,
            format!("Unknown mulligan action {action_id}"),
        ),
    }
}

fn explain_breeding(game: &Game, player_id: PlayerId, action_id: u16) -> ActionExplanation {
    match action_id {
        HATCH => base(
            game,
            player_id,
            action_id,
            ActionKind::Hatch,
            "Hatch from egg deck".to_string(),
        ),
        MOVE_FROM_BREEDING => {
            let mut e = base(
                game,
                player_id,
                action_id,
                ActionKind::Move,
                "Move from breeding area".to_string(),
            );
            e.source_zone = Some(ActionZone::Breeding);
            e.target_zone = Some(ActionZone::Battle);
            e
        }
        PASS => base(
            game,
            player_id,
            action_id,
            ActionKind::Pass,
            "Pass / decline".to_string(),
        ),
        _ => base(
            game,
            player_id,
            action_id,
            ActionKind::Unknown,
            format!("Unknown breeding action {action_id}"),
        ),
    }
}

fn explain_main(game: &Game, player_id: PlayerId, action_id: u16) -> ActionExplanation {
    if (PLAY_HAND_START..PLAY_HAND_END).contains(&action_id) {
        let hand_idx = action_id as usize;
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::Play,
            hand_card_label(game, player_id, hand_idx, "Play", "hand card"),
        );
        e.source_zone = Some(ActionZone::Hand);
        e.source_index = Some(hand_idx as u16);
        return with_hand_card(e, game, player_id, hand_idx);
    }

    if (HAND_EFFECT_START..HAND_EFFECT_END).contains(&action_id) {
        let hand_idx = (action_id - HAND_EFFECT_START) as usize;
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::HandEffect,
            hand_card_label(game, player_id, hand_idx, "Activate", "hand effect"),
        );
        e.source_zone = Some(ActionZone::Hand);
        e.source_index = Some(hand_idx as u16);
        let mut e = with_hand_card(e, game, player_id, hand_idx);
        let name = main_effect_select::hand_main_match(game, player_id, hand_idx)
            .and_then(|m| m.name_opt());
        if game.hand_effect_slot_is_link(player_id, hand_idx) {
            // No `[Hand] [Main]` on this slot: the bit is the from-hand
            // DigiLink declaration (decoder order: [Main] first, then link).
            e.label = match &e.card_name {
                Some(card) => format!("Declare <Link> from hand: {card}"),
                None => format!("Declare <Link> from hand slot {hand_idx}"),
            };
            return e;
        }
        return finalize_main_effect(e, name);
    }

    if action_id == PASS {
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::Pass,
            "Pass / decline".to_string(),
        );
        if let Some(sel) = game.pending_selection.as_ref() {
            if sel.kind == crate::selection::SelectionKind::Replacement {
                let eff = sel
                    .prompt
                    .strip_prefix("May accept replacement:")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("replacement");
                e.label = format!("Decline {eff}");
                e.effect_name = Some(eff.to_string());
                if let Some(cd) = game.card_data_for_handle(sel.source_card) {
                    e.card_id = Some(cd.card_id.clone());
                    e.card_name = Some(cd.card_name.clone());
                }
            }
        }
        return e;
    }

    if (DNA_DIGIVOLVE_START..DNA_DIGIVOLVE_END).contains(&action_id) {
        let hand_idx = action_id - DNA_DIGIVOLVE_START;
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::DnaDigivolve,
            hand_card_label(
                game,
                player_id,
                hand_idx as usize,
                "DNA digivolve with",
                "hand card",
            ),
        );
        e.source_zone = Some(ActionZone::Hand);
        e.source_index = Some(hand_idx);
        return with_hand_card(e, game, player_id, hand_idx as usize);
    }

    if (ATTACK_START..ATTACK_END).contains(&action_id) {
        return explain_attack(game, player_id, action_id);
    }

    if (DIGIVOLVE_START..DIGIVOLVE_END).contains(&action_id) {
        return explain_digivolve(game, player_id, action_id);
    }

    if (FIELD_EFFECT_START..FIELD_EFFECT_END).contains(&action_id) {
        let (perm, effect) = decode_field_effect(action_id);
        let e = base(
            game,
            player_id,
            action_id,
            ActionKind::FieldEffect,
            field_effect_label("Activate field effect", perm, effect),
        );
        let e = apply_field_effect_context(e, game, player_id, perm, effect);
        let name = resolve_field_main_name(game, player_id, perm, effect);
        return finalize_main_effect(e, name);
    }

    if (TRASH_EFFECT_START..TRASH_EFFECT_END).contains(&action_id) {
        let trash_idx = action_id - TRASH_EFFECT_START;
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::TrashEffect,
            format!("Activate trash effect {trash_idx}"),
        );
        e.source_zone = Some(ActionZone::Trash);
        e.source_index = Some(trash_idx);
        let e = with_trash_card(e, game, player_id, trash_idx);
        let name = main_effect_select::trash_main_match(game, player_id, trash_idx as usize)
            .and_then(|m| m.name_opt());
        return finalize_main_effect(e, name);
    }

    base(
        game,
        player_id,
        action_id,
        ActionKind::Unknown,
        format!("Unknown action {action_id}"),
    )
}

fn explain_attack(game: &Game, player_id: PlayerId, action_id: u16) -> ActionExplanation {
    let (attacker, target) = decode_attack(action_id);
    let mut e = base(
        game,
        player_id,
        action_id,
        ActionKind::Attack,
        String::new(),
    );
    e.source_zone = Some(ActionZone::Battle);
    e.source_index = Some(attacker);

    if target == SECURITY_TARGET {
        e.target_zone = Some(ActionZone::Security);
        e.label = format!("Slot {attacker} attacks security");
    } else {
        e.target_zone = Some(ActionZone::Battle);
        e.target_index = Some(target);
        e.label = format!("Slot {attacker} attacks opponent slot {target}");
    }

    with_battle_card(e, game, player_id, attacker)
}

fn explain_digivolve(game: &Game, player_id: PlayerId, action_id: u16) -> ActionExplanation {
    let (hand, field) = decode_digivolve(action_id);
    let mut e = base(
        game,
        player_id,
        action_id,
        ActionKind::Digivolve,
        String::new(),
    );
    e.source_zone = Some(ActionZone::Hand);
    e.source_index = Some(hand);

    if field == BREEDING_TARGET {
        e.target_zone = Some(ActionZone::Breeding);
        e.label = format!("Digivolve hand {hand} onto breeding area");
    } else {
        e.target_zone = Some(ActionZone::Battle);
        e.target_index = Some(field);
        e.label = format!("Digivolve hand {hand} onto slot {field}");
    }

    with_hand_card(e, game, player_id, hand as usize)
}

fn explain_end_of_turn(game: &Game, player_id: PlayerId, action_id: u16) -> ActionExplanation {
    if action_id == PASS {
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::Pass,
            "Pass / decline".to_string(),
        );
        if let Some(sel) = game.pending_selection.as_ref() {
            if sel.kind == crate::selection::SelectionKind::Replacement {
                let eff = sel
                    .prompt
                    .strip_prefix("May accept replacement:")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("replacement");
                e.label = format!("Decline {eff}");
                e.effect_name = Some(eff.to_string());
                if let Some(cd) = game.card_data_for_handle(sel.source_card) {
                    e.card_id = Some(cd.card_id.clone());
                    e.card_name = Some(cd.card_name.clone());
                }
            }
        }
        return e;
    }

    if (ATTACK_START..ATTACK_END).contains(&action_id) {
        return explain_attack(game, player_id, action_id);
    }

    if (FIELD_EFFECT_START..FIELD_EFFECT_END).contains(&action_id) {
        let (perm, effect) = decode_field_effect(action_id);
        let e = base(
            game,
            player_id,
            action_id,
            ActionKind::FieldEffect,
            field_effect_label("Resolve end-of-turn effect", perm, effect),
        );
        return apply_field_effect_context(e, game, player_id, perm, effect);
    }

    base(
        game,
        player_id,
        action_id,
        ActionKind::Unknown,
        format!("Unknown end-of-turn action {action_id}"),
    )
}

fn explain_selection(game: &Game, player_id: PlayerId, action_id: u16) -> ActionExplanation {
    if let Some((pending, owner)) = game.pending_selection.as_ref()
        .and_then(|pending| pending.card_choice.as_ref().map(|owner| (pending, owner))) {
        use crate::owned_card_choice::{CardChoiceOperation as Op, CardChoiceZone as Zone};
        if pending.selecting_player != player_id {
            return base(game, player_id, action_id, ActionKind::Unknown, "Waiting for selecting player".into());
        }
        let page = owner.view(game, player_id);
        let Some(row) = page.rows.iter().find(|row| row.action_id == action_id) else {
            return base(game, player_id, action_id, ActionKind::Unknown, "Not a presented card-page action".into());
        };
        let label = match row.operation {
            Op::CommitCard => "Choose card", Op::InspectCard => "Inspect card",
            Op::PreviousPage => "Previous page", Op::NextPage => "Next page",
            Op::Decline if page.inspection_only => "Done inspecting", Op::Decline => "Decline",
            Op::RefreshPage => "Refresh choices", Op::FinishImpossible => "Finish unavailable choice",
        };
        let mut result = base(game, player_id, action_id, ActionKind::Selection, label.into());
        let index = row.position.as_deref().and_then(|s| s.parse::<u16>().ok());
        match row.zone {
            Some(Zone::Security) => { result.target_zone = Some(ActionZone::Security); result.target_index = index; }
            Some(Zone::Hand) => { result.target_zone = Some(ActionZone::Hand); result.target_index = index; }
            Some(Zone::Trash) => { result.target_zone = Some(ActionZone::Trash); result.target_index = index; }
            Some(Zone::BattleTop) => { result.target_zone = Some(ActionZone::Battle); result.target_index = row.carrier_slot.map(u16::from); }
            Some(Zone::BattleSource) | Some(Zone::BreedingSource) => {
                result.kind = ActionKind::SourceSelect;
                result.source_zone = Some(ActionZone::Source); result.source_index = index;
                result.target_zone = Some(if matches!(row.zone, Some(Zone::BreedingSource)) { ActionZone::Breeding } else { ActionZone::Battle });
                result.target_index = row.carrier_slot.map(u16::from);
            }
            None => {}
        }
        if row.identity_visible { result.card_id = row.card_id.clone(); }
        return result;
    }
    if (SOURCE_SELECT_START..SOURCE_SELECT_END).contains(&action_id) {
        let (field, source) = decode_source_select(action_id);
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::SourceSelect,
            format!("Select source {source} on slot {field}"),
        );
        e.source_zone = Some(ActionZone::Source);
        e.source_index = Some(source);
        e.target_zone = Some(ActionZone::Battle);
        e.target_index = Some(field);
        return e;
    }

    // Breeding-carrier source selection (Task S1.3): a source within a
    // breeding-area digivolving stack (King Drasil). Keyed by carrier owner.
    if (BREEDING_SOURCE_SELECT_START..BREEDING_SOURCE_SELECT_END).contains(&action_id) {
        let (carrier_owner, source) = decode_breeding_source_select(action_id);
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::SourceSelect,
            format!("Select source {source} of player {carrier_owner}'s breeding-area Digimon"),
        );
        e.source_zone = Some(ActionZone::Source);
        e.source_index = Some(source);
        e.target_zone = Some(ActionZone::Breeding);
        e.target_index = Some(carrier_owner);
        return e;
    }

    if action_id == PASS {
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::Pass,
            "Pass / decline".to_string(),
        );
        if let Some(sel) = game.pending_selection.as_ref() {
            if sel.kind == crate::selection::SelectionKind::Replacement {
                let eff = sel
                    .prompt
                    .strip_prefix("May accept replacement:")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("replacement");
                e.label = format!("Decline {eff}");
                e.effect_name = Some(eff.to_string());
                if let Some(cd) = game.card_data_for_handle(sel.source_card) {
                    e.card_id = Some(cd.card_id.clone());
                    e.card_name = Some(cd.card_name.clone());
                }
            }
        }
        return e;
    }

    if game.current_phase == GamePhase::SelectBudgeted
        && (ATTACK_START..ATTACK_END).contains(&action_id)
    {
        let (_, target) = decode_attack(action_id);
        let opponent = game.next_clockwise(player_id);
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::Selection,
            format!("Select opponent slot {target}"),
        );
        e.target_zone = Some(ActionZone::Battle);
        e.target_index = Some(target);
        return with_battle_card(e, game, opponent, target);
    }

    // An end-of-turn attack keyword's own decision (§16-44-2 / §16-38-2 /
    // §16-33-2): its choices are attack declarations, so explain them as
    // attacks (attacker slot, target), not as anonymous selection options.
    if (ATTACK_START..ATTACK_END).contains(&action_id)
        && game
            .pending_end_of_turn_keyword_decision()
            .is_some_and(|kw| kw != crate::enums::Keyword::Overclock)
    {
        return explain_attack(game, player_id, action_id);
    }

    if game.current_phase == GamePhase::SelectBreedingPermanent {
        let mut e = base(
            game,
            player_id,
            action_id,
            ActionKind::Selection,
            "Select breeding permanent".to_string(),
        );
        e.target_zone = Some(ActionZone::Breeding);
        return with_breeding_card(e, game, player_id);
    }

    let mut e = base(
        game,
        player_id,
        action_id,
        ActionKind::Selection,
        format!("Select option {action_id}"),
    );

    if let Some(sel) = game.pending_selection.as_ref() {
        if sel.kind == crate::selection::SelectionKind::Replacement
            && action_id == crate::action::space::REPLACEMENT_ACCEPT
        {
            let eff = sel
                .prompt
                .strip_prefix("May accept replacement:")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("replacement");
            e.effect_name = Some(eff.to_string());
            if let Some(cd) = game.card_data_for_handle(sel.source_card) {
                e.card_id = Some(cd.card_id.clone());
                e.card_name = Some(cd.card_name.clone());
                e.label = format!("Use {eff} on {}", cd.card_name);
            } else {
                e.label = format!("Use {eff}");
            }
            e.source_zone = Some(ActionZone::EffectChoice);
            return e;
        }
        e.label = sel
            .effect_choices
            .as_ref()
            .and_then(|choices| choices.iter().find(|choice| choice.action_id == action_id))
            .map(|choice| choice.label.clone())
            .unwrap_or_else(|| format!("{}: select {action_id}", sel.prompt));
        if game.current_phase == GamePhase::EffectChoice {
            e.source_zone = Some(ActionZone::EffectChoice);
        }
    }

    e
}

fn hand_card_label(
    game: &Game,
    player_id: PlayerId,
    hand_idx: usize,
    verb: &str,
    fallback: &str,
) -> String {
    game.player(player_id)
        .hand
        .get(hand_idx)
        .map(|card| {
            format!(
                "{verb} {} from hand {hand_idx}",
                card.card_name(&game.card_data)
            )
        })
        .unwrap_or_else(|| format!("{verb} {fallback} {hand_idx}"))
}

fn with_battle_card(
    explanation: ActionExplanation,
    game: &Game,
    player_id: PlayerId,
    battle_idx: u16,
) -> ActionExplanation {
    if let Some(perm) = game.player(player_id).battle_area.get(battle_idx as usize) {
        apply_card_context(explanation, game, perm.top_card())
    } else {
        explanation
    }
}

fn with_breeding_card(
    explanation: ActionExplanation,
    game: &Game,
    player_id: PlayerId,
) -> ActionExplanation {
    if let Some(perm) = game.player(player_id).breeding_area.as_ref() {
        apply_card_context(explanation, game, perm.top_card())
    } else {
        explanation
    }
}

fn field_effect_label(prefix: &str, perm: u16, effect: u16) -> String {
    if perm == BREEDING_TARGET && effect == FIELD_EFFECT_SLOT_FOR_MAIN {
        format!("{prefix} {effect} in breeding area")
    } else if effect == FIELD_EFFECT_SLOT_FOR_LINK {
        // DigiLink Shape-B: the standing Digimon at `perm` declares its
        // `<Link>` (host chosen by the pending selection that follows).
        // Named so a legal-action listing distinguishes it from the [Main]
        // sub-slot on the same permanent.
        format!("Declare <Link> from slot {perm}")
    } else {
        format!("{prefix} {effect} on slot {perm}")
    }
}

fn apply_field_effect_context(
    mut explanation: ActionExplanation,
    game: &Game,
    player_id: PlayerId,
    perm: u16,
    effect: u16,
) -> ActionExplanation {
    if perm == BREEDING_TARGET && effect == FIELD_EFFECT_SLOT_FOR_MAIN {
        explanation.source_zone = Some(ActionZone::Breeding);
        explanation.source_index = None;
        with_breeding_card(explanation, game, player_id)
    } else {
        explanation.source_zone = Some(ActionZone::Battle);
        explanation.source_index = Some(perm);
        with_battle_card(explanation, game, player_id, perm)
    }
}

fn with_trash_card(
    explanation: ActionExplanation,
    game: &Game,
    player_id: PlayerId,
    trash_idx: u16,
) -> ActionExplanation {
    if let Some(card) = game.player(player_id).trash.get(trash_idx as usize) {
        apply_card_context(explanation, game, card)
    } else {
        explanation
    }
}

/// Enumerate every action_id currently legal for `player_id` and decode each
/// into an `ActionExplanation` with a human-readable label.
///
/// Walks `build_action_mask(game, player_id)`, picks the indices whose mask
/// bit is set, and calls `explain_action` on each. The decoder is the
/// single source of truth — `legal_decoded_actions` adds no legality logic
/// of its own, so the legal set here matches the mask by construction.
pub fn legal_decoded_actions(game: &Game, player_id: PlayerId) -> Vec<ActionExplanation> {
    let mask = crate::action::mask::build_action_mask(game, player_id);
    mask.iter()
        .enumerate()
        .filter(|(_, bit)| **bit > 0.5)
        .map(|(idx, _)| explain_action(game, player_id, idx as u16))
        .collect()
}

#[cfg(test)]
mod legal_actions_tests {
    use super::*;
    use crate::action::mask::build_action_mask;
    use crate::action::space::ACTION_SPACE_SIZE;
    use crate::debug_runner::DebugRunner;

    fn fixture() -> DebugRunner {
        DebugRunner::new()
    }

    #[test]
    fn legality_matches_mask_exactly() {
        let r = fixture();
        let mask = build_action_mask(&r.game, 0);
        let legal: Vec<u16> = legal_decoded_actions(&r.game, 0)
            .iter()
            .map(|e| e.action_id)
            .collect();
        let mask_legal: Vec<u16> = mask
            .iter()
            .enumerate()
            .filter(|(_, b)| **b > 0.5)
            .map(|(i, _)| i as u16)
            .collect();
        assert_eq!(legal, mask_legal, "decoded legal set diverges from mask");
    }

    #[test]
    fn every_illegal_action_id_is_absent() {
        let r = fixture();
        let mask = build_action_mask(&r.game, 0);
        let legal: std::collections::HashSet<u16> = legal_decoded_actions(&r.game, 0)
            .iter()
            .map(|e| e.action_id)
            .collect();
        for (idx, bit) in mask.iter().enumerate() {
            if *bit <= 0.5 {
                assert!(
                    !legal.contains(&(idx as u16)),
                    "illegal action {idx} appeared in decoded legal list"
                );
            }
        }
    }

    #[test]
    fn every_legal_action_has_a_decoded_entry() {
        let r = fixture();
        let mask = build_action_mask(&r.game, 0);
        let legal: std::collections::HashSet<u16> = legal_decoded_actions(&r.game, 0)
            .iter()
            .map(|e| e.action_id)
            .collect();
        for (idx, bit) in mask.iter().enumerate() {
            if *bit > 0.5 {
                assert!(
                    legal.contains(&(idx as u16)),
                    "legal action {idx} missing from decoded list"
                );
            }
        }
    }

    #[test]
    fn decoded_actions_are_serializable() {
        let r = fixture();
        let actions = legal_decoded_actions(&r.game, 0);
        let _ = serde_json::to_string(&actions).expect("ActionExplanation is serde::Serialize");
    }

    #[test]
    fn explain_action_handles_full_action_space_without_panic() {
        let r = fixture();
        for id in 0..ACTION_SPACE_SIZE as u16 {
            // Should never panic — illegal IDs fall through to Unknown variants.
            let _ = explain_action(&r.game, 0, id);
        }
    }
}
