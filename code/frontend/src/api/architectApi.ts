import axios from 'axios';
import client from './client';

export interface DigiLabStoreInfo {
  store_id: number;
  name: string;
  city: string;
  state: string;
  scene_id: number | null;
  tournament_count: number;
}

export interface ListStoresResponse {
  digilab_available: boolean;
  stores: DigiLabStoreInfo[];
  detail?: string;
}

export interface RosterConfirmEntry {
  player_name: string;
  archetype: string;
  attendance_prob: number;
  deck_override?: string[] | null;
}

export interface RosterOverride {
  exclude_players: string[];
  confirm_players: RosterConfirmEntry[];
  archetype_weight_overrides: Record<string, number>;
  walkin_prior: number | null;
}

export interface DeckPoolEntry {
  deck_id: string;
  cards: string[];
  weight: number;
  source: string;
  fallback_tier: string;
  player_name?: string | null;
  event_date?: string | null;
  placement?: number | null;
}

export interface OpponentContributor {
  player_name: string;
  attendance_prob: number;
  archetype_prob: number;
  threat_multiplier: number;
  effective_weight: number;
  is_override: boolean;
}

export interface OpponentSlot {
  archetype: string;
  weight: number;
  raw_attendance_share: number;
  threat_adjusted_share: number;
  walkin_share: number;
  meta_velocity: number;
  list_variance: number;
  deck_pool: DeckPoolEntry[];
  contributors: OpponentContributor[];
  opponent_pilot_hint?: string | null;
}

export interface FallbackSubstitution {
  archetype: string;
  player_name?: string | null;
  original_event_date?: string | null;
  missing_cards: string[];
  fallback_tier: string;
  replacement_deck_id: string;
  jaccard_similarity?: number | null;
}

export interface FieldCoverageReport {
  total_raw_weight: number;
  covered_weight: number;
  dropped_meta_share: number;
  exact_local_share: number;
  fallback_substitutions: FallbackSubstitution[];
  dropped_archetypes: Array<{ archetype: string; raw_weight: number; reason: string }>;
}

export interface MetaFieldSnapshot {
  schema_version: string;
  source: 'digilab' | 'deck_library' | 'custom';
  store_name: string;
  store_id: number | null;
  since_date: string | null;
  generated_at: string;
  params: Record<string, unknown>;
  opponents: OpponentSlot[];
  coverage: FieldCoverageReport;
}

export interface MetaBuildRequest {
  source: 'digilab' | 'deck_library' | 'custom';
  store_id?: number | null;
  store_name?: string | null;
  scene_id?: number | null;
  since_date?: string | null;
  event_type?: string | null;
  half_life_days?: number;
  threat_weight?: number;
  walkin_prior?: number;
  min_plays?: number;
  exclude_archetypes?: string[];
  roster_override?: RosterOverride | null;
  custom_opponents?: Array<{ archetype: string; weight: number; deck: string[] }>;
  max_lists_per_archetype?: number;
}

export interface SearcherDetail {
  card_id: string;
  copies: number;
  reveal_k: number;
  hits_in_deck: number;
  whiff_rate: number;
  double_hit_rate?: number | null;
  clause_summary: string;
}

export interface CurveMetrics {
  deck_size: number;
  egg_count: number;
  counts: Record<string, number>;
  mean_play_cost: number;
  mean_evo_cost: number;
  lv3_to_lv4_ratio: number;
  lv4_to_lv5_ratio: number;
  p_lv3_open: number;
  p_lv3_mull: number;
  p_egg_matched_lv3_mull: number;
  p_t1_play_mull: number;
  p_brick_mull: number;
  p_top_heavy_open: number;
  p_tamer_by_t2: number;
  p_option_color_live: number;
  p_lv3_and_legal_lv4_t2: number;
  p_lv3_lv4_lv5_chain_t3: number;
  p_lv6_by_t4: number;
  evo_dead_end_rate: number;
  searcher_count: number;
  mean_searcher_hit_rate: number;
  worst_searcher_whiff_rate: number;
  mean_double_hit_rate: number;
  security_bomb_density: number;
  floodgate_and_removal_density: number;
  searcher_details: SearcherDetail[];
}

