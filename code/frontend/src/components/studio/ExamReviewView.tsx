import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { getStudioTransport } from '@/api/studioApi';
import type {
  ExamReviewStatus,
  SearchExamReviewItem,
  SearchExamZoneSummary,
  StudioCardEntry,
} from '@/api/studioTransport';
import { CardDetailOverlay } from '@/components/game/CardDetailOverlay';
import { useSpeechToText } from '@/hooks/useSpeechToText';
import { type ExamReviewFilterMode, useStudioStore } from '@/stores/studioStore';
import './ExamReviewView.css';

type FilterMode = ExamReviewFilterMode;

const STATUS_LABELS: Record<ExamReviewStatus, string> = {
  unreviewed: 'Unreviewed',
  approved: 'Approved',
  needs_fix: 'Needs Fix',
  flagged: 'Flagged',
};

function formatSavedTime(iso: string | null): string {
  if (!iso) return 'Not saved yet';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return `Saved (${iso})`;
  return `Saved ${d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' })}`;
}

function appendDictatedText(existing: string, spoken: string): string {
  const cleaned = spoken.trim();
  if (!cleaned) return existing;
  if (!existing.trim()) return cleaned;
  const needsSpace = !/[\s\n]$/.test(existing);
  return `${existing}${needsSpace ? ' ' : ''}${cleaned}`;
}

function buildMarkdownExport(exams: SearchExamReviewItem[]): string {
  const interesting = exams.filter(
    (e) => e.review.status !== 'unreviewed' || e.review.notes.trim().length > 0,
  );
  if (interesting.length === 0) {
    return '# Exam Review Notes\n\nNo reviewed exams or notes yet.\n';
  }
  const lines: string[] = [
    `# Exam Review Notes (${interesting.length} / ${exams.length} exams)`,
    '',
  ];
  for (const ex of interesting) {
    lines.push(`## ${ex.id} — [${STATUS_LABELS[ex.review.status]}]`);
    lines.push(`- **Title:** ${ex.title}`);
    if (ex.matchup) lines.push(`- **Matchup:** ${ex.matchup}`);
    if (ex.review.notes.trim()) {
      lines.push(`- **Notes:** ${ex.review.notes.trim()}`);
    }
    lines.push('');
  }
  return lines.join('\n');
}

