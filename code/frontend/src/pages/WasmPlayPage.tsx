/**
 * Split-WASM Web Arena Launchpad — Aegis-inspired tactical play screen.
 *
 * - Zero login required: guest decks persist in localStorage alongside the
 *   built-in ST1–ST6 starter decks, validated locally in WebAssembly.
 * - Full rules engine runs in a browser Web Worker (`digimon-engine-wasm`).
 * - Private ONNX models stay on `digimon-infer-server`; the browser lists
 *   public metadata via `GET /v1/models` and evaluates turns via `POST /v1/infer`
 *   without ever downloading model weights.
 */

import { useCallback, useEffect, useMemo, useState } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import * as deckApi from '@/api/deckApi';
import * as gameApi from '@/api/gameApi';
import * as browserDeckStore from '@/storage/browserDeckStore';
import { useGameStore } from '@/stores/gameStore';
import { useUiStore, type BotSpeed } from '@/stores/uiStore';
import { getCardImageUrl } from '@/utils/cardImages';
import {
  fetchInferHealth,
  fetchPrivateModels,
  getInferApiUrl,
  setInferApiUrl,
  type InferHealth,
  type PrivateModelInfo,
} from '@/wasm/inferClient';
import {
  callWasmWorker,
  registerPrivateModels,
  syncInferConfig,
} from '@/wasm/wasmEngineClient';
import type { DeckSummary } from '@/types/deck';
import './WasmPlayPage.css';

interface EngineContractProfile {
  observation_profile: string;
  tensor_version: number;
  feature_schema_version: string;
  tensor_size: number;
  tensor_layout_hash: string;
  action_space_size: number;
  action_schema_version: number;
}

interface EngineContracts {
  default_profile: string;
  action_space_size: number;
  action_schema_version: number;
  profiles: EngineContractProfile[];
}

const GREEDY_OPPONENT_ID = '__greedy__';

const ARCH_LABELS: Record<string, string> = {
  entity_lstm: 'ENTITY · LSTM',
  lstm: 'RECURRENT · LSTM',
  mlp: 'FEEDFORWARD · MLP',
};

const SPEED_OPTIONS: { value: BotSpeed; label: string }[] = [
  { value: 'normal', label: 'Normal' },
  { value: 'fast', label: 'Fast' },
  { value: 'instant', label: 'Instant' },
];

function isModelCompatible(
  model: PrivateModelInfo,
  contracts: EngineContracts | null,
): boolean {
  if (!contracts) return true;
  return contracts.profiles.some(
    (p) =>
      p.observation_profile === model.observation_profile &&
      p.tensor_version === model.tensor_version &&
      p.feature_schema_version === model.feature_schema_version &&
      p.tensor_size === model.tensor_size &&
      p.tensor_layout_hash === model.tensor_layout_hash &&
      p.action_space_size === model.action_space_size &&
      p.action_schema_version === model.action_schema_version,
  );
}