export interface CurveSwapPreview {
  removed: string;
  added: string;
  curve_after: CurveMetrics;
  delta_summary: Record<string, number>;
}

export interface CurveResponse {
  curve: CurveMetrics;
  vector: number[];
  swap_previews: CurveSwapPreview[];
}

export interface PilotOption {
  id: string;
  label: string;
  kind: string;
  observation_profile?: string | null;
  value_head?: string | null;
  critic_calibrated?: boolean | null;
}

export interface MatchupDiagnostics {
  archetype: string;
  weight: number;
  wins: number;
  losses: number;
  draws: number;
  wr: number;
  loss_mass: number;
  wr_first: number | null;
  wr_second: number | null;
  avg_turns_win: number | null;
  avg_turns_loss: number | null;
  avg_sec_margin: number;
  avg_opp_sec_on_loss: number | null;
  brick_rate: number;
  avg_v0: number | null;
  avg_min_dv: number | null;
  avg_min_dv_turn: number | null;
  opponent_pilot_id: string;
  opp_gameplay_signature: number[];
}

export interface CardTelemetry {
  card_id: string;
  copies: number;
  games: number;
  games_seen_in_hand: number;
  seen_in_hand_rate: number;
  opportunities: number;
  choices: number;
  play_conversion: number;
  dead_in_hand_rate: number;
  gih_wr_delta: number;
  entered_wr_delta: number;
  avg_first_entry_turn: number | null;
  avg_memory_paid: number;
  mean_dv_on_draw: number | null;
  mean_dv_on_play: number | null;
}

export interface DeckEvalReport {
  weighted_wr: number;
  weighted_wr_se: number;
  games_played: number;
  pilot_id: string;
  critic_calibrated: boolean | null;
  value_diagnostics_trusted: boolean;
  seed: number;
  matchups: Record<string, MatchupDiagnostics>;
  cards: Record<string, CardTelemetry>;
}

export interface EvaluateJobRequest {
  main_deck: string[];
  egg_deck: string[];
  field_snapshot: MetaFieldSnapshot;
  pilot_id: string;
  opponent_policy: string;
  games: number;
  seed?: number;
  collect_card_telemetry?: boolean;
  adaptive_allocation?: boolean;
}

export interface JobStatusResponse {
  job_id: string;
  kind: string;
  status: 'queued' | 'running' | 'completed' | 'failed' | 'cancelled';
  games_completed: number;
  games_total: number;
  current_archetype: string | null;
  created_at: number;
  updated_at: number;
  error: string | null;
  result: DeckEvalReport | null;
}

export interface CardConstraintDto {
  min_count: number;
  max_count: number | null;
  locked: boolean;
  locked_count: number | null;
}

export interface CurveGuardrailsDto {
  min_lv3_count?: number | null;
  max_brick_mull?: number | null;
  min_egg_matched_lv3_mull?: number | null;
  min_lv3_lv4_t2?: number | null;
  max_worst_searcher_whiff?: number | null;
}

export interface SwapStepDto {
  step: number;
  removed: string;
  added: string;
  delta_curve_summary?: Record<string, number>;
}

export interface MatchupDeltaDto {
  archetype: string;
  weight: number;
  wr_before: number;
  wr_after: number;
  delta: number;
}

export interface ProposedSwapPlan {
  plan_id: string;
  source: string;
  swaps: SwapStepDto[];
  resulting_main_deck: string[];
  predicted_wr: number;
  predicted_wr_delta: number;
  predicted_uncertainty: number;
  curve_after: CurveMetrics;
  top_matchup_deltas: MatchupDeltaDto[];
  rationale_tags: string[];
}

export interface ProposeRequest {
  archetype: string;
  main_deck: string[];
  egg_deck: string[];
  field_snapshot: MetaFieldSnapshot;
  pilot_id?: string;
  surrogate_model?: string | null;
  policy_model?: string | null;
  mode?: 'hybrid' | 'surrogate' | 'policy';
  max_swaps?: number;
  top_k?: number;
  extra_candidates?: string[];
  card_constraints?: Record<string, CardConstraintDto>;
  curve_guardrails?: CurveGuardrailsDto | null;
  use_restricted_list?: boolean;
  baseline_diagnostics?: DeckEvalReport | null;
}

