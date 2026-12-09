import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';

const navigateMock = vi.fn();
vi.mock('react-router-dom', async () => {
  const actual = await vi.importActual<typeof import('react-router-dom')>('react-router-dom');
  return {
    ...actual,
    useNavigate: () => navigateMock,
  };
});

const createGameMock = vi.fn();
vi.mock('@/api/gameApi', () => ({
  createGame: (...args: unknown[]) => createGameMock(...args),
}));

vi.mock('@/wasm/inferClient', async () => {
  const actual = await vi.importActual<typeof import('@/wasm/inferClient')>('@/wasm/inferClient');
  return {
    ...actual,
    fetchInferHealth: vi.fn().mockResolvedValue({
      status: 'ok',
      models_loaded: 1,
      action_space_size: 2192,
      action_schema_version: 2,
    }),
    fetchPrivateModels: vi.fn().mockResolvedValue([
      {
        id: 'medusamon-entity-v3',
        name: 'Medusamon Entity v3',
        model_type: 'entity_lstm',
        has_value_head: true,
        observation_profile: 'standard_v3',
        tensor_version: 3,
        feature_schema_version: 'v3',
        tensor_layout_hash: 'abc123',
        tensor_size: 5890,
        action_space_size: 2192,
        action_schema_version: 2,
        num_layers: 1,
        hidden_size: 192,
        deck_name: 'Medusamon Meta',
        archetype: 'Medusamon',
        starter_deck: 'starter_st1_gaia_red',
        notes: 'Private server model.',
      },
    ]),
  };
});

vi.mock('@/wasm/wasmEngineClient', async () => {
  const actual = await vi.importActual<typeof import('@/wasm/wasmEngineClient')>(
    '@/wasm/wasmEngineClient',
  );
  return {
    ...actual,
    callWasmWorker: vi.fn().mockImplementation(async (op: string) => {
      if (op === 'contracts') {
        return {
          default_profile: 'standard_v3',
          action_space_size: 2192,
          action_schema_version: 2,
          profiles: [
            {
              observation_profile: 'standard_v3',
              tensor_version: 3,
              feature_schema_version: 'v3',
              tensor_size: 5890,
              tensor_layout_hash: 'abc123',
              action_space_size: 2192,
              action_schema_version: 2,
            },
          ],
        };
      }
      return { is_valid: true, errors: [], warnings: [] };
    }),
  };
});

import { WasmPlayPage } from './WasmPlayPage';

beforeEach(() => {
  localStorage.clear();
  navigateMock.mockReset();
  createGameMock.mockReset().mockResolvedValue({
    game_id: 'wasm-game-1',
    seed: '42',
    state: {
      turnCount: 1,
      currentPhase: 17,
      currentPlayer: 1,
      memoryGauge: 0,
      isGameOver: false,
      winner: null,
      player1: {
        id: 1,
        memory: 0,
        handCount: 5,
        handIds: [],
        handCards: [],
        securityCount: 0,
        securityIds: [],
        securityFaceUp: [],
        deckCount: 45,
        eggDeckCount: 4,
        battleAreaCount: 0,
        battleArea: [],
        breedingArea: null,
        trashIds: [],
      },
      player2: {
        id: 2,
        memory: 0,
        handCount: 5,
        handIds: [],
        handCards: [],
        securityCount: 0,
        securityIds: [],
        securityFaceUp: [],
        deckCount: 45,
        eggDeckCount: 4,
        battleAreaCount: 0,
        battleArea: [],
        breedingArea: null,
        trashIds: [],
      },
      revealedCards: [],
      pendingSelection: null,
      pendingAttack: null,
    },
    action_mask: new Array(2192).fill(0),
    logs: [],
    events: [],
    player_labels: { 1: 'YOU', 2: 'Medusamon Entity v3' },
    agent_pending: false,
  });
});

describe('WasmPlayPage', () => {
  it('renders starter decks + hosted private models and launches a trained-AI match', async () => {
    render(
      <MemoryRouter>
        <WasmPlayPage />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText('WASM Engine Ready')).toBeInTheDocument();
      expect(screen.getByText('Medusamon Entity v3')).toBeInTheDocument();
    });

    expect(screen.getByText(/Server-Side Private Weights/i)).toBeInTheDocument();
    expect(screen.getByText('Starter Deck Gaia Red')).toBeInTheDocument();

    const launchBtn = screen.getByRole('button', { name: /Launch vs Medusamon Entity v3/i });
    fireEvent.click(launchBtn);

    await waitFor(() => {
      expect(createGameMock).toHaveBeenCalledTimes(1);
    });
    const args = createGameMock.mock.calls[0]?.[0] as Record<string, unknown>;
    expect(args.player_kinds).toEqual(['human', 'trained']);
    expect(args.player_model_ids).toEqual([null, 'medusamon-entity-v3']);
    expect(navigateMock).toHaveBeenCalledWith('/game/wasm-game-1');
  });
});