export function ExamReviewView() {
  const cardCatalog = useStudioStore((s) => s.cardCatalog);
  const openSearchExam = useStudioStore((s) => s.openSearchExam);
  const exams = useStudioStore((s) => s.examReviewExams);
  const notesPath = useStudioStore((s) => s.examReviewNotesPath);
  const examReviewLoaded = useStudioStore((s) => s.examReviewLoaded);
  const selectedId = useStudioStore((s) => s.examReviewSelectedId);
  const search = useStudioStore((s) => s.examReviewSearch);
  const filterMode = useStudioStore((s) => s.examReviewFilter);
  const setExamReviewData = useStudioStore((s) => s.setExamReviewData);
  const setSelectedId = useStudioStore((s) => s.setExamReviewSelectedId);
  const setSearch = useStudioStore((s) => s.setExamReviewSearch);
  const setFilterMode = useStudioStore((s) => s.setExamReviewFilter);
  const patchExamReviewNote = useStudioStore((s) => s.patchExamReviewNote);

  const [loading, setLoading] = useState<boolean>(!examReviewLoaded);
  const [loadError, setLoadError] = useState<string | null>(null);

  // Local draft state for the currently selected exam
  const [draftNotes, setDraftNotes] = useState<string>('');
  const [draftStatus, setDraftStatus] = useState<ExamReviewStatus>('unreviewed');
  const [saveState, setSaveState] = useState<'idle' | 'dirty' | 'saving' | 'saved' | 'error'>('idle');
  const [saveError, setSaveError] = useState<string | null>(null);
  const [copyFeedback, setCopyFeedback] = useState<string | null>(null);
  const [inspectedCardId, setInspectedCardId] = useState<string | null>(null);

  const saveTimerRef = useRef<number | null>(null);
  const activeIdRef = useRef<string | null>(null);
  const draftNotesRef = useRef<string>('');
  const draftStatusRef = useRef<ExamReviewStatus>('unreviewed');

  draftNotesRef.current = draftNotes;
  draftStatusRef.current = draftStatus;

  const cardMap = useMemo(() => {
    const map = new Map<string, StudioCardEntry>();
    for (const c of cardCatalog) {
      map.set(c.card_id, c);
    }
    return map;
  }, [cardCatalog]);

  const cardLabel = useCallback(
    (cardId: string) => {
      const entry = cardMap.get(cardId);
      return entry ? `${entry.name} (${cardId})` : cardId;
    },
    [cardMap],
  );

  const loadExams = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const res = await getStudioTransport().listSearchExams();
      setExamReviewData(res.exams, res.notes_path);
    } catch (err) {
      setLoadError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [setExamReviewData]);

  useEffect(() => {
    if (!examReviewLoaded) {
      void loadExams();
    }
  }, [examReviewLoaded, loadExams]);

  const persistReview = useCallback(
    async (examId: string, status: ExamReviewStatus, notes: string) => {
      setSaveState('saving');
      setSaveError(null);
      try {
        const res = await getStudioTransport().updateSearchExamReview(examId, { status, notes });
        patchExamReviewNote(examId, res.review);
        if (activeIdRef.current === examId) {
          setSaveState('saved');
        }
      } catch (err) {
        if (activeIdRef.current === examId) {
          setSaveState('error');
          setSaveError(err instanceof Error ? err.message : String(err));
        }
      }
    },
    [patchExamReviewNote],
  );

  const scheduleAutoSave = useCallback(
    (examId: string, status: ExamReviewStatus, notes: string) => {
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
      }
      setSaveState('dirty');
      saveTimerRef.current = window.setTimeout(() => {
        saveTimerRef.current = null;
        void persistReview(examId, status, notes);
      }, 600);
    },
    [persistReview],
  );

  const flushPendingSave = useCallback(() => {
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
      if (activeIdRef.current) {
        void persistReview(activeIdRef.current, draftStatusRef.current, draftNotesRef.current);
      }
    }
  }, [persistReview]);

  const handleFinalTranscript = useCallback(
    (spoken: string) => {
      const eid = activeIdRef.current;
      if (!eid) return;
      const next = appendDictatedText(draftNotesRef.current, spoken);
      draftNotesRef.current = next;
      setDraftNotes(next);
      scheduleAutoSave(eid, draftStatusRef.current, next);
    },
    [scheduleAutoSave],
  );

  const speech = useSpeechToText({
    lang: 'en-US',
    onFinalTranscript: handleFinalTranscript,
  });

  // Sync draft state when selected exam changes
  const selectedExam = useMemo(
    () => exams.find((e) => e.id === selectedId) ?? null,
    [exams, selectedId],
  );

  useEffect(() => {
    if (!selectedExam) {
      activeIdRef.current = null;
      return;
    }
    if (activeIdRef.current !== selectedExam.id) {
      activeIdRef.current = selectedExam.id;
      setDraftNotes(selectedExam.review.notes);
      setDraftStatus(selectedExam.review.status);
      setSaveState(selectedExam.review.updated_at ? 'saved' : 'idle');
      setSaveError(null);
    }
  }, [selectedExam]);

  useEffect(() => {
    return () => {
      flushPendingSave();
    };
  }, [flushPendingSave]);

  const selectExam = useCallback(
    (nextId: string) => {
      if (nextId === activeIdRef.current) return;
      speech.stop();
      flushPendingSave();
      setSelectedId(nextId);
    },
    [flushPendingSave, speech],
  );

  const filteredExams = useMemo(() => {
    const q = search.trim().toLowerCase();
    return exams.filter((ex) => {
      if (filterMode === 'ex13' && !ex.id.startsWith('ex13-')) return false;
      if (filterMode === 'unreviewed' && ex.review.status !== 'unreviewed') return false;
      if (filterMode === 'approved' && ex.review.status !== 'approved') return false;
      if (filterMode === 'needs_fix' && ex.review.status !== 'needs_fix') return false;
      if (filterMode === 'flagged' && ex.review.status !== 'flagged') return false;
      if (filterMode === 'has_notes' && !ex.review.notes.trim()) return false;
      if (!q) return true;
      const hay = [
        ex.id,
        ex.title,
        ex.matchup,
        ex.why,
        ex.review.notes,
        ...ex.tags,
      ]
        .join(' ')
        .toLowerCase();
      return hay.includes(q);
    });
  }, [exams, filterMode, search]);

  const counts = useMemo(() => {
    let approved = 0;
    let needsFix = 0;
    let flagged = 0;
    let withNotes = 0;
    for (const ex of exams) {
      if (ex.review.status === 'approved') approved += 1;
      else if (ex.review.status === 'needs_fix') needsFix += 1;
      else if (ex.review.status === 'flagged') flagged += 1;
      if (ex.review.notes.trim()) withNotes += 1;
    }
    return {
      total: exams.length,
      reviewed: approved + needsFix + flagged,
      approved,
      needsFix,
      flagged,
      withNotes,
    };
  }, [exams]);

  const selectedIndex = useMemo(
    () => filteredExams.findIndex((e) => e.id === selectedId),
    [filteredExams, selectedId],
  );

  const goPrev = useCallback(() => {
    if (filteredExams.length === 0) return;
    const idx = selectedIndex > 0 ? selectedIndex - 1 : 0;
    const next = filteredExams[idx];
    if (next) selectExam(next.id);
  }, [filteredExams, selectExam, selectedIndex]);

  const goNext = useCallback(() => {
    if (filteredExams.length === 0) return;
    const idx =
      selectedIndex >= 0 && selectedIndex < filteredExams.length - 1
        ? selectedIndex + 1
        : filteredExams.length - 1;
    const next = filteredExams[idx];
    if (next) selectExam(next.id);
  }, [filteredExams, selectExam, selectedIndex]);

  // Keyboard shortcuts: Alt+ArrowUp / Alt+ArrowDown to move between exams
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.altKey && e.key === 'ArrowUp') {
        e.preventDefault();
        goPrev();
      } else if (e.altKey && e.key === 'ArrowDown') {
        e.preventDefault();
        goNext();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [goNext, goPrev]);

  const handleNotesChange = (nextNotes: string) => {
    setDraftNotes(nextNotes);
    if (selectedExam) {
      scheduleAutoSave(selectedExam.id, draftStatus, nextNotes);
    }
  };

  const handleStatusChange = (nextStatus: ExamReviewStatus) => {
    setDraftStatus(nextStatus);
    if (selectedExam) {
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      void persistReview(selectedExam.id, nextStatus, draftNotes);
    }
  };

  const handleManualSave = () => {
    if (!selectedExam) return;
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    void persistReview(selectedExam.id, draftStatus, draftNotes);
  };

  const handleCopyAllNotes = async () => {
    const md = buildMarkdownExport(exams);
    try {
      await navigator.clipboard.writeText(md);
      setCopyFeedback('Copied Markdown notes to clipboard');
      window.setTimeout(() => setCopyFeedback(null), 2500);
    } catch {
      setCopyFeedback('Clipboard unavailable');
      window.setTimeout(() => setCopyFeedback(null), 2500);
    }
  };

  const renderSeatZones = (seat: '1' | '2', zone?: SearchExamZoneSummary) => {
    if (!zone) {
      return (
        <div className="exam-review__seat-card">
          <div className="exam-review__seat-title">Player {seat}</div>
          <div style={{ fontSize: 11, color: 'var(--ink-2)' }}>No staged zone snapshot</div>
        </div>
      );
    }
    return (
      <div className="exam-review__seat-card">
        <div className="exam-review__seat-title">
          Player {seat} {seat === '1' ? '(Exam Subject)' : '(Opponent)'} · Sec {zone.security.length} · Hand {zone.hand.length} · Deck {zone.deck_count}
        </div>

        <div className="exam-review__zone-row">
          <span className="exam-review__zone-label">Battle Area ({zone.field.length})</span>
          <div className="exam-review__chips">
            {zone.field.length === 0 ? (
              <span style={{ fontSize: 11, color: 'var(--ink-2)' }}>Empty</span>
            ) : (
              zone.field.map((perm, idx) => (
                <div
                  key={`${seat}-f-${idx}`}
                  className={`exam-review__stack-chip ${perm.is_suspended ? 'is-suspended' : ''}`}
                >
                  {perm.is_suspended && (
                    <span style={{ color: 'var(--warn)', fontWeight: 700 }}>[SUSP]</span>
                  )}
                  {perm.stack.map((cid, sIdx) => (
                    <span key={`${cid}-${sIdx}`} style={{ display: 'inline-flex', alignItems: 'center', gap: 3 }}>
                      {sIdx > 0 && <span style={{ color: 'var(--ink-2)' }}>→</span>}
                      <button
                        type="button"
                        className="exam-review__card-chip"
                        onClick={() => setInspectedCardId(cid)}
                        title={`Inspect ${cid}`}
                      >
                        {cardLabel(cid)}
                      </button>
                    </span>
                  ))}
                </div>
              ))
            )}
          </div>
        </div>

        <div className="exam-review__zone-row">
          <span className="exam-review__zone-label">Breeding</span>
          <div className="exam-review__chips">
            {zone.breeding.length === 0 ? (
              <span style={{ fontSize: 11, color: 'var(--ink-2)' }}>Empty</span>
            ) : (
              <div className="exam-review__stack-chip">
                {zone.breeding.map((cid, bIdx) => (
                  <span key={`${cid}-${bIdx}`} style={{ display: 'inline-flex', alignItems: 'center', gap: 3 }}>
                    {bIdx > 0 && <span style={{ color: 'var(--ink-2)' }}>→</span>}
                    <button
                      type="button"
                      className="exam-review__card-chip"
                      onClick={() => setInspectedCardId(cid)}
                    >
                      {cardLabel(cid)}
                    </button>
                  </span>
                ))}
              </div>
            )}
          </div>
        </div>

        <div className="exam-review__zone-row">
          <span className="exam-review__zone-label">Hand ({zone.hand.length})</span>
          <div className="exam-review__chips">
            {zone.hand.length === 0 ? (
              <span style={{ fontSize: 11, color: 'var(--ink-2)' }}>Empty</span>
            ) : (
              zone.hand.map((cid, hIdx) => (
                <button
                  key={`${seat}-h-${hIdx}-${cid}`}
                  type="button"
                  className="exam-review__card-chip"
                  onClick={() => setInspectedCardId(cid)}
                >
                  {cardLabel(cid)}
                </button>
              ))
            )}
          </div>
        </div>

        <div className="exam-review__zone-row">
          <span className="exam-review__zone-label">Security ({zone.security.length})</span>
          <div className="exam-review__chips">
            {zone.security.length === 0 ? (
              <span style={{ fontSize: 11, color: 'var(--ink-2)' }}>Empty</span>
            ) : (
              zone.security.map((cid, sIdx) => (
                <button
                  key={`${seat}-sec-${sIdx}-${cid}`}
                  type="button"
                  className="exam-review__card-chip"
                  onClick={() => setInspectedCardId(cid)}
                >
                  {cardLabel(cid)}
                </button>
              ))
            )}
          </div>
        </div>

        {zone.trash.length > 0 && (
          <div className="exam-review__zone-row">
            <span className="exam-review__zone-label">Trash ({zone.trash.length})</span>
            <div className="exam-review__chips">
              {zone.trash.map((cid, tIdx) => (
                <button
                  key={`${seat}-tr-${tIdx}-${cid}`}
                  type="button"
                  className="exam-review__card-chip"
                  onClick={() => setInspectedCardId(cid)}
                >
                  {cardLabel(cid)}
                </button>
              ))}
            </div>
          </div>
        )}
      </div>
    );
  };

  return (
    <div className="exam-review" data-testid="exam-review-view">
      <aside className="exam-review__sidebar">
        <div className="exam-review__sidebar-top">
          <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 6 }}>
            <span className="studio-panel__title">Search Exams ({filteredExams.length})</span>
            <button type="button" className="studio-btn studio-btn--sm" onClick={() => void loadExams()}>
              Refresh
            </button>
          </div>

          <div className="exam-review__progress">
            <div className="exam-review__progress-meta">
              <span>
                Reviewed {counts.reviewed}/{counts.total}
              </span>
              <span>
                OK:{counts.approved} · Fix:{counts.needsFix} · Flag:{counts.flagged}
              </span>
            </div>
            <div className="exam-review__progress-bar">
              <div
                className="exam-review__progress-fill"
                style={{
                  width: counts.total > 0 ? `${(counts.reviewed / counts.total) * 100}%` : '0%',
                }}
              />
            </div>
          </div>

          <input
            type="search"
            className="studio-input"
            placeholder="Filter by archetype, card, id, or note..."
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            data-testid="exam-review-search"
          />

          <div className="exam-review__filters">
            {(
              [
                ['all', `All (${counts.total})`],
                ['ex13', 'EX13'],
                ['unreviewed', 'Unreviewed'],
                ['approved', `Approved (${counts.approved})`],
                ['needs_fix', `Needs Fix (${counts.needsFix})`],
                ['flagged', `Flagged (${counts.flagged})`],
                ['has_notes', `Notes (${counts.withNotes})`],
              ] as Array<[FilterMode, string]>
            ).map(([key, label]) => (
              <button
                key={key}
                type="button"
                className={`exam-review__filter-pill ${filterMode === key ? 'is-active' : ''}`}
                onClick={() => setFilterMode(key)}
              >
                {label}
              </button>
            ))}
          </div>
        </div>

        <div className="exam-review__list" data-testid="exam-review-list">
          {loading && <div className="exam-review__empty">Loading exams...</div>}
          {!loading && loadError && <div className="exam-review__empty">{loadError}</div>}
          {!loading && !loadError && filteredExams.length === 0 && (
            <div className="exam-review__empty">No exams match the current filter.</div>
          )}
          {filteredExams.map((ex) => (
            <button
              key={ex.id}
              type="button"
              className={`exam-review__list-item ${ex.id === selectedId ? 'is-selected' : ''}`}
              onClick={() => selectExam(ex.id)}
              data-testid={`exam-row-${ex.id}`}
            >
              <div className="exam-review__list-item-head">
                <span className={`exam-review__status-dot exam-review__status-dot--${ex.review.status}`} />
                <span>{ex.matchup || ex.id}</span>
                {ex.review.notes.trim() && <span className="exam-review__note-tag">NOTE</span>}
              </div>
              <div className="exam-review__list-item-title">{ex.title}</div>
              <div className="exam-review__list-item-head">
                <span>
                  {ex.staged_state
                    ? `T${ex.staged_state.turn ?? '?'} · ${ex.staged_state.phase ?? '?'} · Mem ${ex.staged_state.memory ?? '?'}`
                    : ex.id}
                </span>
              </div>
            </button>
          ))}
        </div>
      </aside>

      <main className="exam-review__main">
        {!selectedExam ? (
          <div className="exam-review__empty">Select an exam from the left list to review it.</div>
        ) : (
          <>
            <div className="exam-review__topbar">
              <div className="exam-review__nav">
                <button
                  type="button"
                  className="studio-btn studio-btn--sm"
                  disabled={selectedIndex <= 0}
                  onClick={goPrev}
                >
                  ← Prev
                </button>
                <span>
                  {selectedIndex >= 0 ? `${selectedIndex + 1} / ${filteredExams.length}` : '—'}
                </span>
                <button
                  type="button"
                  className="studio-btn studio-btn--sm"
                  disabled={selectedIndex < 0 || selectedIndex >= filteredExams.length - 1}
                  onClick={goNext}
                >
                  Next →
                </button>
                <span style={{ opacity: 0.7 }}>(Alt+↑/↓)</span>
              </div>

              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
                {copyFeedback && (
                  <span style={{ fontFamily: 'var(--font-mono)', fontSize: 11, color: 'var(--good)' }}>
                    {copyFeedback}
                  </span>
                )}
                <button
                  type="button"
                  className="studio-btn studio-btn--sm"
                  onClick={() => void handleCopyAllNotes()}
                >
                  Copy All Notes (MD)
                </button>
                <button
                  type="button"
                  className="studio-btn studio-btn--primary"
                  onClick={() => {
                    speech.stop();
                    flushPendingSave();
                    void openSearchExam(selectedExam.id, 'play');
                  }}
                  data-testid="exam-open-workspace"
                >
                  Open in Live Board Workspace
                </button>
              </div>
            </div>

            <div>
              <h2 className="exam-review__title">{selectedExam.title}</h2>
              <div className="exam-review__meta-row" style={{ marginTop: 6 }}>
                <span className="exam-review__pill exam-review__pill--accent">{selectedExam.id}</span>
                {selectedExam.matchup && <span className="exam-review__pill">{selectedExam.matchup}</span>}
                {selectedExam.staged_state && (
                  <span className="exam-review__pill">
                    Turn {selectedExam.staged_state.turn ?? '?'} · {selectedExam.staged_state.phase ?? '?'} · Memory {selectedExam.staged_state.memory ?? '?'}
                  </span>
                )}
                {selectedExam.search.simulations !== undefined && (
                  <span className="exam-review__pill">
                    {String(selectedExam.search.simulations)} sims · {String(selectedExam.search.worlds ?? 4)} worlds · {String(selectedExam.search.regime ?? 'open-list')}
                  </span>
                )}
                {selectedExam.tags.map((t) => (
                  <span key={t} className="exam-review__pill">
                    #{t}
                  </span>
                ))}
              </div>
            </div>

            {/* Review & Voice-to-Text Notes Panel */}
            <section className="exam-review__notes-panel" data-testid="exam-review-notes-panel">
              <div className="exam-review__notes-header">
                <div className="exam-review__status-group">
                  {(Object.keys(STATUS_LABELS) as ExamReviewStatus[]).map((st) => (
                    <button
                      key={st}
                      type="button"
                      className={`exam-review__status-btn ${draftStatus === st ? `is-active--${st}` : ''}`}
                      onClick={() => handleStatusChange(st)}
                      data-testid={`exam-status-${st}`}
                    >
                      {STATUS_LABELS[st]}
                    </button>
                  ))}
                </div>

                <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                  <button
                    type="button"
                    className={`studio-btn exam-review__voice-btn ${speech.isListening ? 'is-listening' : ''}`}
                    onClick={speech.toggle}
                    disabled={!speech.isSupported}
                    title={
                      speech.isSupported
                        ? speech.isListening
                          ? 'Stop voice dictation'
                          : 'Start voice-to-text dictation into notes'
                        : 'Web Speech API not supported in this browser (use Chrome or Edge)'
                    }
                    data-testid="exam-voice-toggle"
                  >
                    {speech.isListening ? (
                      <>
                        <span className="exam-review__mic-pulse" />
                        Stop Dictating
                      </>
                    ) : (
                      <>🎙 Dictate Note</>
                    )}
                  </button>
                  <button
                    type="button"
                    className="studio-btn studio-btn--primary studio-btn--sm"
                    onClick={handleManualSave}
                    disabled={saveState === 'saving'}
                    data-testid="exam-save-note"
                  >
                    Save
                  </button>
                </div>
              </div>

              {speech.isListening && (
                <div className="exam-review__interim" data-testid="exam-voice-interim">
                  {speech.interimTranscript
                    ? `Listening: "${speech.interimTranscript}"`
                    : 'Listening... speak your review notes clearly.'}
                </div>
              )}

              {speech.error && <div className="exam-review__voice-error">{speech.error}</div>}
              {!speech.isSupported && (
                <div style={{ fontFamily: 'var(--font-mono)', fontSize: 11, color: 'var(--ink-2)' }}>
                  Voice-to-text requires Chrome or Edge (Web Speech API unavailable in this browser).
                </div>
              )}

              <textarea
                className="studio-textarea exam-review__notes-textarea"
                placeholder="Write or dictate notes about this exam (e.g. board realism, missing cards, line adjustments, rulings)..."
                value={draftNotes}
                onChange={(e) => handleNotesChange(e.target.value)}
                data-testid="exam-notes-textarea"
              />

              <div className="exam-review__notes-footer">
                <span>
                  {saveState === 'saving' && 'Saving...'}
                  {saveState === 'dirty' && 'Unsaved changes (auto-saving)...'}
                  {saveState === 'saved' && formatSavedTime(selectedExam.review.updated_at)}
                  {saveState === 'idle' && formatSavedTime(selectedExam.review.updated_at)}
                  {saveState === 'error' && (
                    <span style={{ color: 'var(--danger)' }}>Save failed: {saveError}</span>
                  )}
                </span>
                <span>Stored in {notesPath}</span>
              </div>
            </section>

            {/* Rationale */}
            <section className="studio-panel">
              <div className="studio-panel__title">Exam Rationale</div>
              <p className="exam-review__why">{selectedExam.why || 'No rationale recorded.'}</p>
            </section>

            {/* Staged Board Snapshot */}
            <section className="studio-panel">
              <div className="studio-panel__title">Staged Board State (Click any card to inspect)</div>
              <div className="exam-review__board-grid">
                {renderSeatZones('1', selectedExam.zones['1'])}
                {renderSeatZones('2', selectedExam.zones['2'])}
              </div>
            </section>

            {/* Expectations */}
            <section className="studio-panel">
              <div className="studio-panel__title">
                Expectations ({selectedExam.expectations.length})
              </div>
              <div className="exam-review__exp-list">
                {selectedExam.expectations.map((exp, idx) => {
                  const isAvoid = exp.kind === 'not_chosen' || exp.kind === 'avoid';
                  const isVisit = exp.kind === 'visit_share_at_least' || exp.kind === 'visits';
                  const badgeClass = isAvoid
                    ? 'exam-review__exp-badge--avoid'
                    : isVisit
                      ? 'exam-review__exp-badge--visit'
                      : 'exam-review__exp-badge--chosen';
                  const badgeLabel = isAvoid
                    ? 'AVOID'
                    : isVisit
                      ? `VISITS >= ${Math.round(((exp.share ?? exp.min_share ?? 0) as number) * 100)}%`
                      : 'CHOSEN';
                  return (
                    <div key={idx} className="exam-review__exp-item">
                      <span className={`exam-review__exp-badge ${badgeClass}`}>{badgeLabel}</span>
                      <code style={{ fontFamily: 'var(--font-mono)', fontSize: 11 }}>
                        [{Array.isArray(exp.plan) ? exp.plan.join(', ') : ''}]
                      </code>
                      <span style={{ color: 'var(--ink-1)' }}>{exp.label || exp.kind}</span>
                    </div>
                  );
                })}
              </div>
            </section>

            {/* Named Lines */}
            {selectedExam.lines.length > 0 && (
              <section className="studio-panel">
                <div className="studio-panel__title">Named Action Lines ({selectedExam.lines.length})</div>
                <div className="exam-review__exp-list">
                  {selectedExam.lines.map((line) => (
                    <div key={line.name} className="exam-review__exp-item">
                      <strong style={{ fontFamily: 'var(--font-mono)', fontSize: 11 }}>{line.name}</strong>
                      <span style={{ fontFamily: 'var(--font-mono)', fontSize: 11, color: 'var(--ink-2)' }}>
                        ({line.actions.length} steps): [{line.actions.join(', ')}]
                      </span>
                    </div>
                  ))}
                </div>
              </section>
            )}
          </>
        )}
      </main>

      {inspectedCardId && (
        <CardDetailOverlay
          cardId={inspectedCardId}
          onClose={() => setInspectedCardId(null)}
        />
      )}
    </div>
  );
}
