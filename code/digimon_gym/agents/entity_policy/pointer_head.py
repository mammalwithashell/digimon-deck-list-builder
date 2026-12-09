"""Factorized & bilinear pointer action head emitting exact `ACTION_SPACE_SIZE = 2192` logits.

Every structured action family in `code/digimon-engine/src/action/space.rs` is
scored directly from permutation-equivariant entity embeddings conditioned on
the recurrent LSTM state:
  - `0..30`     PLAY_HAND                <- hand_ctx[0..30]
  - `30..60`    HAND_EFFECT              <- hand_ctx[0..30] (+ choice scatter)
  - `60..63,93..96,99` global/scalar     <- lstm_out
  - `63..93`    DNA_DIGIVOLVE            <- hand_ctx[0..30]
  - `100..400`  ATTACK (20x15; 14x15)    <- bilinear Q(my_perm) . K([opp_perm, sec])
  - `400..1000` DIGIVOLVE (40x15; 30x15) <- bilinear Q(hand) . K(my_perm[0..15])
  - `1000..1150` FIELD_EFFECT (15x10)    <- my_perm[0..15] -> 10
  - `1150..1195` TRASH_EFFECT (45)       <- own_trash_toks[0..45]
  - `2000..2192` SOURCE_SELECT (192)     <- all_source_toks[0..192]
  - Active PendingSelection (32 rows)    <- scatter_add(choice_scores -> action_id)
"""

from __future__ import annotations

import math

import torch
import torch.nn as nn


ACTION_SPACE_SIZE = 2192