export interface ProposeResponse {
  baseline_predicted_wr: number;
  baseline_curve: CurveMetrics;
  plans: ProposedSwapPlan[];
  elapsed_ms: number;
}

export interface VerifyJobRequest {
  variants: Record<string, string[]>;
  egg_deck: string[];
  field_snapshot: MetaFieldSnapshot;
  pilot_id: string;
  opponent_policy: string;
  tier1_games?: number;
  run_tier2?: boolean;
  tier2_max_pairs?: number;
  seed?: number;
}

export interface VerifyResult {
  tier1_reports: Record<string, DeckEvalReport>;
  tier1_ranking: string[];
  tier2_fidelity_report: {
    schema: string;
    variants: string[];
    tier2_ranking: string[];
    tier2_win_rates: Record<string, number>;
    pilots: Record<
      string,
      {
        spearman_rho: number;
        kendall_tau: number;
        top1_match: boolean;
        top3_overlap: number;
        disagreements: Array<{ variant: string; wr_gap: number; needs_targeted_distill: boolean }>;
      }
    >;
  } | null;
  sprt_decisions: Record<string, { status: string; promote: boolean; reason?: string; diff: number }>;
  needs_targeted_distill: boolean;
  disagreed_variants: string[];
  best_variant: string;
}

export async function listStores(
  q?: string,
  minTournaments = 1,
): Promise<ListStoresResponse> {
  try {
    const params: Record<string, string | number> = { min_tournaments: minTournaments };
    if (q && q.trim()) params.q = q.trim();
    const { data } = await client.get<ListStoresResponse>('/deck-optimizer/stores', { params });
    return data;
  } catch (err) {
    if (axios.isAxiosError(err) && err.response?.status === 503) {
      const payload = err.response.data as Partial<ListStoresResponse> | undefined;
      return {
        digilab_available: false,
        stores: [],
        detail: payload?.detail ?? 'DigiLab unavailable',
      };
    }
    throw err;
  }
}

export async function buildMetaField(request: MetaBuildRequest): Promise<MetaFieldSnapshot> {
  const { data } = await client.post<MetaFieldSnapshot>('/deck-optimizer/meta/build', request);
  return data;
}

export async function computeCurve(
  mainDeck: string[],
  eggDeck: string[],
  previewSwaps: Array<[string, string]> = [],
): Promise<CurveResponse> {
  const { data } = await client.post<CurveResponse>('/deck-optimizer/curve', {
    main_deck: mainDeck,
    egg_deck: eggDeck,
    preview_swaps: previewSwaps,
  });
  return data;
}

export async function listPilots(): Promise<PilotOption[]> {
  const { data } = await client.get<{ pilots: PilotOption[] }>('/deck-optimizer/pilots');
  return data.pilots ?? [];
}

export async function proposeSwaps(request: ProposeRequest): Promise<ProposeResponse> {
  const { data } = await client.post<ProposeResponse>('/deck-optimizer/propose', request);
  return data;
}

export async function startEvaluateJob(request: EvaluateJobRequest): Promise<JobStatusResponse> {
  const { data } = await client.post<JobStatusResponse>('/deck-optimizer/jobs/evaluate', request);
  return data;
}

export async function startVerifyJob(request: VerifyJobRequest): Promise<JobStatusResponse> {
  const { data } = await client.post<JobStatusResponse>('/deck-optimizer/jobs/verify', request);
  return data;
}

export async function getJobStatus(jobId: string): Promise<JobStatusResponse> {
  const { data } = await client.get<JobStatusResponse>(`/deck-optimizer/jobs/${jobId}`);
  return data;
}

export async function cancelJob(jobId: string): Promise<JobStatusResponse> {
  const { data } = await client.delete<JobStatusResponse>(`/deck-optimizer/jobs/${jobId}`);
  return data;
}
