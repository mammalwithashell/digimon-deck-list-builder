"""SB3-compatible Entity-Attention + Recurrent LSTM + Pointer Action Policy.

Drop-in `RecurrentActorCriticPolicy` subclass usable by:
  - `MaskableRecurrentPPO` (`pilot_training.py`)
  - `azero_lstm_distill.py` (with optional training-only auxiliary heads)
  - `code/tools/export_onnx.py` (single-graph combined `(obs, h_in, c_in) ->
    (logits, value, h_out, c_out)` ONNX export)
"""

from __future__ import annotations

from typing import Any, Optional, Union

import numpy as np
import torch as th
from gymnasium import spaces
from sb3_contrib.common.maskable.distributions import (
    MaskableDistribution,
    make_masked_proba_distribution,
)
from sb3_contrib.common.recurrent.policies import RecurrentActorCriticPolicy
from sb3_contrib.common.recurrent.type_aliases import RNNStates
from stable_baselines3.common.torch_layers import BaseFeaturesExtractor, FlattenExtractor
from stable_baselines3.common.type_aliases import Schedule
from torch import nn

from digimon_engine import REGISTRY_CAPACITY

from .entity_encoder import EntityAttentionTrunk
from .pointer_head import FactorizedPointerHead


class _IdentityFeaturesExtractor(BaseFeaturesExtractor):
    """Pass-through extractor so SB3 preserves the raw flat tensor for EntityAttentionTrunk."""

    def __init__(self, observation_space: spaces.Box, features_dim: int = 1):
        dim = int(np.prod(observation_space.shape))
        super().__init__(observation_space, features_dim=dim)

    def forward(self, observations: th.Tensor) -> th.Tensor:
        return observations


