import { useEffect, useMemo, useRef, useState } from 'react';
import {
  buildMetaField,
  cancelJob,
  getJobStatus,
  listPilots,
  listStores,
  startEvaluateJob,
  type MetaBuildRequest,
  type RosterOverride,
} from '@/api/architectApi';
import { deckEntriesToSlotArrays } from '@/features/deck-builder/deckBuilderView';
import { useArchitectStore } from '@/stores/architectStore';
import type { DeckEntry } from '@/types/deck';
import { RosterOverrideModal } from './RosterOverrideModal';

function pct(v: number): string {
  return `${(v * 100).toFixed(1)}%`;
}

function signedPct(v: number): string {
  const sign = v >= 0 ? '+' : '';
  return `${sign}${(v * 100).toFixed(1)}%`;
}

interface ArchitectDrawerProps {
  mainDeck: DeckEntry[];
  eggDeck: DeckEntry[];
  onFocusCard: (cardId: string) => void;
}

type CardSortKey = 'dead_in_hand_rate' | 'play_conversion' | 'gih_wr_delta' | 'seen_in_hand_rate';

export function ArchitectDrawer({ mainDeck, eggDeck, onFocusCard }: ArchitectDrawerProps) {
  const {
    drawerOpen,
    setDrawerOpen,
    activeTab,
    setActiveTab,
    stores,
    digilabAvailable,
    setStores,
    fieldSnapshot,
    fieldLoading,
    fieldError,
    setFieldSnapshot,
    setFieldLoading,
    rosterOverride,
    setRosterOverride,
    cardConstraints,
    pilots,
    setPilots,
    selectedPilotId,
    setSelectedPilotId,
    selectedOpponentPolicy,
    setSelectedOpponentPolicy,
    evalGames,
    setEvalGames,
    activeJob,
    setActiveJob,
    evalReport,
    evalError,
    setEvalReport,
  } = useArchitectStore();

  const [sourceMode, setSourceMode] = useState<'digilab' | 'deck_library' | 'custom'>('digilab');
  const [storeQuery, setStoreQuery] = useState('');
  const [selectedStoreId, setSelectedStoreId] = useState<number | ''>('');
  const [sinceDate, setSinceDate] = useState('');
  const [halfLifeDays, setHalfLifeDays] = useState(21);
  const [threatWeight, setThreatWeight] = useState(0.35);
  const [walkinPrior, setWalkinPrior] = useState(0.15);
  const [showRosterModal, setShowRosterModal] = useState(false);
  const [showCoverageDetails, setShowCoverageDetails] = useState(false);
  const [cardSort, setCardSort] = useState<CardSortKey>('dead_in_hand_rate');
  const [customJson, setCustomJson] = useState('');

  const pollTimerRef = useRef<number | null>(null);

  // Load DigiLab stores + pilot catalog on first drawer open.
  useEffect(() => {
    if (!drawerOpen) return;
    let cancelled = false;

    if (digilabAvailable === null) {
      listStores()
        .then((res) => {
          if (cancelled) return;
          setStores(res.stores, res.digilab_available);
          if (!res.digilab_available) {
            setSourceMode('deck_library');
          } else {
            const firstStore = res.stores[0];
            if (firstStore && selectedStoreId === '') {
              setSelectedStoreId(firstStore.store_id);
            }
          }
        })
        .catch(() => {
          if (!cancelled) {
            setStores([], false);
            setSourceMode('deck_library');
          }
        });
    }

    if (pilots.length === 0) {
      listPilots()
        .then((list) => {
          if (!cancelled) setPilots(list);
        })
        .catch(() => {
          if (!cancelled) {
            setPilots([
              { id: 'greedy', label: 'Greedy Heuristic', kind: 'heuristic' },
              { id: 'random', label: 'Random Legal', kind: 'heuristic' },
            ]);
          }
        });
    }

    return () => {
      cancelled = true;
    };
  }, [drawerOpen, digilabAvailable, pilots.length, selectedStoreId, setPilots, setStores]);

  // Poll active evaluation job until terminal.
  useEffect(() => {
    if (!activeJob) return;
    if (activeJob.status !== 'queued' && activeJob.status !== 'running') return;

    let cancelled = false;
    const jobId = activeJob.job_id;

    const poll = async () => {
      try {
        const next = await getJobStatus(jobId);
        if (cancelled) return;
        setActiveJob(next);
        if (next.status === 'completed' && next.result) {
          setEvalReport(next.result, null);
        } else if (next.status === 'failed') {
          setEvalReport(null, next.error ?? 'Evaluation failed');
        } else if (next.status === 'queued' || next.status === 'running') {
          pollTimerRef.current = window.setTimeout(poll, 600);
        }
      } catch (err) {
        if (!cancelled) {
          setEvalReport(null, err instanceof Error ? err.message : 'Failed to poll evaluation job');
        }
      }
    };

    pollTimerRef.current = window.setTimeout(poll, 450);

    return () => {
      cancelled = true;
      if (pollTimerRef.current !== null) {
        window.clearTimeout(pollTimerRef.current);
        pollTimerRef.current = null;
      }
    };
  }, [activeJob, setActiveJob, setEvalReport]);

  const filteredStores = useMemo(() => {
    const q = storeQuery.trim().toLowerCase();
    if (!q) return stores;
    return stores.filter(
      (s) =>
        s.name.toLowerCase().includes(q) ||
        s.city.toLowerCase().includes(q) ||
        s.state.toLowerCase().includes(q),
    );
  }, [stores, storeQuery]);

  const lockedCount = useMemo(
    () => Object.values(cardConstraints).filter((c) => c.locked).length,
    [cardConstraints],
  );

  const activeOverrideCount =
    rosterOverride.exclude_players.length +
    rosterOverride.confirm_players.length +
    (rosterOverride.walkin_prior !== null ? 1 : 0);

  const sortedMatchups = useMemo(() => {
    if (!evalReport) return [];
    return Object.values(evalReport.matchups).sort((a, b) => b.loss_mass - a.loss_mass);
  }, [evalReport]);

  const sortedCards = useMemo(() => {
    if (!evalReport) return [];
    const list = Object.values(evalReport.cards);
    return [...list].sort((a, b) => {
      if (cardSort === 'play_conversion' || cardSort === 'gih_wr_delta') {
        return a[cardSort] - b[cardSort]; // lowest first (underperformers)
      }
      return b[cardSort] - a[cardSort]; // highest first (deadest / most seen)
    });
  }, [evalReport, cardSort]);

  if (!drawerOpen) return null;

  const runBuildField = async (overrideToUse: RosterOverride = rosterOverride) => {
    setFieldLoading(true);
    try {
      const hasOverrides =
        overrideToUse.exclude_players.length > 0 ||
        overrideToUse.confirm_players.length > 0 ||
        Object.keys(overrideToUse.archetype_weight_overrides ?? {}).length > 0 ||
        overrideToUse.walkin_prior !== null;

      const req: MetaBuildRequest = {
        source: sourceMode,
        half_life_days: halfLifeDays,
        threat_weight: threatWeight,
        walkin_prior: walkinPrior,
        roster_override: hasOverrides ? overrideToUse : null,
      };

      if (sourceMode === 'digilab') {
        if (selectedStoreId !== '') {
          req.store_id = Number(selectedStoreId);
        } else if (storeQuery.trim()) {
          req.store_name = storeQuery.trim();
        }
        if (sinceDate.trim()) req.since_date = sinceDate.trim();
      } else if (sourceMode === 'custom') {
        try {
          const parsed = JSON.parse(customJson || '[]');
          req.custom_opponents = Array.isArray(parsed) ? parsed : [];
        } catch {
          setFieldSnapshot(null, 'Custom field must be valid JSON array of {archetype, weight, deck}.');
          return;
        }
      }

      const snap = await buildMetaField(req);
      setFieldSnapshot(snap, null);
    } catch (err) {
      setFieldSnapshot(
        null,
        err instanceof Error ? err.message : 'Failed to build meta field snapshot',
      );
    }
  };

  const handleApplyRoster = (nextOverride: RosterOverride) => {
    setRosterOverride(nextOverride);
    void runBuildField(nextOverride);
  };

  const handleStartEval = async () => {
    if (!fieldSnapshot) return;
    const mainSlots = deckEntriesToSlotArrays(mainDeck).ids;
    const eggSlots = deckEntriesToSlotArrays(eggDeck).ids;
    if (mainSlots.length === 0) {
      setEvalReport(null, 'Add cards to your main deck before running diagnostics.');
      return;
    }
    setEvalReport(null, null);
    try {
      const job = await startEvaluateJob({
        main_deck: mainSlots,
        egg_deck: eggSlots,
        field_snapshot: fieldSnapshot,
        pilot_id: selectedPilotId,
        opponent_policy: selectedOpponentPolicy,
        games: evalGames,
        seed: 42,
        collect_card_telemetry: true,
        adaptive_allocation: true,
      });
      setActiveJob(job);
    } catch (err) {
      setEvalReport(null, err instanceof Error ? err.message : 'Could not start evaluation job');
    }
  };

  const handleCancelJob = async () => {
    if (!activeJob) return;
    try {
      const updated = await cancelJob(activeJob.job_id);
      setActiveJob(updated);
    } catch {
      // Ignore cancel race if job already finished
    }
  };

  const jobRunning = activeJob?.status === 'queued' || activeJob?.status === 'running';
  const progressPct =
    activeJob && activeJob.games_total > 0
      ? Math.min(100, Math.round((activeJob.games_completed / activeJob.games_total) * 100))
      : 0;

  return (
    <aside className="arch-drawer" aria-label="Architect Meta Tuner" data-testid="architect-drawer">
      <header className="arch-drawer-head">
        <div>
          <span className="eyebrow">ARCHITECT V2 · PHASE 1</span>
          <h2>META TUNER &amp; DIAGNOSTICS</h2>
        </div>
        <button
          type="button"
          className="arch-close-btn"
          aria-label="Close Architect drawer"
          onClick={() => setDrawerOpen(false)}
        >
          ×
        </button>
      </header>

      <nav className="arch-tabs" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'meta'}
          className={activeTab === 'meta' ? 'on' : ''}
          onClick={() => setActiveTab('meta')}
        >
          1. LOCAL META
          {fieldSnapshot && <span className="badge">{fieldSnapshot.opponents.length}</span>}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'diagnostics'}
          className={activeTab === 'diagnostics' ? 'on' : ''}
          onClick={() => setActiveTab('diagnostics')}
        >
          2. PILOT DIAGNOSTICS
          {evalReport && <span className="badge">{pct(evalReport.weighted_wr)}</span>}
        </button>
      </nav>

      <div className="arch-drawer-body">
        {activeTab === 'meta' && (
          <div className="arch-tab-pane">
            <div className="arch-source-switch" role="group" aria-label="Meta field source">
              <button
                type="button"
                className={sourceMode === 'digilab' ? 'on' : ''}
                onClick={() => setSourceMode('digilab')}
              >
                DIGILAB STORE
              </button>
              <button
                type="button"
                className={sourceMode === 'deck_library' ? 'on' : ''}
                onClick={() => setSourceMode('deck_library')}
              >
                GLOBAL LIBRARY
              </button>
              <button
                type="button"
                className={sourceMode === 'custom' ? 'on' : ''}
                onClick={() => setSourceMode('custom')}
              >
                CUSTOM
              </button>
            </div>

            {sourceMode === 'digilab' && digilabAvailable === false && (
              <div className="arch-banner warn">
                <span>DigiLab database is offline or unconfigured on this server.</span>
                <button
                  type="button"
                  className="arch-link-btn"
                  onClick={() => setSourceMode('deck_library')}
                >
                  Use Global Library →
                </button>
              </div>
            )}

            {sourceMode === 'digilab' && (
              <div className="arch-form-block">
                <label className="arch-field">
                  <span>STORE SEARCH</span>
                  <input
                    type="text"
                    placeholder="Filter stores (e.g. Card Haven)..."
                    value={storeQuery}
                    onChange={(e) => setStoreQuery(e.target.value)}
                  />
                </label>
                {filteredStores.length > 0 && (
                  <label className="arch-field">
                    <span>SELECT STORE</span>
                    <select
                      aria-label="DigiLab store"
                      value={selectedStoreId}
                      onChange={(e) =>
                        setSelectedStoreId(e.target.value ? Number(e.target.value) : '')
                      }
                    >
                      <option value="">-- Choose Store --</option>
                      {filteredStores.map((s) => (
                        <option key={s.store_id} value={s.store_id}>
                          {s.name} ({s.city}, {s.state} · {s.tournament_count} ev)
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                <label className="arch-field">
                  <span>SINCE DATE (OPTIONAL)</span>
                  <input
                    type="date"
                    value={sinceDate}
                    onChange={(e) => setSinceDate(e.target.value)}
                  />
                </label>
                <div className="arch-sliders">
                  <label>
                    <span>RECENCY HALF-LIFE: <strong>{halfLifeDays}d</strong></span>
                    <input
                      type="range"
                      min={7}
                      max={90}
                      step={1}
                      value={halfLifeDays}
                      onChange={(e) => setHalfLifeDays(Number(e.target.value))}
                    />
                  </label>
                  <label>
                    <span>SWISS THREAT WEIGHT: <strong>{threatWeight.toFixed(2)}</strong></span>
                    <input
                      type="range"
                      min={0}
                      max={1}
                      step={0.05}
                      value={threatWeight}
                      onChange={(e) => setThreatWeight(Number(e.target.value))}
                    />
                  </label>
                  <label>
                    <span>WALK-IN PRIOR: <strong>{Math.round(walkinPrior * 100)}%</strong></span>
                    <input
                      type="range"
                      min={0}
                      max={0.5}
                      step={0.05}
                      value={walkinPrior}
                      onChange={(e) => setWalkinPrior(Number(e.target.value))}
                    />
                  </label>
                </div>
              </div>
            )}

            {sourceMode === 'custom' && (
              <div className="arch-form-block">
                <label className="arch-field">
                  <span>CUSTOM OPPONENTS JSON</span>
                  <textarea
                    rows={5}
                    placeholder='[{"archetype": "Rocks", "weight": 0.5, "deck": ["BT1-010", ...]}]'
                    value={customJson}
                    onChange={(e) => setCustomJson(e.target.value)}
                  />
                </label>
              </div>
            )}

            <div className="arch-actions-row">
              <button
                type="button"
                className="btn btn-primary"
                disabled={fieldLoading}
                onClick={() => void runBuildField()}
              >
                {fieldLoading ? 'BUILDING FIELD...' : 'BUILD META FIELD'}
              </button>
              <button
                type="button"
                className="btn btn-ghost"
                onClick={() => setShowRosterModal(true)}
              >
                EDIT MONDAY ROSTER
                {activeOverrideCount > 0 && ` (${activeOverrideCount})`}
              </button>
            </div>

            {lockedCount > 0 && (
              <div className="arch-meta-note">
                🔒 {lockedCount} card{lockedCount === 1 ? '' : 's'} locked in deck (click 🔒 on
                main-deck rows to toggle).
              </div>
            )}

            {fieldError && <div className="arch-banner bad">{fieldError}</div>}

            {fieldSnapshot && (
              <div className="arch-field-result">
                <div className="arch-section-title">
                  <span>{fieldSnapshot.store_name}</span>
                  <small>
                    {fieldSnapshot.opponents.length} archetypes ·{' '}
                    {pct(fieldSnapshot.coverage.exact_local_share)} exact local
                  </small>
                </div>

                {(fieldSnapshot.coverage.dropped_meta_share > 0 ||
                  fieldSnapshot.coverage.fallback_substitutions.length > 0) && (
                  <div className="arch-banner warn">
                    <div>
                      <strong>COVERAGE AUDIT:</strong>{' '}
                      {fieldSnapshot.coverage.fallback_substitutions.length} fallback sub(s),{' '}
                      {pct(fieldSnapshot.coverage.dropped_meta_share)} meta share dropped
                      (unimplemented cards).
                    </div>
                    <button
                      type="button"
                      className="arch-link-btn"
                      onClick={() => setShowCoverageDetails(!showCoverageDetails)}
                    >
                      {showCoverageDetails ? 'Hide details' : 'Show details'}
                    </button>
                  </div>
                )}

                {showCoverageDetails && (
                  <div className="arch-coverage-box">
                    {fieldSnapshot.coverage.fallback_substitutions.map((sub, i) => (
                      <div key={`sub-${i}`} className="arch-coverage-item">
                        <strong>{sub.archetype}</strong> ({sub.fallback_tier}): missing{' '}
                        {sub.missing_cards.join(', ')} → {sub.replacement_deck_id}
                      </div>
                    ))}
                    {fieldSnapshot.coverage.dropped_archetypes.map((d, i) => (
                      <div key={`drop-${i}`} className="arch-coverage-item bad">
                        <strong>{d.archetype}</strong> ({pct(d.raw_weight)}): {d.reason}
                      </div>
                    ))}
                  </div>
                )}

                <div className="arch-room-table">
                  {fieldSnapshot.opponents.map((opp) => (
                    <div key={opp.archetype} className="arch-room-row">
                      <div className="arch-room-main">
                        <span className="name">{opp.archetype}</span>
                        <span className="share">{pct(opp.weight)}</span>
                      </div>
                      <div className="arch-bar-track">
                        <div
                          className="arch-bar-fill"
                          style={{ width: `${Math.min(100, opp.weight * 100)}%` }}
                        />
                      </div>
                      <div className="arch-room-sub">
                        <span>{opp.deck_pool.length} list(s)</span>
                        <span>
                          {opp.contributors.length > 0
                            ? `${opp.contributors.length} regular(s)`
                            : 'Walk-in / Library'}
                        </span>
                        {opp.meta_velocity !== 0 && (
                          <span className={opp.meta_velocity > 0 ? 'good' : 'bad'}>
                            {opp.meta_velocity > 0 ? '↑' : '↓'} {signedPct(opp.meta_velocity)}
                          </span>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>
        )}

        {activeTab === 'diagnostics' && (
          <div className="arch-tab-pane">
            {!fieldSnapshot && (
              <div className="arch-banner warn">
                <span>Build a Local Meta field in Tab 1 first to evaluate your deck against it.</span>
                <button
                  type="button"
                  className="arch-link-btn"
                  onClick={() => setActiveTab('meta')}
                >
                  Go to Local Meta →
                </button>
              </div>
            )}

            <div className="arch-form-block">
              <label className="arch-field">
                <span>YOUR PILOT</span>
                <select
                  aria-label="Your pilot"
                  value={selectedPilotId}
                  onChange={(e) => setSelectedPilotId(e.target.value)}
                >
                  {pilots.map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.label}
                      {p.observation_profile ? ` [${p.observation_profile}]` : ''}
                      {p.critic_calibrated === false ? ' (uncalibrated critic)' : ''}
                    </option>
                  ))}
                </select>
              </label>

              <label className="arch-field">
                <span>OPPONENT PILOT</span>
                <select
                  aria-label="Opponent pilot"
                  value={selectedOpponentPolicy}
                  onChange={(e) => setSelectedOpponentPolicy(e.target.value)}
                >
                  <option value="auto">Auto (Specialist → Generalist → Greedy)</option>
                  {pilots.map((p) => (
                    <option key={`opp-${p.id}`} value={p.id}>
                      {p.label}
                    </option>
                  ))}
                </select>
              </label>

              <label className="arch-field">
                <span>EVALUATION GAMES (PAIRED CRN)</span>
                <select
                  aria-label="Evaluation games"
                  value={evalGames}
                  onChange={(e) => setEvalGames(Number(e.target.value))}
                >
                  <option value={20}>20 games (Quick smoke)</option>
                  <option value={50}>50 games (Standard)</option>
                  <option value={100}>100 games (High precision)</option>
                  <option value={200}>200 games (Deep audit)</option>
                </select>
              </label>
            </div>

            <div className="arch-actions-row">
              <button
                type="button"
                className="btn btn-primary"
                disabled={!fieldSnapshot || jobRunning || mainDeck.length === 0}
                onClick={() => void handleStartEval()}
              >
                {jobRunning ? 'RUNNING EVAL...' : 'RUN PILOT DIAGNOSTICS'}
              </button>
              {jobRunning && (
                <button type="button" className="btn btn-danger" onClick={() => void handleCancelJob()}>
                  CANCEL
                </button>
              )}
            </div>

            {activeJob && (jobRunning || activeJob.status === 'cancelled') && (
              <div className="arch-progress-box">
                <div className="arch-progress-head">
                  <span>
                    {activeJob.status.toUpperCase()}
                    {activeJob.current_archetype ? ` · vs ${activeJob.current_archetype}` : ''}
                  </span>
                  <span>
                    {activeJob.games_completed} / {activeJob.games_total} ({progressPct}%)
                  </span>
                </div>
                <div className="arch-bar-track">
                  <div className="arch-bar-fill" style={{ width: `${progressPct}%` }} />
                </div>
              </div>
            )}

            {evalError && <div className="arch-banner bad">{evalError}</div>}

            {evalReport && (
              <div className="arch-eval-results">
                <div className="arch-kpi-strip">
                  <div className="arch-kpi">
                    <span>WEIGHTED WR</span>
                    <strong>{pct(evalReport.weighted_wr)}</strong>
                    <small>± {pct(evalReport.weighted_wr_se)}</small>
                  </div>
                  <div className="arch-kpi">
                    <span>GAMES</span>
                    <strong>{evalReport.games_played}</strong>
                    <small>seed {evalReport.seed}</small>
                  </div>
                  <div className="arch-kpi">
                    <span>VALUE HEAD</span>
                    <strong>{evalReport.value_diagnostics_trusted ? 'CALIBRATED' : 'OFF'}</strong>
                    <small>
                      {evalReport.value_diagnostics_trusted ? 'Inline V(s_t)' : 'Outcome-only'}
                    </small>
                  </div>
                </div>

                <section className="arch-diag-section">
                  <h4>MATCHUP LOSS MASS (BIGGEST TOURNAMENT PAIN FIRST)</h4>
                  <table className="arch-table">
                    <thead>
                      <tr>
                        <th>Archetype</th>
                        <th>Share</th>
                        <th>WR</th>
                        <th>Loss Mass</th>
                        <th>1st/2nd</th>
                        <th>Brick</th>
                      </tr>
                    </thead>
                    <tbody>
                      {sortedMatchups.map((m) => (
                        <tr key={m.archetype}>
                          <td>{m.archetype}</td>
                          <td>{pct(m.weight)}</td>
                          <td className={m.wr >= 0.5 ? 'good' : 'bad'}>{pct(m.wr)}</td>
                          <td className="warn">{pct(m.loss_mass)}</td>
                          <td>
                            {m.wr_first !== null ? Math.round(m.wr_first * 100) : '—'}/
                            {m.wr_second !== null ? Math.round(m.wr_second * 100) : '—'}
                          </td>
                          <td>{pct(m.brick_rate)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </section>

                {sortedCards.length > 0 && (
                  <section className="arch-diag-section">
                    <div className="arch-diag-head">
                      <h4>CARD TELEMETRY (CLICK TO INSPECT)</h4>
                      <select
                        aria-label="Sort card telemetry"
                        value={cardSort}
                        onChange={(e) => setCardSort(e.target.value as CardSortKey)}
                      >
                        <option value="dead_in_hand_rate">Dead-in-Hand ↓</option>
                        <option value="play_conversion">Lowest Play Conv ↑</option>
                        <option value="gih_wr_delta">Lowest GIH WR Δ ↑</option>
                        <option value="seen_in_hand_rate">Most Seen ↓</option>
                      </select>
                    </div>
                    <table className="arch-table clickable">
                      <thead>
                        <tr>
                          <th>Card</th>
                          <th>Seen</th>
                          <th>Conv</th>
                          <th>Dead</th>
                          <th>GIH Δ</th>
                          {evalReport.value_diagnostics_trusted && <th>Play ΔV</th>}
                        </tr>
                      </thead>
                      <tbody>
                        {sortedCards.map((c) => (
                          <tr
                            key={c.card_id}
                            onClick={() => onFocusCard(c.card_id)}
                            title="Click to inspect card in preview panel"
                          >
                            <td>
                              <strong>{c.card_id}</strong> <small>x{c.copies}</small>
                            </td>
                            <td>{pct(c.seen_in_hand_rate)}</td>
                            <td>{pct(c.play_conversion)}</td>
                            <td className={c.dead_in_hand_rate > 0.3 ? 'bad' : ''}>
                              {pct(c.dead_in_hand_rate)}
                            </td>
                            <td className={c.gih_wr_delta >= 0 ? 'good' : 'bad'}>
                              {signedPct(c.gih_wr_delta)}
                            </td>
                            {evalReport.value_diagnostics_trusted && (
                              <td>
                                {c.mean_dv_on_play !== null ? c.mean_dv_on_play.toFixed(3) : '—'}
                              </td>
                            )}
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </section>
                )}
              </div>
            )}
          </div>
        )}
      </div>

      {showRosterModal && (
        <RosterOverrideModal
          isOpen={showRosterModal}
          fieldSnapshot={fieldSnapshot}
          currentOverride={rosterOverride}
          onClose={() => setShowRosterModal(false)}
          onApply={handleApplyRoster}
        />
      )}
    </aside>
  );
}
