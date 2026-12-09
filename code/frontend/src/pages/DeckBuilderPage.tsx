import { useEffect, useMemo, useState } from 'react';
import { useLocation, useNavigate, useParams } from 'react-router-dom';
import { ImportExport } from '@/components/deckbuilder/ImportExport';
import { ArchitectDrawer } from '@/components/deckbuilder/ArchitectDrawer';
import { CurveStrip } from '@/components/deckbuilder/CurveStrip';
import { computeCurve, type ProposedSwapPlan } from '@/api/architectApi';
import {
  getBuilderDeck,
  saveBuilderDeck,
} from '@/features/deck-builder/deckBuilderAdapter';
import { getCardImageUrl } from '@/utils/cardImages';
import { formatEffect } from '@/utils/formatCardText';
import {
  builderCardColorClass,
  deckEntriesToSlotArrays,
  filterBuilderCards,
  getBuilderCounts,
  groupDeckEntriesForBuilder,
  selectDeckIconCardId,
  slotArraysToDeckEntries,
  type BuilderCardFilters,
} from '@/features/deck-builder/deckBuilderView';
import { getCardById, searchCards } from '@/api/digimonCardApi';
import * as deckApi from '@/api/deckApi';
import { useArchitectStore } from '@/stores/architectStore';
import { useDeckBuilderStore } from '@/stores/deckBuilderStore';
import { useUiStore } from '@/stores/uiStore';
import type { DigimonCardData } from '@/types/cards';
import type { CardLegality, DeckEntry, DeckFormat, DeckValidationResult } from '@/types/deck';
import './DeckBuilderPage.css';

const COLORS = ['Red', 'Blue', 'Yellow', 'Green', 'Purple', 'Black', 'White'];
// Single-letter codes — U for bl(U)e so it doesn't clash with B for black.
const COLOR_CODE: Record<string, string> = {
  Red: 'R', Blue: 'U', Yellow: 'Y', Green: 'G', Purple: 'P', Black: 'B', White: 'W',
};
const TYPES = ['all', 'Digimon', 'Digi-Egg', 'Tamer', 'Option'];
const LEVELS = ['all', '2', '3', '4', '5', '6', '7'];
const RARITIES = ['all', 'C', 'U', 'R', 'SR', 'SEC', 'P'];

const DEFAULT_FILTERS: BuilderCardFilters = {
  search: '',
  colors: [],
  type: 'all',
  level: 'all',
  rarity: 'all',
  inheritedOnly: false,
  securityOnly: false,
  legalOnly: false,
};

// Bracketed timing/trigger phrases that render as gold-on-black pills in the
// analyzer (Mono Body styling). Other [bracketed] tokens are name/keyword refs.
function cardButtonName(card: DigimonCardData): string {
  return `${card.name} ${card.cardnumber}${card.isAltArt ? ' alt art' : ''}`;
}

function cardCount(entries: DeckEntry[], cardId: string): number {
  return entries
    .filter((entry) => entry.cardId === cardId)
    .reduce((sum, entry) => sum + entry.count, 0);
}