export function WasmPlayPage() {
  const navigate = useNavigate();
  const gameStore = useGameStore();
  const botSpeed = useUiStore((s) => s.botSpeed);
  const setBotSpeed = useUiStore((s) => s.setBotSpeed);

  const [wasmReady, setWasmReady] = useState(false);
  const [wasmError, setWasmError] = useState<string | null>(null);
  const [contracts, setContracts] = useState<EngineContracts | null>(null);

  const [inferUrlInput, setInferUrlInput] = useState(() => getInferApiUrl());
  const [serverSettingsOpen, setServerSettingsOpen] = useState(false);
  const [inferHealth, setInferHealth] = useState<InferHealth | null>(null);
  const [inferError, setInferError] = useState<string | null>(null);
  const [models, setModels] = useState<PrivateModelInfo[]>([]);
  const [loadingModels, setLoadingModels] = useState(true);

  const [decks, setDecks] = useState<DeckSummary[]>([]);
  const [selectedDeckId, setSelectedDeckId] = useState<string>('');
  const [selectedOpponentId, setSelectedOpponentId] = useState<string>(GREEDY_OPPONENT_ID);
  const [opponentDeckId, setOpponentDeckId] = useState<string>('');
  const [seedInput, setSeedInput] = useState('');
  const [launching, setLaunching] = useState(false);
  const [launchError, setLaunchError] = useState<string | null>(null);

  // Quick deck import drawer state
  const [importOpen, setImportOpen] = useState(false);
  const [importName, setImportName] = useState('');
  const [importText, setImportText] = useState('');
  const [importBusy, setImportBusy] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);

  const refreshDecks = useCallback(async () => {
    const list = await browserDeckStore.listDecks();
    setDecks(list);
    setSelectedDeckId((prev) => {
      if (prev && list.some((d) => d.id === prev)) return prev;
      const firstValid = list.find((d) => d.is_valid) ?? list[0];
      return firstValid?.id ?? '';
    });
    setOpponentDeckId((prev) => {
      if (prev && list.some((d) => d.id === prev)) return prev;
      const second = list.find((d) => d.is_valid && d.id !== list[0]?.id) ?? list[0];
      return second?.id ?? '';
    });
  }, []);

  const refreshInferenceServer = useCallback(async (urlOverride?: string) => {
    const targetUrl = (urlOverride ?? getInferApiUrl()).trim();
    setLoadingModels(true);
    setInferError(null);
    try {
      const [health, list] = await Promise.all([
        fetchInferHealth(targetUrl),
        fetchPrivateModels(targetUrl),
      ]);
      setInferHealth(health);
      setModels(list);
      registerPrivateModels(list);
      // Auto-select the first compatible hosted model if none selected yet.
      setSelectedOpponentId((prev) => {
        if (prev !== GREEDY_OPPONENT_ID && list.some((m) => m.id === prev)) {
          return prev;
        }
        return list[0]?.id ?? GREEDY_OPPONENT_ID;
      });
    } catch (err) {
      setInferHealth(null);
      setModels([]);
      registerPrivateModels([]);
      setInferError(
        err instanceof Error ? err.message : 'Unable to reach private inference server',
      );
      setSelectedOpponentId(GREEDY_OPPONENT_ID);
    } finally {
      setLoadingModels(false);
    }
  }, []);

  useEffect(() => {
    let active = true;
    void refreshDecks();
    void refreshInferenceServer();

    void callWasmWorker<EngineContracts>('contracts')
      .then((c) => {
        if (!active) return;
        setContracts(c);
        setWasmReady(true);
        setWasmError(null);
      })
      .catch((err) => {
        if (!active) return;
        setWasmReady(false);
        setWasmError(err instanceof Error ? err.message : String(err));
      });

    return () => {
      active = false;
    };
  }, [refreshDecks, refreshInferenceServer]);

  const selectedModel = useMemo(
    () => models.find((m) => m.id === selectedOpponentId) ?? null,
    [models, selectedOpponentId],
  );

  // If the chosen private model specifies a starter_deck slug, prefer that deck
  // for the AI opponent automatically (the player can still override it).
  useEffect(() => {
    if (!selectedModel?.starter_deck) return;
    const match = decks.find(
      (d) =>
        d.id === selectedModel.starter_deck ||
        d.meta_archetype?.toLowerCase() === selectedModel.starter_deck?.toLowerCase(),
    );
    if (match) setOpponentDeckId(match.id);
  }, [selectedModel, decks]);

  const handleSaveInferUrl = async () => {
    setInferApiUrl(inferUrlInput);
    await syncInferConfig();
    setServerSettingsOpen(false);
    await refreshInferenceServer(inferUrlInput);
  };

  const handleQuickImport = async () => {
    if (!importText.trim()) {
      setImportError('Paste a TTS JSON or digimoncard.io deck list.');
      return;
    }
    setImportBusy(true);
    setImportError(null);
    try {
      const parsed = await deckApi.parseDeck(importText);
      const saved = await browserDeckStore.putDeck({
        name: importName.trim() || `Imported Deck ${new Date().toLocaleTimeString()}`,
        game_mode: 'standard',
        main_deck: parsed.main_deck,
        egg_deck: parsed.egg_deck,
      });
      await refreshDecks();
      setSelectedDeckId(saved.id);
      setImportOpen(false);
      setImportName('');
      setImportText('');
    } catch (err) {
      setImportError(err instanceof Error ? err.message : String(err));
    } finally {
      setImportBusy(false);
    }
  };

  const handleLaunchMatch = async () => {
    if (!selectedDeckId) {
      setLaunchError('Select a deck first.');
      return;
    }
    setLaunching(true);
    setLaunchError(null);
    try {
      const userDeck = await browserDeckStore.getDeck(selectedDeckId);
      const deck1 = [...userDeck.egg_deck, ...userDeck.main_deck];

      let deck2: string[];
      if (selectedModel?.deck_cards && selectedModel.deck_cards.length > 0) {
        deck2 = selectedModel.deck_cards;
      } else {
        const oppDeck = await browserDeckStore.getDeck(opponentDeckId || selectedDeckId);
        deck2 = [...oppDeck.egg_deck, ...oppDeck.main_deck];
      }

      const isTrained = Boolean(selectedModel);
      const paced = botSpeed !== 'instant';

      const resp = await gameApi.createGame({
        deck1,
        deck2,
        player_kinds: ['human', isTrained ? 'trained' : 'greedy'],
        player_model_ids: [null, selectedModel ? selectedModel.id : null],
        seed: seedInput.trim() || null,
        paced,
      });

      gameStore.reset();
      gameStore.setGameId(resp.game_id);
      gameStore.setGameState(resp.state);
      gameStore.setActionMask(resp.action_mask);
      gameStore.setGameSeed(resp.seed ?? null);
      gameStore.setPlayerLabels(
        resp.player_labels ?? {
          1: 'YOU',
          2: selectedModel ? selectedModel.name : 'Greedy Bot',
        },
      );
      gameStore.setAgentPending(resp.agent_pending ?? false);
      navigate(`/game/${resp.game_id}`);
    } catch (err) {
      setLaunchError(err instanceof Error ? err.message : String(err));
    } finally {
      setLaunching(false);
    }
  };

  const userDecks = useMemo(() => decks.filter((d) => !d.is_builtin), [decks]);
  const starterDecks = useMemo(() => decks.filter((d) => d.is_builtin), [decks]);

  return (
    <div className="wasm-play">
      <header className="wasm-play__hero">
        <div className="wasm-play__hero-left">
          <div className="wasm-play__eyebrow">SPLIT-WASM TACTICAL SIMULATOR</div>
          <h1 className="wasm-play__title">Play vs Private AI</h1>
          <p className="wasm-play__subtitle">
            Full Rust rules engine executes locally in WebAssembly. Trained ONNX models stay
            locked on your inference server — only board tensors cross the wire.
          </p>
        </div>

        <div className="wasm-play__status-cluster">
          <div
            className={`wasm-status-pill ${wasmReady ? 'is-ready' : wasmError ? 'is-error' : ''}`}
            title={wasmError ?? 'digimon-engine-wasm Web Worker status'}
          >
            <span className="wasm-status-pill__dot" />
            <span>
              {wasmReady
                ? 'WASM Engine Ready'
                : wasmError
                  ? 'WASM Build Missing'
                  : 'Booting WASM…'}
            </span>
          </div>

          <button
            type="button"
            className={`wasm-status-pill wasm-status-pill--btn ${inferHealth ? 'is-ready' : 'is-warn'}`}
            onClick={() => setServerSettingsOpen((v) => !v)}
            title="Configure private ONNX inference server URL"
          >
            <span className="wasm-status-pill__dot" />
            <span>
              {inferHealth
                ? `Infer API · ${models.length} model${models.length === 1 ? '' : 's'}`
                : loadingModels
                  ? 'Connecting Infer API…'
                  : 'Infer API Offline (Greedy Ready)'}
            </span>
          </button>
        </div>
      </header>

      {wasmError && (
        <div className="wasm-banner wasm-banner--error" role="alert">
          <strong>WASM module not built yet:</strong> {wasmError}. Run{' '}
          <code>./scripts/build_wasm.sh</code> (or <code>npm run build:wasm-engine</code>) to
          compile <code>digimon-engine-wasm</code>.
        </div>
      )}

      {serverSettingsOpen && (
        <section className="wasm-server-drawer" aria-label="Inference server settings">
          <div className="wasm-server-drawer__field">
            <label htmlFor="infer-url-input">Private Inference Endpoint</label>
            <input
              id="infer-url-input"
              type="url"
              value={inferUrlInput}
              onChange={(e) => setInferUrlInput(e.target.value)}
              placeholder="https://infer.yourdomain.com"
            />
          </div>
          <div className="wasm-server-drawer__actions">
            <button
              type="button"
              className="wasm-btn wasm-btn--primary"
              onClick={() => void handleSaveInferUrl()}
            >
              Save &amp; Reconnect
            </button>
            <button
              type="button"
              className="wasm-btn"
              onClick={() => void refreshInferenceServer()}
            >
              Refresh Models
            </button>
            <button
              type="button"
              className="wasm-btn wasm-btn--ghost"
              onClick={() => setServerSettingsOpen(false)}
            >
              Close
            </button>
          </div>
          {inferError && <p className="wasm-server-drawer__err">{inferError}</p>}
        </section>
      )}

      <div className="wasm-play__grid">
        {/* ── Left Column: Player Deck Selection ──────────────────────── */}
        <section className="wasm-panel" aria-label="Select your deck">
          <div className="wasm-panel__head">
            <div>
              <h2>1. Your Deck</h2>
              <p>Guest decks are saved locally in your browser and validated by WASM.</p>
            </div>
            <div className="wasm-panel__head-actions">
              <button
                type="button"
                className="wasm-btn"
                onClick={() => setImportOpen((v) => !v)}
              >
                {importOpen ? 'Close Import' : 'Quick Import'}
              </button>
              <Link to="/deckbuilder" className="wasm-btn wasm-btn--ghost">
                Deck Builder →
              </Link>
            </div>
          </div>

          {importOpen && (
            <div className="wasm-import-box">
              <input
                type="text"
                className="wasm-input"
                placeholder="Deck name (optional)"
                value={importName}
                onChange={(e) => setImportName(e.target.value)}
              />
              <textarea
                className="wasm-textarea"
                rows={4}
                placeholder='Paste TTS JSON (["ST1-01", ...]) or digimoncard.io text list (4 Agumon ST1-03)...'
                value={importText}
                onChange={(e) => setImportText(e.target.value)}
              />
              {importError && <div className="wasm-inline-err">{importError}</div>}
              <div className="wasm-import-box__actions">
                <button
                  type="button"
                  className="wasm-btn wasm-btn--primary"
                  disabled={importBusy || !wasmReady}
                  onClick={() => void handleQuickImport()}
                >
                  {importBusy ? 'Parsing & Validating…' : 'Import & Save Deck'}
                </button>
              </div>
            </div>
          )}

          {userDecks.length > 0 && (
            <div className="wasm-deck-section">
              <div className="wasm-section-label">Your Saved Decks ({userDecks.length})</div>
              <div className="wasm-deck-grid">
                {userDecks.map((deck) => (
                  <DeckChoiceCard
                    key={deck.id}
                    deck={deck}
                    selected={selectedDeckId === deck.id}
                    onSelect={() => setSelectedDeckId(deck.id)}
                  />
                ))}
              </div>
            </div>
          )}

          <div className="wasm-deck-section">
            <div className="wasm-section-label">Built-In Starter Decks ({starterDecks.length})</div>
            <div className="wasm-deck-grid">
              {starterDecks.map((deck) => (
                <DeckChoiceCard
                  key={deck.id}
                  deck={deck}
                  selected={selectedDeckId === deck.id}
                  onSelect={() => setSelectedDeckId(deck.id)}
                />
              ))}
            </div>
          </div>
        </section>

        {/* ── Right Column: AI Opponent & Match Launch ────────────────── */}
        <section className="wasm-panel" aria-label="Select AI opponent">
          <div className="wasm-panel__head">
            <div>
              <h2>2. AI Opponent</h2>
              <p>Challenge hosted private ONNX models or the built-in offline Greedy Bot.</p>
            </div>
            <button
              type="button"
              className="wasm-btn wasm-btn--ghost"
              onClick={() => void refreshInferenceServer()}
              disabled={loadingModels}
            >
              {loadingModels ? 'Checking…' : '↻ Refresh'}
            </button>
          </div>

          <div className="wasm-model-list">
            {models.map((model) => {
              const compatible = isModelCompatible(model, contracts);
              const selected = selectedOpponentId === model.id;
              return (
                <button
                  key={model.id}
                  type="button"
                  disabled={!compatible}
                  onClick={() => setSelectedOpponentId(model.id)}
                  className={`wasm-model-card ${selected ? 'is-selected' : ''} ${!compatible ? 'is-incompatible' : ''}`}
                >
                  <div className="wasm-model-card__top">
                    <span className="wasm-model-card__name">{model.name}</span>
                    <span className="wasm-badge wasm-badge--accent">
                      {ARCH_LABELS[model.model_type] ?? model.model_type.toUpperCase()}
                    </span>
                  </div>
                  <div className="wasm-model-card__meta">
                    <span>Profile: {model.observation_profile}</span>
                    {model.has_value_head && <span>· Value Head</span>}
                    {model.archetype && <span>· {model.archetype}</span>}
                    {model.deck_name && <span>· Deck: {model.deck_name}</span>}
                  </div>
                  {model.notes && <div className="wasm-model-card__notes">{model.notes}</div>}
                  <div className="wasm-model-card__foot">
                    <span className="wasm-privacy-tag">🔒 Server-Side Private Weights</span>
                    {!compatible && (
                      <span className="wasm-incompat-tag">Contract Mismatch</span>
                    )}
                  </div>
                </button>
              );
            })}

            <button
              type="button"
              onClick={() => setSelectedOpponentId(GREEDY_OPPONENT_ID)}
              className={`wasm-model-card ${selectedOpponentId === GREEDY_OPPONENT_ID ? 'is-selected' : ''}`}
            >
              <div className="wasm-model-card__top">
                <span className="wasm-model-card__name">Greedy Heuristic Bot</span>
                <span className="wasm-badge">LOCAL · WASM</span>
              </div>
              <div className="wasm-model-card__meta">
                <span>Runs 100% offline in your browser · Zero network latency</span>
              </div>
            </button>
          </div>

          <div className="wasm-match-options">
            <div className="wasm-field">
              <label htmlFor="opp-deck-select">AI Opponent Deck</label>
              <select
                id="opp-deck-select"
                className="wasm-select"
                value={opponentDeckId}
                onChange={(e) => setOpponentDeckId(e.target.value)}
                disabled={Boolean(selectedModel?.deck_cards?.length)}
              >
                {selectedModel?.deck_cards?.length ? (
                  <option value="">
                    Model Fixed Deck ({selectedModel.deck_name ?? selectedModel.name})
                  </option>
                ) : (
                  decks.map((d) => (
                    <option key={d.id} value={d.id}>
                      {d.name} ({d.card_count} cards)
                    </option>
                  ))
                )}
              </select>
            </div>

            <div className="wasm-options-row">
              <div className="wasm-field">
                <label>AI Pace</label>
                <div className="wasm-seg" role="radiogroup" aria-label="AI animation pace">
                  {SPEED_OPTIONS.map((opt) => (
                    <button
                      key={opt.value}
                      type="button"
                      role="radio"
                      aria-checked={botSpeed === opt.value}
                      className={`wasm-seg__btn ${botSpeed === opt.value ? 'is-active' : ''}`}
                      onClick={() => setBotSpeed(opt.value)}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="wasm-field">
                <label htmlFor="wasm-seed-input">Match Seed (optional)</label>
                <input
                  id="wasm-seed-input"
                  type="text"
                  inputMode="numeric"
                  className="wasm-input"
                  placeholder="Random"
                  value={seedInput}
                  onChange={(e) => setSeedInput(e.target.value)}
                />
              </div>
            </div>
          </div>

          {launchError && <div className="wasm-inline-err">{launchError}</div>}

          <button
            type="button"
            className="wasm-launch-btn"
            disabled={!wasmReady || launching || !selectedDeckId}
            onClick={() => void handleLaunchMatch()}
          >
            {launching
              ? 'Initializing Arena…'
              : selectedModel
                ? `Launch vs ${selectedModel.name}`
                : 'Launch vs Greedy Bot'}
          </button>
        </section>
      </div>
    </div>
  );
}

function DeckChoiceCard({
  deck,
  selected,
  onSelect,
}: {
  deck: DeckSummary;
  selected: boolean;
  onSelect: () => void;
}) {
  const [imgFailed, setImgFailed] = useState(false);
  const iconId = deck.deck_icon_card_id;

  return (
    <button
      type="button"
      onClick={onSelect}
      className={`wasm-deck-card ${selected ? 'is-selected' : ''}`}
    >
      <div className="wasm-deck-card__art">
        {iconId && !imgFailed ? (
          <img
            src={getCardImageUrl(iconId)}
            alt=""
            loading="lazy"
            draggable={false}
            onError={() => setImgFailed(true)}
          />
        ) : (
          <span className="wasm-deck-card__initials">
            {deck.name.slice(0, 2).toUpperCase()}
          </span>
        )}
      </div>
      <div className="wasm-deck-card__info">
        <div className="wasm-deck-card__name">{deck.name}</div>
        <div className="wasm-deck-card__sub">
          <span>{deck.card_count} cards</span>
          <span className={`wasm-validity ${deck.is_valid ? 'is-valid' : 'is-draft'}`}>
            {deck.is_valid ? 'Legal' : 'Draft'}
          </span>
        </div>
      </div>
    </button>
  );
}
