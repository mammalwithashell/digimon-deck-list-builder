import { describe, expect, it, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { useArchitectStore } from '@/stores/architectStore';
import { useDeckBuilderStore } from '@/stores/deckBuilderStore';
import type {
  CurveResponse,
  DeckEvalReport,
  JobStatusResponse,
  MetaFieldSnapshot,
} from '@/api/architectApi';

// The builder fires several data effects on mount; stub them to no-op resolves
// so the component renders without real network calls.
vi.mock('@/api/deckApi', () => ({
  listFormats: vi.fn(async () => []),
  cardLegalityBulk: vi.fn(async () => ({})),
  listTestedCards: vi.fn(async () => new Set<string>()),
  listCardDatabase: vi.fn(async () => []),
  validateDeckRaw: vi.fn(async () => ({ valid: true, errors: [], warnings: [] })),
}));
vi.mock('@/api/digimonCardApi', () => ({
  searchCards: vi.fn(async () => []),
  getCardById: vi.fn(async () => null),
}));

const mockCurveResponse: CurveResponse = {
  curve: {
    deck_size: 50,
    egg_count: 4,
    counts: { lv3: 12, lv4: 10, lv5: 8, lv6: 6, lv7: 2, digimon: 38, tamer: 6, option: 6, ace: 0 },
    mean_play_cost: 5.2,
    mean_evo_cost: 2.1,
    lv3_to_lv4_ratio: 1.2,
    lv4_to_lv5_ratio: 1.25,
    p_lv3_open: 0.76,
    p_lv3_mull: 0.94,
    p_egg_matched_lv3_mull: 0.91,
    p_t1_play_mull: 0.96,
    p_brick_mull: 0.04,
    p_top_heavy_open: 0.12,
    p_tamer_by_t2: 0.61,
    p_option_color_live: 1.0,
    p_lv3_and_legal_lv4_t2: 0.71,
    p_lv3_lv4_lv5_chain_t3: 0.54,
    p_lv6_by_t4: 0.72,
    evo_dead_end_rate: 0.0,
    searcher_count: 4,
    mean_searcher_hit_rate: 0.88,
    worst_searcher_whiff_rate: 0.12,
    mean_double_hit_rate: 0.25,
    security_bomb_density: 0.2,
    floodgate_and_removal_density: 0.14,
    searcher_details: [
      {
        card_id: 'P-035',
        copies: 4,
        reveal_k: 4,
        hits_in_deck: 32,
        whiff_rate: 0.12,
        double_hit_rate: null,
        clause_summary: 'red Digimon',
      },
    ],
  },
  vector: new Array(32).fill(0),
  swap_previews: [],
};

const mockFieldSnapshot: MetaFieldSnapshot = {
  schema_version: 'architect-meta-field-v1',
  source: 'digilab',
  store_name: 'The Card Haven',
  store_id: 7,
  since_date: null,
  generated_at: '2026-11-28T00:00:00Z',
  params: {},
  opponents: [
    {
      archetype: 'Rocks',
      weight: 0.65,
      raw_attendance_share: 0.55,
      threat_adjusted_share: 0.65,
      walkin_share: 0.1,
      meta_velocity: 0.08,
      list_variance: 0.12,
      deck_pool: [
        {
          deck_id: 'd1',
          cards: ['BT1-010'],
          weight: 1.0,
          source: 'digilab',
          fallback_tier: 'tier_a_local',
          player_name: 'Alex',
        },
      ],
      contributors: [
        {
          player_name: 'Alex',
          attendance_prob: 0.85,
          archetype_prob: 0.9,
          threat_multiplier: 1.15,
          effective_weight: 0.65,
          is_override: false,
        },
      ],
    },
    {
      archetype: 'Medusamon',
      weight: 0.35,
      raw_attendance_share: 0.35,
      threat_adjusted_share: 0.35,
      walkin_share: 0.05,
      meta_velocity: -0.04,
      list_variance: 0.05,
      deck_pool: [],
      contributors: [],
    },
  ],
  coverage: {
    total_raw_weight: 1.0,
    covered_weight: 1.0,
    dropped_meta_share: 0.0,
    exact_local_share: 1.0,
    fallback_substitutions: [],
    dropped_archetypes: [],
  },
};

const mockEvalReport: DeckEvalReport = {
  weighted_wr: 0.58,
  weighted_wr_se: 0.06,
  games_played: 20,
  pilot_id: 'greedy',
  critic_calibrated: null,
  value_diagnostics_trusted: false,
  seed: 42,
  matchups: {
    Rocks: {
      archetype: 'Rocks',
      weight: 0.65,
      wins: 6,
      losses: 7,
      draws: 0,
      wr: 0.462,
      loss_mass: 0.35,
      wr_first: 0.5,
      wr_second: 0.42,
      avg_turns_win: 7.5,
      avg_turns_loss: 6.8,
      avg_sec_margin: -0.5,
      avg_opp_sec_on_loss: 2.0,
      brick_rate: 0.15,
      avg_v0: null,
      avg_min_dv: null,
      avg_min_dv_turn: null,
      opponent_pilot_id: 'greedy',
      opp_gameplay_signature: new Array(12).fill(0),
    },
  },
  cards: {
    'BT1-010': {
      card_id: 'BT1-010',
      copies: 4,
      games: 20,
      games_seen_in_hand: 16,
      seen_in_hand_rate: 0.8,
      opportunities: 20,
      choices: 12,
      play_conversion: 0.6,
      dead_in_hand_rate: 0.4,
      gih_wr_delta: -0.05,
      entered_wr_delta: 0.02,
      avg_first_entry_turn: 2.5,
      avg_memory_paid: 3.0,
      mean_dv_on_draw: null,
      mean_dv_on_play: null,
    },
  },
};

const mockListStores = vi.fn(async () => ({
  digilab_available: true,
  stores: [
    {
      store_id: 7,
      name: 'The Card Haven',
      city: 'Dallas',
      state: 'TX',
      scene_id: 1,
      tournament_count: 14,
    },
  ],
}));
const mockBuildMetaField = vi.fn(async () => mockFieldSnapshot);
const mockComputeCurve = vi.fn(async () => mockCurveResponse);
const mockListPilots = vi.fn(async () => [
  { id: 'greedy', label: 'Greedy Heuristic (Built-in)', kind: 'builtin' },
]);
const mockStartEvaluateJob = vi.fn(
  async (): Promise<JobStatusResponse> => ({
    job_id: 'job-1',
    kind: 'evaluate',
    status: 'running',
    games_completed: 5,
    games_total: 20,
    current_archetype: 'Rocks',
    created_at: 1,
    updated_at: 2,
    error: null,
    result: null,
  }),
);
const mockGetJobStatus = vi.fn(
  async (): Promise<JobStatusResponse> => ({
    job_id: 'job-1',
    kind: 'evaluate',
    status: 'completed',
    games_completed: 20,
    games_total: 20,
    current_archetype: 'Rocks',
    created_at: 1,
    updated_at: 3,
    error: null,
    result: mockEvalReport,
  }),
);
const mockCancelJob = vi.fn(
  async (): Promise<JobStatusResponse> => ({
    job_id: 'job-1',
    kind: 'evaluate',
    status: 'cancelled',
    games_completed: 5,
    games_total: 20,
    current_archetype: 'Rocks',
    created_at: 1,
    updated_at: 3,
    error: null,
    result: null,
  }),
);

const mockProposeSwaps = vi.fn(async () => ({
  baseline_predicted_wr: 0.54,
  baseline_curve: mockCurveResponse.curve,
  plans: [
    {
      plan_id: 'plan_1',
      source: 'hybrid',
      swaps: [{ step: 1, removed: 'BT1-010', added: 'BT1-025' }],
      resulting_main_deck: ['BT1-010', 'BT1-010', 'BT1-010', 'BT1-025'],
      predicted_wr: 0.61,
      predicted_wr_delta: 0.07,
      predicted_uncertainty: 0.02,
      curve_after: {
        ...mockCurveResponse.curve,
        p_lv3_mull: 0.91,
        p_brick_mull: 0.05,
      },
      top_matchup_deltas: [
        { archetype: 'Rocks', weight: 0.65, wr_before: 0.55, wr_after: 0.66, delta: 0.11 },
      ],
      rationale_tags: ['anti-swarm', 'curve-safe'],
    },
  ],
  elapsed_ms: 42.5,
}));

const mockStartVerifyJob = vi.fn(
  async (): Promise<JobStatusResponse> => ({
    job_id: 'verify-1',
    kind: 'verify',
    status: 'completed',
    games_completed: 20,
    games_total: 20,
    current_archetype: 'Rocks',
    created_at: 1,
    updated_at: 2,
    error: null,
    result: null,
  }),
);

vi.mock('@/api/architectApi', () => ({
  listStores: () => mockListStores(),
  buildMetaField: () => mockBuildMetaField(),
  computeCurve: () => mockComputeCurve(),
  listPilots: () => mockListPilots(),
  startEvaluateJob: () => mockStartEvaluateJob(),
  getJobStatus: () => mockGetJobStatus(),
  cancelJob: () => mockCancelJob(),
  proposeSwaps: () => mockProposeSwaps(),
  startVerifyJob: () => mockStartVerifyJob(),
}));

const saveBuilderDeck = vi.fn(async () => ({ id: 'saved-x' }));
vi.mock('@/features/deck-builder/deckBuilderAdapter', () => ({
  getBuilderDeck: vi.fn(async () => ({ id: 'd', name: 'D', main_deck: [], egg_deck: [] })),
  saveBuilderDeck: () => saveBuilderDeck(),
}));

import { DeckBuilderWorkbench } from './DeckBuilderPage';

function renderEmbedded(props: Partial<Parameters<typeof DeckBuilderWorkbench>[0]> = {}) {
  return render(
    <MemoryRouter>
      <DeckBuilderWorkbench embedded initialDeckId={null} onClose={vi.fn()} onSaved={vi.fn()} {...props} />
    </MemoryRouter>,
  );
}

function renderFullPage() {
  return render(
    <MemoryRouter>
      <DeckBuilderWorkbench />
    </MemoryRouter>,
  );
}

beforeEach(() => {
  saveBuilderDeck.mockClear();
  mockListStores.mockClear();
  mockBuildMetaField.mockClear();
  mockComputeCurve.mockClear();
  mockListPilots.mockClear();
  mockStartEvaluateJob.mockClear();
  mockGetJobStatus.mockClear();
  mockCancelJob.mockClear();
  mockProposeSwaps.mockClear();
  mockStartVerifyJob.mockClear();
  useDeckBuilderStore.getState().clearDeck();
  useArchitectStore.getState().resetArchitectState();
  useArchitectStore.setState({ stores: [], digilabAvailable: null, pilots: [] });
});

describe('DeckBuilderWorkbench embedded mode', () => {
  it('shows overlay chrome (CANCEL) instead of page navigation (HOME/LIBRARY/QUIT)', () => {
    renderEmbedded();
    expect(screen.getByRole('button', { name: '← CANCEL' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'DONE' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'HOME' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'LIBRARY' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'QUIT' })).toBeNull();
    // Architect controls stay hidden in embedded pre-queue overlay mode
    expect(screen.queryByRole('button', { name: 'TUNE FOR META' })).toBeNull();
    expect(screen.queryByTestId('architect-curve-strip')).toBeNull();
  });

  it('saving invokes onSaved with the persisted id instead of navigating', async () => {
    const onSaved = vi.fn();
    renderEmbedded({ onSaved });
    // SAVE is gated on isDirty; mark dirty and wait for the re-render to enable it
    // before clicking (clicking a disabled button is a no-op).
    useDeckBuilderStore.setState({ isDirty: true });
    await waitFor(() => expect(screen.getByRole('button', { name: 'SAVE' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: 'SAVE' }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledWith('saved-x'));
    expect(saveBuilderDeck).toHaveBeenCalledTimes(1);
  });
});

import type { DigimonCardData } from '@/types/cards';

function makeMockCard(overrides: Partial<DigimonCardData> = {}): DigimonCardData {
  return {
    cardnumber: 'BT1-010',
    name: 'Agumon',
    type: 'Digimon',
    color: 'Red',
    stage: 'Rookie',
    digi_type: 'Reptile',
    attribute: 'Vaccine',
    level: '3',
    play_cost: '3',
    evolution_cost: '0',
    cardrarity: 'R',
    artist: '',
    dp: '2000',
    maineffect: '',
    soureeffect: '',
    set_name: 'BT01',
    card_sets: ['BT01'],
    image_url: '',
    ...overrides,
  };
}

describe('DeckBuilderWorkbench Architect v2 Phase 4a', () => {
  it('computes live hypergeometric curve strip and toggles per-card lock pins', async () => {
    useDeckBuilderStore.getState().loadDeck(
      'deck-1',
      'Red Test',
      [
        {
          cardId: 'BT1-010',
          count: 4,
          isAltArt: false,
          cardData: makeMockCard(),
        },
      ],
      [],
    );

    renderFullPage();

    expect(screen.getByTestId('architect-curve-strip')).toBeInTheDocument();
    await waitFor(() => expect(mockComputeCurve).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.getByText('94.0%')).toBeInTheDocument());

    // Open Architect drawer -> lock pin appears on main deck row
    fireEvent.click(screen.getByRole('button', { name: 'TUNE FOR META' }));
    expect(screen.getByTestId('architect-drawer')).toBeInTheDocument();

    const lockBtn = screen.getByRole('button', { name: 'Lock Agumon' });
    fireEvent.click(lockBtn);
    expect(useArchitectStore.getState().cardConstraints['BT1-010']?.locked).toBe(true);
    expect(screen.getByRole('button', { name: 'Unlock Agumon' })).toBeInTheDocument();
  });

  it('builds a local meta field, edits Monday roster, and runs async pilot diagnostics', async () => {
    useDeckBuilderStore.getState().loadDeck(
      'deck-1',
      'Red Test',
      [
        {
          cardId: 'BT1-010',
          count: 4,
          isAltArt: false,
          cardData: makeMockCard(),
        },
      ],
      [],
    );

    renderFullPage();
    fireEvent.click(screen.getByRole('button', { name: 'TUNE FOR META' }));

    await waitFor(() => expect(mockListStores).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(mockListPilots).toHaveBeenCalledTimes(1));

    // Build local meta field
    fireEvent.click(screen.getByRole('button', { name: 'BUILD META FIELD' }));
    await waitFor(() => expect(mockBuildMetaField).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.getByText('Rocks')).toBeInTheDocument());
    expect(screen.getByText('65.0%')).toBeInTheDocument();

    // Open Roster Override modal and confirm a player
    fireEvent.click(screen.getByRole('button', { name: /EDIT MONDAY ROSTER/i }));
    expect(screen.getByRole('dialog', { name: 'Edit Monday Roster' })).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('Confirmed player name'), {
      target: { value: 'Chris' },
    });
    fireEvent.change(screen.getByLabelText('Confirmed player archetype'), {
      target: { value: 'Imperialdramon' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'ADD' }));
    fireEvent.click(screen.getByRole('button', { name: /APPLY & REBUILD/i }));

    await waitFor(() => expect(mockBuildMetaField).toHaveBeenCalledTimes(2));

    // Switch to Tab 2: Pilot Diagnostics & run eval
    fireEvent.click(screen.getByRole('tab', { name: /2\. PILOT DIAG/i }));
    fireEvent.click(screen.getByRole('button', { name: 'RUN PILOT DIAGNOSTICS' }));

    await waitFor(() => expect(mockStartEvaluateJob).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(mockGetJobStatus).toHaveBeenCalled(), { timeout: 2500 });
    await waitFor(() => expect(screen.getAllByText('58.0%').length).toBeGreaterThanOrEqual(2), {
      timeout: 2500,
    });
    expect(screen.getByText('MATCHUP LOSS MASS (BIGGEST TOURNAMENT PAIN FIRST)')).toBeInTheDocument();
    expect(screen.getByText('CARD TELEMETRY (CLICK TO INSPECT)')).toBeInTheDocument();
  });

  it('proposes swaps in Tab 3, previews diff overlay & curve deltas, applies plan, and undoes cleanly', async () => {
    useDeckBuilderStore.getState().loadDeck(
      'deck-1',
      'Red Test',
      [
        {
          cardId: 'BT1-010',
          count: 4,
          isAltArt: false,
          cardData: makeMockCard(),
        },
      ],
      [],
    );

    renderFullPage();
    fireEvent.click(screen.getByRole('button', { name: 'TUNE FOR META' }));
    await waitFor(() => expect(mockListStores).toHaveBeenCalledTimes(1));

    // Build meta field first
    fireEvent.click(screen.getByRole('button', { name: 'BUILD META FIELD' }));
    await waitFor(() => expect(mockBuildMetaField).toHaveBeenCalledTimes(1));

    // Switch to Tab 3: Proposals
    fireEvent.click(screen.getByRole('tab', { name: /3\. PROPOSALS/i }));
    fireEvent.click(screen.getByRole('button', { name: 'PROPOSE SWAPS' }));

    await waitFor(() => expect(mockProposeSwaps).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.getByText('hybrid')).toBeInTheDocument());

    // Toggle PREVIEW DIFF -> diff badge (-1 on BT1-010) and ghost row (+1 BT1-025) appear
    fireEvent.click(screen.getByRole('button', { name: 'PREVIEW DIFF' }));
    expect(screen.getByLabelText('Swap diff -1')).toBeInTheDocument();
    expect(screen.getByLabelText('Proposed additions')).toBeInTheDocument();

    // Apply plan -> mainDeck updates to 3x BT1-010 + 1x BT1-025 and marks dirty
    fireEvent.click(screen.getByRole('button', { name: 'APPLY PLAN' }));
    await waitFor(() => {
      const main = useDeckBuilderStore.getState().mainDeck;
      const c10 = main.find((e) => e.cardId === 'BT1-010')?.count ?? 0;
      const c25 = main.find((e) => e.cardId === 'BT1-025')?.count ?? 0;
      expect(c10).toBe(3);
      expect(c25).toBe(1);
    });
    expect(useDeckBuilderStore.getState().isDirty).toBe(true);

    // Undo applied plan -> restores 4x BT1-010
    fireEvent.click(screen.getByRole('button', { name: 'UNDO APPLIED PLAN' }));
    await waitFor(() => {
      const main = useDeckBuilderStore.getState().mainDeck;
      expect(main.find((e) => e.cardId === 'BT1-010')?.count).toBe(4);
      expect(main.find((e) => e.cardId === 'BT1-025')).toBeUndefined();
    });
  });
});