function uniqueCards(cards: DigimonCardData[]): DigimonCardData[] {
  const seen = new Set<string>();
  return cards.filter((card) => {
    const key = `${card.cardnumber}|${card.isAltArt ? '1' : '0'}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}

function BuilderCardImage({
  card,
  className = '',
}: {
  card: DigimonCardData;
  className?: string;
}) {
  // No useCardImage here: its eager `new Image()` preload would fetch art
  // for the entire pool (~600 cards) on mount. `loading="lazy"` lets the
  // browser fetch only what scrolls into view.
  const [hasError, setHasError] = useState(false);
  const src = getCardImageUrl(card.cardnumber, card.isAltArt ?? false);
  return (
    <div className={`bld-card-image ${className}`}>
      {!hasError ? (
        <img
          src={src}
          alt={card.name}
          draggable={false}
          loading="lazy"
          onError={() => setHasError(true)}
        />
      ) : (
        <span>{card.name}</span>
      )}
    </div>
  );
}

async function loadCardMap(cardIds: string[]): Promise<Map<string, DigimonCardData>> {
  const pairs = await Promise.allSettled(
    [...new Set(cardIds)].map(async (cardId) => [cardId, await getCardById(cardId)] as const),
  );
  const cardMap = new Map<string, DigimonCardData>();
  for (const result of pairs) {
    if (result.status === 'fulfilled' && result.value[1]) {
      cardMap.set(result.value[0], result.value[1]);
    }
  }
  return cardMap;
}

function ValidationPanelInline({
  validationResult,
}: {
  validationResult: DeckValidationResult | null;
}) {
  if (!validationResult) return null;
  if (validationResult.errors.length === 0 && validationResult.warnings.length === 0) {
    return <div className="bld-validation good">Deck is valid</div>;
  }
  return (
    <div className="bld-validation bad">
      {validationResult.errors.map((error, index) => (
        <p key={`e-${index}`}>ERROR: {error.message}</p>
      ))}
      {validationResult.warnings.map((warning, index) => (
        <p key={`w-${index}`}>WARNING: {warning.message}</p>
      ))}
    </div>
  );
}

interface DeckBuilderWorkbenchProps {
  /** When true, the builder renders inside an overlay (the deck-edit-before-queue
   *  flow) instead of as a full page: the page-nav chrome is swapped for a CANCEL
   *  control, the deck loads from `initialDeckId`, and SAVE returns via `onSaved`
   *  instead of navigating away. */
  embedded?: boolean;
  initialDeckId?: string | null;
  onSaved?: (deckId: string) => void;
  onClose?: () => void;
}

export function DeckBuilderWorkbench({
  embedded = false,
  initialDeckId = null,
  onSaved,
  onClose,
}: DeckBuilderWorkbenchProps = {}) {
  const { id: routeParamDeckId } = useParams();
  const location = useLocation();
  const navigate = useNavigate();
  const params = new URLSearchParams(location.search);
  const returnToPlay = !embedded && params.get('returnTo') === 'play';
  // Overlay mode edits the deck passed via props; page mode uses the route. The
  // rest of the component reads `routeDeckId` uniformly.
  const routeDeckId = embedded ? initialDeckId : routeParamDeckId;
  const {
    deckName,
    setDeckName,
    deckId,
    setDeckId,
    gameMode,
    setGameMode,
    loadDeck,
    clearDeck,
    mainDeck,
    eggDeck,
    deckIconCardId,
    isDirty,
    setIsDirty,
    validationResult,
    setValidationResult,
    testedCardIds,
    setTestedCardIds,
    addCardToDeck,
    removeCardFromDeck,
    setDeckIconCardId,
  } = useDeckBuilderStore();

  const deckBuilderView = useUiStore((state) => state.deckBuilderView);
  const setDeckBuilderView = useUiStore((state) => state.setDeckBuilderView);

  const archDrawerOpen = useArchitectStore((state) => state.drawerOpen);
  const setArchDrawerOpen = useArchitectStore((state) => state.setDrawerOpen);
  const cardConstraints = useArchitectStore((state) => state.cardConstraints);
  const toggleCardLock = useArchitectStore((state) => state.toggleCardLock);
  const setLiveCurve = useArchitectStore((state) => state.setLiveCurve);
  const setCurveLoading = useArchitectStore((state) => state.setCurveLoading);
  const proposeResponse = useArchitectStore((state) => state.proposeResponse);
  const activePreviewPlanId = useArchitectStore((state) => state.activePreviewPlanId);
  const setActivePreviewPlanId = useArchitectStore((state) => state.setActivePreviewPlanId);
  const lastAppliedMainDeck = useArchitectStore((state) => state.lastAppliedMainDeck);
  const setLastAppliedMainDeck = useArchitectStore((state) => state.setLastAppliedMainDeck);

  const [formats, setFormats] = useState<DeckFormat[]>([]);
  const [legality, setLegality] = useState<Record<string, CardLegality>>({});

  const [showImport, setShowImport] = useState(false);
  const [saving, setSaving] = useState(false);
  const [activeSection, setActiveSection] = useState<'main' | 'egg'>('main');
  const [builderFilters, setBuilderFilters] = useState<BuilderCardFilters>(DEFAULT_FILTERS);
  const [cardPool, setCardPool] = useState<DigimonCardData[]>([]);
  const [previewCard, setPreviewCard] = useState<DigimonCardData | null>(null);
  const [notice, setNotice] = useState('');

  useEffect(() => {
    // Route/query-driven behavior is page-mode only; the overlay loads a
    // specific deck via initialDeckId and never uses /new or import query params.
    if (embedded) return;
    const nextParams = new URLSearchParams(location.search);
    if (location.pathname.endsWith('/new') || nextParams.get('new') === '1') {
      clearDeck();
      setPreviewCard(null);
      setShowImport(nextParams.get('import') === '1');
      // Honor a format passed in (e.g. "New Deck" from an Eden queue) so the
      // builder opens already set to that format instead of Standard.
      const requestedFormat = nextParams.get('format');
      if (requestedFormat) setGameMode(requestedFormat);
    } else if (nextParams.get('import') === '1') {
      setShowImport(true);
    }
  }, [embedded, location.pathname, location.search, clearDeck, setGameMode]);

  useEffect(() => {
    let cancelled = false;
    deckApi
      .listFormats()
      .then((list) => {
        if (!cancelled) setFormats(list);
      })
      .catch(() => {
        // Non-fatal: fall back to a Standard-only selector.
        if (!cancelled) setFormats([]);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    deckApi
      .cardLegalityBulk(gameMode)
      .then((map) => {
        if (!cancelled) setLegality(map);
      })
      .catch(() => {
        // Non-fatal: without legality data the "format-legal only" filter and
        // badges simply no-op (the filter falls back to showing everything).
        if (!cancelled) setLegality({});
      });
    return () => {
      cancelled = true;
    };
  }, [gameMode]);

  useEffect(() => {
    if (testedCardIds !== null) return;
    deckApi
      .listTestedCards()
      .then(setTestedCardIds)
      .catch(() => {
        // Desktop-mode browser tests do not have a Tauri bridge. Leave the
        // gate open rather than turning the builder into a read-only shell.
        setNotice('Tested-card gate unavailable');
      });
  }, [testedCardIds, setTestedCardIds]);

  useEffect(() => {
    if (!routeDeckId) return;
    let cancelled = false;

    async function loadRouteDeck() {
      try {
        const deck = await getBuilderDeck(routeDeckId!);
        const cardMap = await loadCardMap([...deck.main_deck, ...deck.egg_deck]);
        const mainEntries = slotArraysToDeckEntries(
          deck.main_deck,
          deck.main_deck_alt_arts,
          cardMap,
        );
        const eggEntries = slotArraysToDeckEntries(deck.egg_deck, deck.egg_deck_alt_arts, cardMap);
        if (!cancelled) {
          loadDeck(deck.id, deck.name, mainEntries, eggEntries, deck.game_mode, deck.commander_id);
          const loadedCards = Array.from(cardMap.values());
          setCardPool((current) => uniqueCards([...loadedCards, ...current]));
          setPreviewCard(loadedCards[0] ?? null);
        }
      } catch {
        if (!cancelled) {
          clearDeck();
          setNotice('Unable to load deck');
        }
      }
    }

    void loadRouteDeck();
    return () => {
      cancelled = true;
    };
  }, [routeDeckId, loadDeck, clearDeck]);

  // Seed the browse pool with the FULL implemented card pool from local
  // data (embedded cards.json on desktop, hosted API copy in browser).
  // This is what guarantees every implemented card is browsable — the
  // remote-search effect below only enriches entries (alt arts,
  // set names) and must never be the only source.
  useEffect(() => {
    let cancelled = false;
    deckApi
      .listCardDatabase()
      .then((cards) => {
        if (cancelled) return;
        // Append after current so richer remote-search entries win dedupe.
        setCardPool((current) => uniqueCards([...current, ...cards]));
        setPreviewCard((current) => current ?? cards[0] ?? null);
      })
      .catch(() => {
        if (!cancelled) setNotice('Local card database unavailable');
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    const search = builderFilters.search.trim();
    const request = search
      ? searchCards({ n: search, sort: 'name' })
      : searchCards({ sort: 'name', series: 'Digimon Card Game' });

    request
      .then((results) => {
        if (cancelled) return;
        const allowed = testedCardIds && testedCardIds.size > 0
          ? results.filter((card) => testedCardIds.has(card.cardnumber))
          : results;
        setCardPool((current) => uniqueCards([...allowed, ...current]));
        setPreviewCard((current) => current ?? allowed[0] ?? null);
      })
      .catch(() => {
        // Remote enrichment (alt arts, set names) is best-effort; the
        // local database seed above keeps the builder fully usable.
      });

    return () => {
      cancelled = true;
    };
  }, [builderFilters.search, testedCardIds]);

  const counts = useMemo(() => getBuilderCounts(mainDeck, eggDeck), [mainDeck, eggDeck]);
  const visibleCards = useMemo(
    () => filterBuilderCards(cardPool, builderFilters, legality),
    [builderFilters, cardPool, legality],
  );
  const activeCards = activeSection === 'egg' ? eggDeck : mainDeck;
  const visibleSections = useMemo(() => groupDeckEntriesForBuilder(activeCards), [activeCards]);
  const activeExpected = activeSection === 'egg' ? 5 : 50;
  const resolvedDeckIconCardId = useMemo(
    () => selectDeckIconCardId(mainDeck, eggDeck, deckIconCardId),
    [deckIconCardId, eggDeck, mainDeck],
  );
  const selectedDeckIconEntry = useMemo(
    () => [...mainDeck, ...eggDeck].find((entry) => entry.cardId === resolvedDeckIconCardId),
    [eggDeck, mainDeck, resolvedDeckIconCardId],
  );
  const explicitIconStillPresent = Boolean(
    deckIconCardId && [...mainDeck, ...eggDeck].some((entry) => entry.cardId === deckIconCardId && entry.count > 0),
  );

  // Live analytical hypergeometric curve computation (debounced 250ms, page-mode only).
  useEffect(() => {
    if (embedded) return;
    const mainSlots = deckEntriesToSlotArrays(mainDeck).ids;
    const eggSlots = deckEntriesToSlotArrays(eggDeck).ids;
    if (mainSlots.length === 0) {
      setLiveCurve(null, null);
      return;
    }
    let cancelled = false;
    setCurveLoading(true);
    const timer = window.setTimeout(() => {
      computeCurve(mainSlots, eggSlots)
        .then((res) => {
          if (!cancelled) setLiveCurve(res, null);
        })
        .catch(() => {
          if (!cancelled) setLiveCurve(null, 'Curve endpoint unavailable');
        });
    }, 250);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [embedded, mainDeck, eggDeck, setLiveCurve, setCurveLoading]);

  const handleFocusCard = (cardId: string) => {
    const fromDeck = [...mainDeck, ...eggDeck].find((entry) => entry.cardId === cardId)?.cardData;
    if (fromDeck) {
      setPreviewCard(fromDeck);
      return;
    }
    const fromPool = cardPool.find((card) => card.cardnumber === cardId);
    if (fromPool) {
      setPreviewCard(fromPool);
      return;
    }
    void getCardById(cardId).then((fetched) => {
      if (fetched) setPreviewCard(fetched);
    });
  };

  // Phase 4b: compute swap plan diff overlay when previewing a proposed plan.
  const previewDiff = useMemo(() => {
    const empty = {
      deltaByCardId: {} as Record<string, number>,
      ghostAdds: [] as Array<{ cardId: string; delta: number; cardData?: DigimonCardData }>,
    };
    if (embedded || !activePreviewPlanId || !proposeResponse) return empty;
    const plan = proposeResponse.plans.find((p) => p.plan_id === activePreviewPlanId);
    if (!plan) return empty;

    const currentCounts: Record<string, number> = {};
    for (const entry of mainDeck) {
      currentCounts[entry.cardId] = (currentCounts[entry.cardId] ?? 0) + entry.count;
    }
    const targetCounts: Record<string, number> = {};
    for (const cid of plan.resulting_main_deck) {
      targetCounts[cid] = (targetCounts[cid] ?? 0) + 1;
    }

    const deltaByCardId: Record<string, number> = {};
    const ghostAdds: Array<{ cardId: string; delta: number; cardData?: DigimonCardData }> = [];
    const allIds = new Set([...Object.keys(currentCounts), ...Object.keys(targetCounts)]);
    for (const cid of allIds) {
      const cur = currentCounts[cid] ?? 0;
      const tgt = targetCounts[cid] ?? 0;
      const d = tgt - cur;
      if (d !== 0) {
        deltaByCardId[cid] = d;
        if (cur === 0 && d > 0) {
          const fromPool = cardPool.find((c) => c.cardnumber === cid);
          ghostAdds.push({ cardId: cid, delta: d, cardData: fromPool });
        }
      }
    }
    return { deltaByCardId, ghostAdds };
  }, [embedded, activePreviewPlanId, proposeResponse, mainDeck, cardPool]);

  const handleApplyPlan = async (plan: ProposedSwapPlan) => {
    const snapshot = mainDeck.map((entry) => ({ ...entry }));
    setLastAppliedMainDeck(snapshot);

    const cardMap = new Map<string, DigimonCardData>();
    for (const entry of mainDeck) {
      if (entry.cardData) cardMap.set(entry.cardId, entry.cardData);
    }
    for (const card of cardPool) {
      if (!cardMap.has(card.cardnumber)) cardMap.set(card.cardnumber, card);
    }
    const missingIds = [...new Set(plan.resulting_main_deck)].filter((cid) => !cardMap.has(cid));
    if (missingIds.length > 0) {
      const fetched = await loadCardMap(missingIds);
      for (const [cid, data] of fetched.entries()) {
        cardMap.set(cid, data);
      }
    }

    const altArtFlags = plan.resulting_main_deck.map(() => false);
    const nextMainEntries = slotArraysToDeckEntries(plan.resulting_main_deck, altArtFlags, cardMap);
    loadDeck(deckId, deckName, nextMainEntries, eggDeck, gameMode, deckIconCardId);
    setIsDirty(true);
    setActivePreviewPlanId(null);
    setNotice('Applied swap plan — click SAVE or UNDO');
  };

  const handleUndoAppliedPlan = () => {
    if (!lastAppliedMainDeck) return;
    loadDeck(deckId, deckName, lastAppliedMainDeck, eggDeck, gameMode, deckIconCardId);
    setIsDirty(true);
    setLastAppliedMainDeck(null);
    setNotice('Reverted swap plan');
  };

  const handleSave = async () => {
    setSaving(true);
    setNotice('');
    try {
      const mainSlots = deckEntriesToSlotArrays(mainDeck);
      const eggSlots = deckEntriesToSlotArrays(eggDeck);
      const savedIconCardId = explicitIconStillPresent ? deckIconCardId : null;
      const saved = await saveBuilderDeck({
        deckId,
        name: deckName,
        main_deck: mainSlots.ids,
        egg_deck: eggSlots.ids,
        main_deck_alt_arts: mainSlots.altArts,
        egg_deck_alt_arts: eggSlots.altArts,
        commander_id: savedIconCardId,
        game_mode: gameMode,
      });
      setDeckId(saved.id);
      setIsDirty(false);
      setNotice('Deck saved');
      if (embedded) {
        // Overlay mode: hand the saved id back to the play flow, which
        // refreshes the selection and closes the overlay. No navigation.
        onSaved?.(saved.id);
      } else if (returnToPlay) {
        navigate('/play/deck', { replace: true });
      } else if (!deckId) {
        navigate(`/deckbuilder/${saved.id}`, { replace: true });
      }
    } catch {
      setNotice('Save failed');
    } finally {
      setSaving(false);
    }
  };

  const handleValidate = async () => {
    const mainSlots = deckEntriesToSlotArrays(mainDeck);
    const eggSlots = deckEntriesToSlotArrays(eggDeck);
    try {
      const result = await deckApi.validateDeckRaw(mainSlots.ids, eggSlots.ids, gameMode);
      setValidationResult(result);
      setNotice(result.valid ? 'Deck valid' : 'Deck has issues');
    } catch {
      setNotice('Validation unavailable');
    }
  };

  const handleClear = () => {
    clearDeck();
    setPreviewCard(null);
    setNotice('Deck cleared');
  };

  // Overlay close. The unsaved-changes guard lives in DeckEditOverlay (which
  // also guards ESC/backdrop), so the buttons just hand off to onClose.
  const requestClose = () => onClose?.();

  // In overlay mode, clear the shared builder store when the overlay unmounts so
  // a later visit to the full builder page starts clean.
  useEffect(() => {
    if (!embedded) return;
    return () => {
      clearDeck();
    };
  }, [embedded, clearDeck]);

  const body = (
    <>
        <div className="bld">
          <header className="bld-top">
            <div className="left">
              {embedded ? (
                <button type="button" className="back" onClick={requestClose}>
                  ← CANCEL
                </button>
              ) : (
                <>
                  <button type="button" className="back" onClick={() => navigate('/')}>
                    HOME
                  </button>
                  <button type="button" className="back" onClick={() => navigate('/deckbuilder')}>
                    LIBRARY
                  </button>
                  {returnToPlay && (
                    <button type="button" className="back" onClick={() => navigate('/play/deck')}>
                      BACK TO PLAY
                    </button>
                  )}
                </>
              )}
              <input
                className="deck-name-input"
                aria-label="Deck name"
                value={deckName}
                onChange={(event) => setDeckName(event.target.value)}
              />
              <select
                className="deck-format-select"
                aria-label="Format"
                value={gameMode}
                onChange={(event) => setGameMode(event.target.value)}
                title="Deck format — controls legality and validation"
              >
                {formats.length > 0 ? (
                  formats.map((format) => (
                    <option key={format.id} value={format.id}>
                      {format.name}
                    </option>
                  ))
                ) : (
                  <option value="standard">Standard</option>
                )}
              </select>
              <span className="pill"><span className="v">{counts.main}</span>/50</span>
              <span className="pill">EGG <span className="v">{counts.egg}</span>/5</span>
              {notice && <span className="bld-notice">{notice}</span>}
            </div>

            <div className="bld-counts">
              <div className={`bld-count ${counts.egg >= 4 ? 'ok' : 'warn'}`}>
                <span className="v">{counts.egg}</span>EGG
              </div>
              <div className="bld-count">
                <span className="v player">{counts.digimon}</span>DIGIMON
              </div>
              <div className="bld-count">
                <span className="v">{counts.tamer}</span>TAMER
              </div>
              <div className="bld-count">
                <span className="v">{counts.option}</span>OPTION
              </div>
              <div className="bld-count split"><span className="v">{counts.lv2}</span>L2</div>
              <div className="bld-count"><span className="v">{counts.lv3}</span>L3</div>
              <div className="bld-count"><span className="v">{counts.lv4}</span>L4</div>
              <div className="bld-count"><span className="v">{counts.lv5}</span>L5</div>
              <div className="bld-count"><span className="v">{counts.lv6}</span>L6</div>
              <div className="bld-count"><span className="v">{counts.lv7}</span>L7+</div>
            </div>

            <div className="right">
              {!embedded && (
                <button
                  type="button"
                  className={`btn ${archDrawerOpen ? 'btn-primary' : 'btn-opp'}`}
                  aria-pressed={archDrawerOpen}
                  onClick={() => setArchDrawerOpen(!archDrawerOpen)}
                >
                  TUNE FOR META
                </button>
              )}
              <button type="button" className="btn btn-good" onClick={handleSave} disabled={saving || !isDirty}>
                {saving ? 'SAVING...' : 'SAVE'}
              </button>
              <button type="button" className="btn btn-opp" onClick={handleValidate}>VALIDATE</button>
              <button type="button" className="btn btn-ghost" onClick={() => setShowImport(true)}>IMPORT</button>
              <button type="button" className="btn btn-danger" onClick={handleClear}>CLEAR</button>
              {embedded ? (
                <button type="button" className="btn btn-ghost" onClick={requestClose}>DONE</button>
              ) : (
                <button type="button" className="btn btn-ghost" onClick={() => navigate('/')}>QUIT</button>
              )}
            </div>
          </header>

          <section className="bld-filters" aria-label="Builder filters">
            <div className="bld-filters-fields">
            <div className="bld-filter color-filter">
              <span className="l">COLOR</span>
              <div className="bld-colors">
                <button
                  type="button"
                  className={`chip all ${builderFilters.colors.length === 0 ? 'on' : ''}`}
                  onClick={() => setBuilderFilters((current) => ({ ...current, colors: [] }))}
                >
                  ALL
                </button>
                {COLORS.map((color) => (
                  <button
                    type="button"
                    key={color}
                    className={`chip ${builderFilters.colors.includes(color) ? 'on' : ''} ${color.toLowerCase()}`}
                    onClick={() => setBuilderFilters((current) => ({
                      ...current,
                      colors: current.colors.includes(color)
                        ? current.colors.filter((item) => item !== color)
                        : [...current.colors, color],
                    }))}
                  >
                    {COLOR_CODE[color] ?? color[0]}
                  </button>
                ))}
              </div>
            </div>
            <label className="bld-filter">
              <span className="l">TYPE</span>
              <select value={builderFilters.type} onChange={(event) => setBuilderFilters((current) => ({ ...current, type: event.target.value }))}>
                {TYPES.map((type) => <option key={type} value={type}>{type.toUpperCase()}</option>)}
              </select>
            </label>
            <label className="bld-filter">
              <span className="l">LEVEL</span>
              <select value={builderFilters.level} onChange={(event) => setBuilderFilters((current) => ({ ...current, level: event.target.value }))}>
                {LEVELS.map((level) => <option key={level} value={level}>{level === 'all' ? 'ALL' : `LV${level}`}</option>)}
              </select>
            </label>
            <label className="bld-filter">
              <span className="l">RARITY</span>
              <select value={builderFilters.rarity} onChange={(event) => setBuilderFilters((current) => ({ ...current, rarity: event.target.value }))}>
                {RARITIES.map((rarity) => <option key={rarity} value={rarity}>{rarity.toUpperCase()}</option>)}
              </select>
            </label>
            <label className="bld-filter search">
              <span className="l">SEARCH</span>
              <input
                placeholder="NAME, ID, KEYWORD..."
                value={builderFilters.search}
                onChange={(event) => setBuilderFilters((current) => ({ ...current, search: event.target.value }))}
              />
            </label>
            </div>
            <div className="bld-filters-actions">
            <label className="check">
              <input
                type="checkbox"
                checked={builderFilters.inheritedOnly}
                onChange={(event) => setBuilderFilters((current) => ({ ...current, inheritedOnly: event.target.checked }))}
              />
              INHERITED ONLY
            </label>
            <label className="check">
              <input
                type="checkbox"
                checked={builderFilters.securityOnly}
                onChange={(event) => setBuilderFilters((current) => ({ ...current, securityOnly: event.target.checked }))}
              />
              SECURITY ONLY
            </label>
            <label className="check">
              <input
                type="checkbox"
                checked={builderFilters.legalOnly}
                onChange={(event) => setBuilderFilters((current) => ({ ...current, legalOnly: event.target.checked }))}
              />
              FORMAT-LEGAL ONLY
            </label>
            <button
              type="button"
              className="bld-filter-reset"
              onClick={() => setBuilderFilters(DEFAULT_FILTERS)}
            >
              RESET
            </button>
            </div>
          </section>

          <main className={`bld-main view-${deckBuilderView}`}>
            <aside className="bld-preview">
              {previewCard ? (
                <>
                  <div className="bld-preview-card">
                    <div className={`frame ${builderCardColorClass(previewCard)}`}>
                      <BuilderCardImage card={previewCard} />
                      {previewCard.play_cost && <span className="cost">{previewCard.play_cost}</span>}
                      {previewCard.level && <span className="lvl">L{previewCard.level}</span>}
                    </div>
                  </div>
                  <div className="bld-preview-meta">
                    <div className="row"><span className="k">RARITY</span><span className="v">{previewCard.cardrarity || '-'}</span></div>
                    <div className="row"><span className="k">TYPE</span><span className="v">{previewCard.type}</span></div>
                    <div className="row"><span className="k">IN DECK</span><span className="v">x{cardCount([...mainDeck, ...eggDeck], previewCard.cardnumber)}</span></div>
                  </div>
                  <div className="bld-preview-title">
                    <h5 className="nm">{previewCard.name}</h5>
                    <div className="sub"><span className="set">{previewCard.set_name || '-'}</span><span className="id">{previewCard.cardnumber}</span></div>
                  </div>
                  <div className="bld-preview-effect"><h6>MAIN EFFECT</h6><p>{formatEffect(previewCard.maineffect || 'No main effect text loaded.')}</p></div>
                  {previewCard.soureeffect && <div className="bld-preview-effect"><h6 className="opp">INHERITED EFFECT</h6><p>{formatEffect(previewCard.soureeffect)}</p></div>}
                  {previewCard.linkeffect && <div className="bld-preview-effect"><h6 className="opp">LINK EFFECT</h6><p>{formatEffect(previewCard.linkeffect)}</p></div>}
                </>
              ) : (
                <div className="bld-empty">SEARCH OR SELECT A CARD</div>
              )}
            </aside>

            <section className="bld-pool">
              <div className="bld-pool-head">
                <span>CARD POOL · <span className="v">{visibleCards.length}</span> RESULTS</span>
                <div className="bld-pool-head-right">
                  <div className="bld-view-toggle" role="group" aria-label="Card pool view">
                    <button
                      type="button"
                      className={deckBuilderView === 'inspect' ? 'on' : ''}
                      aria-pressed={deckBuilderView === 'inspect'}
                      onClick={() => setDeckBuilderView('inspect')}
                    >
                      DETAIL
                    </button>
                    <button
                      type="button"
                      className={deckBuilderView === 'browse' ? 'on' : ''}
                      aria-pressed={deckBuilderView === 'browse'}
                      onClick={() => setDeckBuilderView('browse')}
                    >
                      GRID
                    </button>
                    <button
                      type="button"
                      className={deckBuilderView === 'decklist' ? 'on' : ''}
                      aria-pressed={deckBuilderView === 'decklist'}
                      onClick={() => setDeckBuilderView('decklist')}
                    >
                      DECK
                    </button>
                  </div>
                  <div className="legend"><span><i className="in"></i>IN DECK</span><span><i className="hover"></i>HOVER</span></div>
                </div>
              </div>
              <div className="bld-pool-grid">
                {visibleCards.map((card) => {
                  const count = cardCount([...mainDeck, ...eggDeck], card.cardnumber);
                  const leg = legality[card.cardnumber];
                  // Cap per the format's legality when known (banned = 0,
                  // singleton/restricted = 1, …); fall back to the 4-copy rule.
                  const maxCopies = leg ? leg.max_copies : 4;
                  const atCap = count >= maxCopies;
                  const banned = leg ? !leg.legal : false;
                  return (
                    <button
                      type="button"
                      key={`${card.cardnumber}-${card.isAltArt ? 'alt' : 'base'}`}
                      aria-label={cardButtonName(card)}
                      aria-disabled={atCap}
                      className={`bld-card ${builderCardColorClass(card)} ${count > 0 ? 'in-deck' : ''} ${atCap ? 'cap-reached' : ''} ${banned ? 'illegal' : ''} ${previewCard?.cardnumber === card.cardnumber ? 'preview' : ''}`}
                      title={leg?.reason ?? undefined}
                      onMouseEnter={() => setPreviewCard(card)}
                      onFocus={() => setPreviewCard(card)}
                      onClick={() => {
                        if (!atCap) addCardToDeck(card.cardnumber, card, card.isAltArt ?? false);
                      }}
                      onContextMenu={(event) => {
                        event.preventDefault();
                        removeCardFromDeck(card.cardnumber, card.isAltArt ?? false);
                      }}
                    >
                      <BuilderCardImage card={card} />
                      {card.play_cost && <span className="cost">{card.play_cost}</span>}
                      {card.level && <span className="lvl">L{card.level}</span>}
                      <span className="nm">{card.name}</span>
                      <span className="id">{card.cardnumber}</span>
                      {count > 0 && <span className="ct">{atCap ? 'MAX' : `x${count}`}</span>}
                      {banned && <span className="bld-legal banned">BANNED</span>}
                      {!banned && leg && leg.max_copies === 1 && (
                        <span className="bld-legal limit">×1</span>
                      )}
                    </button>
                  );
                })}
                {visibleCards.length === 0 && <div className="bld-empty pool-empty">NO CARDS MATCH FILTERS</div>}
              </div>
              <div className="bld-pool-foot"><span>CLICK = ADD · RIGHT-CLICK = REMOVE</span></div>
            </section>

            <aside className="bld-deck">
              <div className="bld-deck-head"><span>DECK CONTENTS</span><span className="v">{counts.total}/55</span></div>
              <div className={`bld-deck-icon ${explicitIconStillPresent ? 'selected' : 'auto'}`}>
                <div className={`bld-deck-icon-art ${builderCardColorClass(selectedDeckIconEntry?.cardData)}`}>
                  {selectedDeckIconEntry?.cardData ? (
                    <BuilderCardImage
                      card={{ ...selectedDeckIconEntry.cardData, isAltArt: selectedDeckIconEntry.isAltArt }}
                    />
                  ) : (
                    <span>ICON</span>
                  )}
                </div>
                <div className="bld-deck-icon-copy">
                  <span>DECK ICON</span>
                  <strong>{selectedDeckIconEntry?.cardData?.name ?? resolvedDeckIconCardId ?? 'None'}</strong>
                  <small>{explicitIconStillPresent ? 'SELECTED' : resolvedDeckIconCardId ? 'AUTO' : 'EMPTY'}</small>
                </div>
              </div>
              <div className="bld-deck-tabs">
                <button type="button" className={activeSection === 'main' ? 'on' : ''} onClick={() => setActiveSection('main')}>MAIN <span className="ct">{counts.main}</span></button>
                <button type="button" className={activeSection === 'egg' ? 'on' : ''} onClick={() => setActiveSection('egg')}>EGG <span className="ct">{counts.egg}</span></button>
              </div>
              {!embedded && <CurveStrip onFocusCard={handleFocusCard} />}
              <div className="bld-deck-list">
                  <section className="bld-section">
                    <div className="bld-section-head">
                      <span>
                        {activeSection === 'egg'
                          ? (!embedded && archDrawerOpen ? 'EGG DECK (LOCKED)' : 'EGG DECK')
                          : 'MAIN DECK'}
                      </span>
                      <span className="ct">{activeCards.reduce((sum, entry) => sum + entry.count, 0)} / {activeExpected}</span>
                    </div>
                    {visibleSections.map((section) => (
                      <div key={section.label} className="bld-subsection">
                        <div className="bld-subsection-head">{section.label} <span>{section.total}</span></div>
                        {section.entries.map((entry) => {
                          const totalCount = cardCount([...mainDeck, ...eggDeck], entry.cardId);
                          const isDeckIcon = resolvedDeckIconCardId === entry.cardId;
                          const isLocked = Boolean(cardConstraints[entry.cardId]?.locked);
                          const diffDelta = activeSection === 'main' ? previewDiff.deltaByCardId[entry.cardId] ?? 0 : 0;
                          return (
                            <div
                              key={`${entry.cardId}-${entry.isAltArt ? 'alt' : 'base'}`}
                              className={`bld-row ${isDeckIcon ? 'deck-icon-row' : ''} ${isLocked ? 'arch-locked-row' : ''}`}
                              onMouseEnter={() => entry.cardData && setPreviewCard(entry.cardData)}
                            >
                              <span className="ct">x{entry.count}</span>
                              <span className={`bld-row-thumb ${builderCardColorClass(entry.cardData)}`}>
                                {entry.cardData ? (
                                  <BuilderCardImage card={{ ...entry.cardData, isAltArt: entry.isAltArt }} />
                                ) : (
                                  <span>{entry.cardId}</span>
                                )}
                              </span>
                              <div className="nm">
                                {entry.cardData?.name ?? entry.cardId}
                                {diffDelta !== 0 && (
                                  <span
                                    className={`arch-diff-badge ${diffDelta > 0 ? 'add' : 'rem'}`}
                                    aria-label={`Swap diff ${diffDelta > 0 ? `+${diffDelta}` : diffDelta}`}
                                  >
                                    {diffDelta > 0 ? `+${diffDelta}` : diffDelta}
                                  </span>
                                )}
                                <small>{entry.cardId} · {entry.cardData?.type?.toUpperCase() ?? 'CARD'}</small>
                              </div>
                              <span className="cost">{entry.cardData?.play_cost ? `C${entry.cardData.play_cost}` : '-'}</span>
                              <span className="lvl">{entry.cardData?.level ? `L${entry.cardData.level}` : entry.cardData?.type === 'Option' ? 'OPT' : 'TMR'}</span>
                              {!embedded && archDrawerOpen && activeSection === 'main' && (
                                <button
                                  type="button"
                                  className={`arch-lock-btn ${isLocked ? 'on' : ''}`}
                                  title={isLocked ? `Locked at x${totalCount} (click to unlock)` : 'Lock card count for Architect tuning'}
                                  aria-label={isLocked ? `Unlock ${entry.cardData?.name ?? entry.cardId}` : `Lock ${entry.cardData?.name ?? entry.cardId}`}
                                  aria-pressed={isLocked}
                                  onClick={() => toggleCardLock(entry.cardId, totalCount)}
                                >
                                  {isLocked ? '🔒' : '🔓'}
                                </button>
                              )}
                              <button
                                type="button"
                                className={`icon-pick ${isDeckIcon ? 'on' : ''}`}
                                title={isDeckIcon ? 'Deck icon' : 'Use as deck icon'}
                                aria-label={isDeckIcon ? `${entry.cardData?.name ?? entry.cardId} is the deck icon` : `Use ${entry.cardData?.name ?? entry.cardId} as deck icon`}
                                onClick={() => setDeckIconCardId(entry.cardId)}
                              >
                                ◆
                              </button>
                              <div className="actions">
                                <button type="button" onClick={() => removeCardFromDeck(entry.cardId, entry.isAltArt)}>-</button>
                                <button type="button" disabled={totalCount >= 4} onClick={() => entry.cardData && addCardToDeck(entry.cardId, entry.cardData, entry.isAltArt)}>+</button>
                              </div>
                            </div>
                          );
                        })}
                      </div>
                    ))}
                    {activeSection === 'main' && previewDiff.ghostAdds.length > 0 && (
                      <div className="bld-subsection" aria-label="Proposed additions">
                        <div className="bld-subsection-head">PROPOSED ADDITIONS <span>+{previewDiff.ghostAdds.reduce((s, g) => s + g.delta, 0)}</span></div>
                        {previewDiff.ghostAdds.map((ghost) => (
                          <div
                            key={`ghost-${ghost.cardId}`}
                            className="bld-row arch-ghost-row"
                            onClick={() => handleFocusCard(ghost.cardId)}
                            onMouseEnter={() => ghost.cardData && setPreviewCard(ghost.cardData)}
                          >
                            <span className="ct">+{ghost.delta}</span>
                            <span className={`bld-row-thumb ${builderCardColorClass(ghost.cardData)}`}>
                              {ghost.cardData ? (
                                <BuilderCardImage card={ghost.cardData} />
                              ) : (
                                <span>{ghost.cardId}</span>
                              )}
                            </span>
                            <div className="nm">
                              {ghost.cardData?.name ?? ghost.cardId}
                              <span className="arch-diff-badge add">+{ghost.delta}</span>
                              <small>{ghost.cardId} · PROPOSED ADD</small>
                            </div>
                            <span className="cost">{ghost.cardData?.play_cost ? `C${ghost.cardData.play_cost}` : '-'}</span>
                            <span className="lvl">{ghost.cardData?.level ? `L${ghost.cardData.level}` : 'NEW'}</span>
                            <span />
                            <span />
                          </div>
                        ))}
                      </div>
                    )}
                    {activeCards.length === 0 && <div className="bld-empty">EMPTY</div>}
                  </section>
                <ValidationPanelInline validationResult={validationResult} />
              </div>
            </aside>
          </main>
        </div>
        <ImportExport isOpen={showImport} onClose={() => setShowImport(false)} />
        {!embedded && (
          <ArchitectDrawer
            mainDeck={mainDeck}
            eggDeck={eggDeck}
            deckName={deckName}
            onFocusCard={handleFocusCard}
            onApplyPlan={(plan) => { void handleApplyPlan(plan); }}
            onUndoAppliedPlan={handleUndoAppliedPlan}
          />
        )}
    </>
  );

  if (embedded) {
    return <div className="deck-builder-app bld-embedded">{body}</div>;
  }

  return (
    <div className="deck-builder-page">
      <div className="deck-builder-app">{body}</div>
    </div>
  );
}

export function DeckBuilderPage() {
  return <DeckBuilderWorkbench />;
}