class FactorizedPointerHead(nn.Module):
    def __init__(
        self,
        d_model: int = 128,
        card_dim: int = 48,
        lstm_hidden_size: int = 192,
        pointer_dim: int = 64,
        action_space_size: int = ACTION_SPACE_SIZE,
    ):
        super().__init__()
        self.d_model = int(d_model)
        self.card_dim = int(card_dim)
        self.lstm_hidden_size = int(lstm_hidden_size)
        self.pointer_dim = int(pointer_dim)
        self.action_space_size = int(action_space_size)
        self.ptr_scale = 1.0 / math.sqrt(self.pointer_dim)

        # Condition entity representations on recurrent history `(h, c)` via additive FiLM
        self.lstm_to_entity = nn.Linear(lstm_hidden_size, d_model)
        self.entity_cond_norm = nn.LayerNorm(d_model)
        self.lstm_to_card = nn.Linear(lstm_hidden_size, card_dim)

        # Hand action scorers
        self.play_head = nn.Linear(d_model, 1)
        self.hand_effect_head = nn.Linear(d_model, 1)
        self.dna_head = nn.Linear(d_model, 1)

        # Global / scalar action head:
        # indices [60=HATCH, 61=MOVE_FROM_BREEDING, 62=PASS, 93=CONCEDE,
        #          94=PLAY_FIRST, 95=PLAY_SECOND, 99=BREEDING_SELECTION_TARGET, 59=REPLACEMENT_ACCEPT]
        self.scalar_indices_list = [60, 61, 62, 93, 94, 95, 99, 59]
        self.register_buffer(
            "scalar_action_indices",
            torch.tensor(self.scalar_indices_list, dtype=torch.long),
        )
        self.scalar_head = nn.Sequential(
            nn.Linear(lstm_hidden_size + d_model, d_model),
            nn.GELU(),
            nn.Linear(d_model, len(self.scalar_indices_list)),
        )

        # Bilinear ATTACK scorer: attacker (14 own battle) x target (14 opp battle + 1 security)
        self.atk_q = nn.Linear(d_model, pointer_dim)
        self.atk_k = nn.Linear(d_model, pointer_dim)
        self.sec_target_proj = nn.Linear(lstm_hidden_size + d_model, pointer_dim)

        # Bilinear DIGIVOLVE scorer: hand (30) x host (14 own battle + 1 own breeding)
        self.evo_q = nn.Linear(d_model, pointer_dim)
        self.evo_k = nn.Linear(d_model, pointer_dim)

        # Field effect scorer: 15 own permanents (14 battle + 1 breeding) -> 10 sub-slots
        self.field_eff_head = nn.Linear(d_model, 10)

        # Trash effect scorer (45) and Source select scorer (192)
        self.trash_eff_head = nn.Linear(card_dim, 1)
        self.source_select_head = nn.Linear(card_dim, 1)

        # Pending choice residual scorer (32 rows scattered onto exact action_ids)
        self.choice_head = nn.Sequential(
            nn.Linear(d_model, d_model // 2),
            nn.GELU(),
            nn.Linear(d_model // 2, 1),
        )

    def forward(self, enc: dict[str, torch.Tensor], lstm_out: torch.Tensor) -> torch.Tensor:
        bsz = lstm_out.shape[0]
        dev = lstm_out.device
        dtype = lstm_out.dtype

        cond_ent = self.lstm_to_entity(lstm_out).unsqueeze(1)  # (B, 1, D)
        cond_card = self.lstm_to_card(lstm_out).unsqueeze(1)  # (B, 1, C)

        my_perm = self.entity_cond_norm(enc["my_perm_out"] + cond_ent)  # (B, 15, D)
        opp_perm = self.entity_cond_norm(enc["opp_perm_out"] + cond_ent)  # (B, 15, D)
        hand = self.entity_cond_norm(enc["hand_out"] + cond_ent)  # (B, 30, D)
        choice = self.entity_cond_norm(enc["choice_tok"] + cond_ent)  # (B, 32, D)

        # 0..30 PLAY_HAND
        play_logits = self.play_head(hand).squeeze(-1)  # (B, 30)
        # 30..60 HAND_EFFECT
        hand_eff_logits = self.hand_effect_head(hand).squeeze(-1)  # (B, 30)
        # 63..93 DNA_DIGIVOLVE
        dna_logits = self.dna_head(hand).squeeze(-1)  # (B, 30)

        # 100..400 ATTACK: active 14x15 = 210 logits padded to 300 (20x15)
        q_atk = self.atk_q(my_perm[:, :14, :])  # (B, 14, P)
        k_opp = self.atk_k(opp_perm[:, :14, :])  # (B, 14, P)
        k_sec = self.sec_target_proj(torch.cat([lstm_out, enc["global_out"]], dim=-1)).unsqueeze(1)  # (B, 1, P)
        k_targets = torch.cat([k_opp, k_sec], dim=1)  # (B, 15, P)
        atk_14x15 = (torch.matmul(q_atk, k_targets.transpose(-2, -1)) * self.ptr_scale).reshape(-1, 210)

        # 400..1000 DIGIVOLVE: active 30x15 = 450 logits padded to 600 (40x15)
        q_evo = self.evo_q(hand)  # (B, 30, P)
        k_host = self.evo_k(my_perm)  # (B, 15, P)
        evo_30x15 = (torch.matmul(q_evo, k_host.transpose(-2, -1)) * self.ptr_scale).reshape(-1, 450)

        # 1000..1150 FIELD_EFFECT: 15x10 = 150 logits
        field_eff_logits = self.field_eff_head(my_perm).reshape(-1, 150)

        # 1150..1195 TRASH_EFFECT: 45 logits
        trash_logits = self.trash_eff_head(torch.tanh(enc["own_trash_toks"] + cond_card)).squeeze(-1)  # (B, 45)

        # 2000..2192 SOURCE_SELECT + BREEDING_SOURCE_SELECT: 192 logits
        src_logits = self.source_select_head(torch.tanh(enc["all_source_toks"] + cond_card)).squeeze(-1)  # (B, 192)

        # Assemble contiguous 2192-wide base logit vector with exact space.rs offsets.
        # Avoid dynamic `torch.zeros((bsz, n))` so ONNX preserves static dim 1 = 2192.
        zero_col = play_logits[:, :1] * 0.0
        z = lambda n: zero_col.repeat(1, n)
        base_logits = torch.cat(
            [
                play_logits,          # 0..30
                hand_eff_logits,      # 30..60
                z(3),                 # 60..63 (HATCH, MOVE, PASS filled via scatter below)
                dna_logits,           # 63..93
                z(7),                 # 93..100 (CONCEDE, PLAY_FIRST/SECOND, BREEDING_TARGET filled below)
                atk_14x15,            # 100..310
                z(90),                # 310..400 (slots 14..20 unused)
                evo_30x15,            # 400..850
                z(150),               # 850..1000 (hand slots 30..40 unused)
                field_eff_logits,     # 1000..1150
                trash_logits,         # 1150..1195
                z(805),               # 1195..2000 (unused gap)
                src_logits,           # 2000..2192
            ],
            dim=1,
        )

        # Add scalar/global action logits
        scalar_vals = self.scalar_head(torch.cat([lstm_out, enc["global_out"]], dim=-1))
        scalar_idx = self.scalar_action_indices.unsqueeze(0).expand(bsz, -1)
        logits = base_logits.scatter_add(1, scalar_idx, scalar_vals)

        # Add pending-choice residual logits onto each presented choice's exact action_id
        choice_scores = self.choice_head(choice).squeeze(-1) * enc["choice_present"]
        logits = logits.scatter_add(1, enc["choice_action_ids"], choice_scores)
        return logits.reshape(-1, self.action_space_size)