class EntityAttentionRecurrentPolicy(RecurrentActorCriticPolicy):
    """Entity-Attention + shared LSTM + Factorized Pointer action/value policy."""

    def __init__(
        self,
        observation_space: spaces.Space,
        action_space: spaces.Space,
        lr_schedule: Schedule,
        net_arch: Optional[Union[list[int], dict[str, list[int]]]] = None,
        activation_fn: type[nn.Module] = nn.GELU,
        ortho_init: bool = False,
        use_sde: bool = False,
        log_std_init: float = 0.0,
        full_std: bool = True,
        use_expln: bool = False,
        squash_output: bool = False,
        features_extractor_class: type[BaseFeaturesExtractor] = _IdentityFeaturesExtractor,
        features_extractor_kwargs: Optional[dict[str, Any]] = None,
        share_features_extractor: bool = True,
        normalize_images: bool = False,
        optimizer_class: type[th.optim.Optimizer] = th.optim.AdamW,
        optimizer_kwargs: Optional[dict[str, Any]] = None,
        lstm_hidden_size: int = 192,
        n_lstm_layers: int = 1,
        shared_lstm: bool = True,
        enable_critic_lstm: bool = False,
        lstm_kwargs: Optional[dict[str, Any]] = None,
        *,
        tensor_profile_id: str = "standard_v3",
        vocab_size: int = REGISTRY_CAPACITY,
        d_model: int = 128,
        card_dim: int = 48,
        id_embed_dim: int = 16,
        n_heads: int = 4,
        n_attn_layers: int = 1,
        ffn_dim: int = 256,
        pointer_dim: int = 64,
        num_archetypes: int = 64,
        detach_critic_lstm_in_ppo: bool = False,
    ):
        self.tensor_profile_id = str(tensor_profile_id)
        self.d_model = int(d_model)
        self.card_dim = int(card_dim)
        self.id_embed_dim = int(id_embed_dim)
        self.n_heads = int(n_heads)
        self.n_attn_layers = int(n_attn_layers)
        self.ffn_dim = int(ffn_dim)
        self.pointer_dim = int(pointer_dim)
        self.num_archetypes = int(num_archetypes)
        self.detach_critic_lstm_in_ppo = bool(detach_critic_lstm_in_ppo)

        # Keep SB3 parent initialization light: tiny dummy mlp_extractor, then
        # replace lstm_actor / action_net / value_net with the entity stack.
        super().__init__(
            observation_space,
            action_space,
            lr_schedule,
            net_arch=dict(pi=[16], vf=[16]),
            activation_fn=activation_fn,
            ortho_init=ortho_init,
            use_sde=use_sde,
            log_std_init=log_std_init,
            full_std=full_std,
            use_expln=use_expln,
            squash_output=squash_output,
            features_extractor_class=_IdentityFeaturesExtractor,
            features_extractor_kwargs={},
            share_features_extractor=True,
            normalize_images=False,
            optimizer_class=optimizer_class,
            optimizer_kwargs=optimizer_kwargs,
            lstm_hidden_size=lstm_hidden_size,
            n_lstm_layers=n_lstm_layers,
            shared_lstm=True,
            enable_critic_lstm=False,
            lstm_kwargs=lstm_kwargs,
        )

        # Replace parent's flat obs-input LSTM with our compact entity-summary LSTM.
        self.entity_trunk = EntityAttentionTrunk(
            tensor_profile_id=self.tensor_profile_id,
            vocab_size=vocab_size,
            d_model=self.d_model,
            card_dim=self.card_dim,
            id_embed_dim=self.id_embed_dim,
            n_heads=self.n_heads,
            n_attn_layers=self.n_attn_layers,
            ffn_dim=self.ffn_dim,
            lstm_in_dim=lstm_hidden_size,
        )
        self.lstm_actor = nn.LSTM(
            lstm_hidden_size,
            lstm_hidden_size,
            num_layers=n_lstm_layers,
            **(lstm_kwargs or {}),
        )
        self.lstm_critic = None
        self.shared_lstm = True
        self.lstm_hidden_state_shape = (n_lstm_layers, 1, lstm_hidden_size)

        action_dim = int(action_space.n)
        self.action_dist = make_masked_proba_distribution(action_space)
        self.pointer_head = FactorizedPointerHead(
            d_model=self.d_model,
            card_dim=self.card_dim,
            lstm_hidden_size=lstm_hidden_size,
            pointer_dim=self.pointer_dim,
            action_space_size=action_dim,
        )
        self.entity_value_head = nn.Sequential(
            nn.Linear(lstm_hidden_size + self.d_model, self.d_model),
            nn.GELU(),
            nn.Linear(self.d_model, 1),
        )

        # Training-only auxiliary heads (omitted from ONNX export; zero inference cost).
        self.aux_margin_head = nn.Linear(lstm_hidden_size, 1)
        self.aux_turns_head = nn.Linear(lstm_hidden_size, 1)
        self.aux_belief_head = nn.Linear(lstm_hidden_size, self.num_archetypes)

        # Drop unused dummy linear weights from optimizer footprint by replacing
        # parent's `action_net` / `value_net` / `mlp_extractor` with lightweight identities.
        self.action_net = nn.Identity()
        self.value_net = nn.Identity()
        self.mlp_extractor = nn.Identity()

        self.to(self.device)
        opt_kwargs = dict(optimizer_kwargs or {})
        if optimizer_class in (th.optim.Adam, th.optim.AdamW):
            opt_kwargs.setdefault("eps", 1e-5)
        self.optimizer = optimizer_class(self.parameters(), lr=lr_schedule(1), **opt_kwargs)

    def _encode_and_step(
        self,
        obs: th.Tensor,
        lstm_states_pi: tuple[th.Tensor, th.Tensor],
        episode_starts: th.Tensor,
    ) -> tuple[dict[str, th.Tensor], th.Tensor, tuple[th.Tensor, th.Tensor]]:
        enc = self.entity_trunk(obs.float())
        lstm_in = enc["lstm_in"]
        h_in = lstm_states_pi[0].to(dtype=lstm_in.dtype)
        c_in = lstm_states_pi[1].to(dtype=lstm_in.dtype)
        lstm_out, (h_out, c_out) = self._process_sequence(
            lstm_in, (h_in, c_in), episode_starts, self.lstm_actor
        )
        return enc, lstm_out, (h_out.float(), c_out.float())

    def forward_single_step_onnx(
        self,
        obs: th.Tensor,
        h_in: th.Tensor,
        c_in: th.Tensor,
    ) -> tuple[th.Tensor, th.Tensor, th.Tensor, th.Tensor]:
        """Clean single-step forward graph for combined ONNX export."""
        enc = self.entity_trunk(obs)
        lstm_in = enc["lstm_in"].unsqueeze(0)  # (1, B, H)
        lstm_out_seq, (h_out, c_out) = self.lstm_actor(lstm_in, (h_in, c_in))
        lstm_out = lstm_out_seq.squeeze(0)  # (B, H)
        logits = self.pointer_head(enc, lstm_out)
        value = self.entity_value_head(th.cat([lstm_out, enc["global_out"]], dim=-1))
        return logits, value, h_out, c_out

    def forward_sequence_with_aux(
        self,
        obs_seq: th.Tensor,
        seq_mask: Optional[th.Tensor] = None,
    ) -> tuple[th.Tensor, th.Tensor, dict[str, th.Tensor]]:
        """Evaluate padded `(T, B, obs_dim)` sequences for `azero_lstm_distill.py`.

        When `seq_mask` (`(T, B)` bool) is provided, `entity_trunk`, `pointer_head`,
        and `entity_value_head` run ONLY on valid (non-padded) timesteps, avoiding
        wasted Transformer/pointer compute on zero-padded tail rows while keeping
        LSTM outputs and gradients on every valid step mathematically identical.
        """
        t_steps, bsz, obs_dim = obs_seq.shape
        total_n = t_steps * bsz
        flat_obs = obs_seq.reshape(total_n, obs_dim)

        if seq_mask is not None and not bool(seq_mask.all()):
            valid_idx = seq_mask.reshape(-1).nonzero(as_tuple=False).squeeze(-1)
            if valid_idx.numel() == 0:
                action_dim = int(self.action_space.n)
                zeros_l = obs_seq.new_zeros((t_steps, bsz, action_dim))
                zeros_v = obs_seq.new_zeros((t_steps, bsz))
                aux = {
                    "sec_margin": zeros_v,
                    "turns_remaining": zeros_v,
                    "opp_archetype_logits": obs_seq.new_zeros((t_steps, bsz, self.num_archetypes)),
                }
                return zeros_l, zeros_v, aux

            enc = self.entity_trunk(flat_obs.index_select(0, valid_idx))
            lstm_in_valid = enc["lstm_in"]
            lstm_in_flat = lstm_in_valid.new_zeros((total_n, lstm_in_valid.shape[-1])).index_copy(
                0, valid_idx, lstm_in_valid
            )
            lstm_out_seq, _ = self.lstm_actor(lstm_in_flat.reshape(t_steps, bsz, -1))
            lstm_out_valid = lstm_out_seq.reshape(total_n, -1).index_select(0, valid_idx)

            logits_valid = self.pointer_head(enc, lstm_out_valid)
            values_valid = self.entity_value_head(
                th.cat([lstm_out_valid, enc["global_out"]], dim=-1)
            ).squeeze(-1)

            logits_flat = logits_valid.new_zeros((total_n, logits_valid.shape[-1])).index_copy(
                0, valid_idx, logits_valid
            )
            values_flat = values_valid.new_zeros((total_n,)).index_copy(0, valid_idx, values_valid)
            sec_m_v = th.tanh(self.aux_margin_head(lstm_out_valid)).squeeze(-1)
            turns_r_v = th.sigmoid(self.aux_turns_head(lstm_out_valid)).squeeze(-1)
            opp_a_v = self.aux_belief_head(lstm_out_valid)
            aux = {
                "sec_margin": sec_m_v.new_zeros((total_n,)).index_copy(0, valid_idx, sec_m_v).reshape(t_steps, bsz),
                "turns_remaining": turns_r_v.new_zeros((total_n,)).index_copy(0, valid_idx, turns_r_v).reshape(t_steps, bsz),
                "opp_archetype_logits": opp_a_v.new_zeros((total_n, self.num_archetypes)).index_copy(0, valid_idx, opp_a_v).reshape(
                    t_steps, bsz, self.num_archetypes
                ),
            }
            return (
                logits_flat.reshape(t_steps, bsz, -1),
                values_flat.reshape(t_steps, bsz),
                aux,
            )

        enc = self.entity_trunk(flat_obs)
        lstm_in = enc["lstm_in"].reshape(t_steps, bsz, -1)
        lstm_out_seq, _ = self.lstm_actor(lstm_in)
        lstm_out_flat = lstm_out_seq.reshape(total_n, -1)

        logits_flat = self.pointer_head(enc, lstm_out_flat)
        values_flat = self.entity_value_head(th.cat([lstm_out_flat, enc["global_out"]], dim=-1)).squeeze(-1)

        aux = {
            "sec_margin": th.tanh(self.aux_margin_head(lstm_out_flat)).reshape(t_steps, bsz),
            "turns_remaining": th.sigmoid(self.aux_turns_head(lstm_out_flat)).reshape(t_steps, bsz),
            "opp_archetype_logits": self.aux_belief_head(lstm_out_flat).reshape(
                t_steps, bsz, self.num_archetypes
            ),
        }
        return (
            logits_flat.reshape(t_steps, bsz, -1),
            values_flat.reshape(t_steps, bsz),
            aux,
        )

    def forward(
        self,
        obs: th.Tensor,
        lstm_states: RNNStates,
        episode_starts: th.Tensor,
        deterministic: bool = False,
        action_masks: Optional[np.ndarray] = None,
    ) -> tuple[th.Tensor, th.Tensor, th.Tensor, RNNStates]:
        enc, lstm_out, new_pi = self._encode_and_step(obs, lstm_states.pi, episode_starts)
        logits = self.pointer_head(enc, lstm_out).float()
        vf_in = lstm_out.detach() if self.detach_critic_lstm_in_ppo else lstm_out
        values = self.entity_value_head(th.cat([vf_in, enc["global_out"]], dim=-1)).float()

        distribution = self.action_dist.proba_distribution(action_logits=logits)
        if action_masks is not None:
            distribution.apply_masking(action_masks)
        actions = distribution.get_actions(deterministic=deterministic)
        log_prob = distribution.log_prob(actions)
        new_vf = (new_pi[0].detach(), new_pi[1].detach())
        return actions, values, log_prob, RNNStates(new_pi, new_vf)

    def evaluate_actions_with_logits(
        self,
        obs: th.Tensor,
        actions: th.Tensor,
        lstm_states: RNNStates,
        episode_starts: th.Tensor,
        action_masks: Optional[th.Tensor] = None,
    ) -> tuple[th.Tensor, th.Tensor, th.Tensor, th.Tensor]:
        enc, lstm_out, _ = self._encode_and_step(obs, lstm_states.pi, episode_starts)
        logits = self.pointer_head(enc, lstm_out).float()
        vf_in = lstm_out.detach() if self.detach_critic_lstm_in_ppo else lstm_out
        values = self.entity_value_head(th.cat([vf_in, enc["global_out"]], dim=-1)).float()

        distribution = self.action_dist.proba_distribution(action_logits=logits)
        if action_masks is not None:
            distribution.apply_masking(action_masks)
        log_prob = distribution.log_prob(actions)
        return values, log_prob, distribution.entropy(), logits

    def evaluate_actions(
        self,
        obs: th.Tensor,
        actions: th.Tensor,
        lstm_states: RNNStates,
        episode_starts: th.Tensor,
        action_masks: Optional[th.Tensor] = None,
    ) -> tuple[th.Tensor, th.Tensor, th.Tensor]:
        values, log_prob, entropy, _ = self.evaluate_actions_with_logits(
            obs, actions, lstm_states, episode_starts, action_masks=action_masks
        )
        return values, log_prob, entropy

    def predict_values(
        self,
        obs: th.Tensor,
        lstm_states: tuple[th.Tensor, th.Tensor],
        episode_starts: th.Tensor,
    ) -> th.Tensor:
        enc, lstm_out, _ = self._encode_and_step(obs, lstm_states, episode_starts)
        return self.entity_value_head(th.cat([lstm_out, enc["global_out"]], dim=-1))

    def get_action_logits(
        self,
        obs: th.Tensor,
        lstm_states_pi: tuple[th.Tensor, th.Tensor],
        episode_starts: th.Tensor,
    ) -> tuple[th.Tensor, tuple[th.Tensor, th.Tensor]]:
        """Return raw unmasked action logits + next actor LSTM state (used by KL anchor)."""
        enc, lstm_out, new_pi = self._encode_and_step(obs, lstm_states_pi, episode_starts)
        return self.pointer_head(enc, lstm_out), new_pi

    def get_distribution(
        self,
        obs: th.Tensor,
        lstm_states: tuple[th.Tensor, th.Tensor],
        episode_starts: th.Tensor,
        action_masks: Optional[np.ndarray] = None,
    ) -> tuple[MaskableDistribution, tuple[th.Tensor, ...]]:
        enc, lstm_out, new_pi = self._encode_and_step(obs, lstm_states, episode_starts)
        logits = self.pointer_head(enc, lstm_out)
        distribution = self.action_dist.proba_distribution(action_logits=logits)
        if action_masks is not None:
            distribution.apply_masking(action_masks)
        return distribution, new_pi

    def _predict(
        self,
        observation: th.Tensor,
        lstm_states: tuple[th.Tensor, th.Tensor],
        episode_starts: th.Tensor,
        deterministic: bool = False,
        action_masks: Optional[np.ndarray] = None,
    ) -> tuple[th.Tensor, tuple[th.Tensor, ...]]:
        distribution, new_pi = self.get_distribution(
            observation, lstm_states, episode_starts, action_masks
        )
        return distribution.get_actions(deterministic=deterministic), new_pi

    def predict(
        self,
        observation: Union[np.ndarray, dict[str, np.ndarray]],
        state: Optional[tuple[np.ndarray, ...]] = None,
        episode_start: Optional[np.ndarray] = None,
        deterministic: bool = False,
        action_masks: Optional[np.ndarray] = None,
    ) -> tuple[np.ndarray, Optional[tuple[np.ndarray, ...]]]:
        self.set_training_mode(False)
        observation, vectorized_env = self.obs_to_tensor(observation)
        n_envs = observation.shape[0]

        if state is None:
            zeros = np.concatenate(
                [np.zeros(self.lstm_hidden_state_shape, dtype=np.float32) for _ in range(n_envs)],
                axis=1,
            )
            state = (zeros, zeros.copy())
        if episode_start is None:
            episode_start = np.array([False for _ in range(n_envs)])

        with th.no_grad():
            states = (
                th.tensor(state[0], dtype=th.float32, device=self.device),
                th.tensor(state[1], dtype=th.float32, device=self.device),
            )
            ep_starts = th.tensor(episode_start, dtype=th.float32, device=self.device)
            actions, new_states = self._predict(
                observation,
                lstm_states=states,
                episode_starts=ep_starts,
                deterministic=deterministic,
                action_masks=action_masks,
            )
            state_out = (new_states[0].cpu().numpy(), new_states[1].cpu().numpy())

        actions_np = actions.cpu().numpy()
        if not vectorized_env:
            actions_np = actions_np.squeeze(axis=0)
        return actions_np, state_out
