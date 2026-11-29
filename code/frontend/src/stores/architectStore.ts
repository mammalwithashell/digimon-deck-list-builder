import { create } from 'zustand';
import type {
  CardConstraintDto,
  CurveGuardrailsDto,
  CurveResponse,
  DeckEvalReport,
  DigiLabStoreInfo,
  JobStatusResponse,
  MetaFieldSnapshot,
  PilotOption,
  ProposeResponse,
  RosterOverride,
  VerifyResult,
} from '@/api/architectApi';
import type { DeckEntry } from '@/types/deck';

export type ArchitectTab = 'meta' | 'diagnostics' | 'proposals';

const EMPTY_ROSTER_OVERRIDE: RosterOverride = {
  exclude_players: [],
  confirm_players: [],
  archetype_weight_overrides: {},
  walkin_prior: null,
};

interface ArchitectStore {
  drawerOpen: boolean;
  activeTab: ArchitectTab;
  curveExpanded: boolean;

  // Live hypergeometric curve state
  liveCurve: CurveResponse | null;
  curveLoading: boolean;
  curveError: string | null;

  // Local meta field state
  stores: DigiLabStoreInfo[];
  digilabAvailable: boolean | null;
  fieldSnapshot: MetaFieldSnapshot | null;
  fieldLoading: boolean;
  fieldError: string | null;
  rosterOverride: RosterOverride;

  // Per-card lock / min-max constraints & curve guardrails
  cardConstraints: Record<string, CardConstraintDto>;
  curveGuardrails: CurveGuardrailsDto;

  // Pilot evaluation state
  pilots: PilotOption[];
  selectedPilotId: string;
  selectedOpponentPolicy: string;
  evalGames: number;
  activeJob: JobStatusResponse | null;
  evalReport: DeckEvalReport | null;
  evalError: string | null;

  // Proposals, diff preview, verification & 1-click undo
  proposeResponse: ProposeResponse | null;
  proposeLoading: boolean;
  proposeError: string | null;
  activePreviewPlanId: string | null;
  verifyJob: JobStatusResponse | null;
  verifyResult: VerifyResult | null;
  verifyError: string | null;
  lastAppliedMainDeck: DeckEntry[] | null;

  // Actions
  setDrawerOpen: (open: boolean) => void;
  setActiveTab: (tab: ArchitectTab) => void;
  setCurveExpanded: (expanded: boolean) => void;

  setLiveCurve: (curve: CurveResponse | null, error?: string | null) => void;
  setCurveLoading: (loading: boolean) => void;

  setStores: (stores: DigiLabStoreInfo[], digilabAvailable: boolean) => void;
  setFieldSnapshot: (snapshot: MetaFieldSnapshot | null, error?: string | null) => void;
  setFieldLoading: (loading: boolean) => void;
  setRosterOverride: (override: RosterOverride) => void;
  clearRosterOverride: () => void;

  toggleCardLock: (cardId: string, currentCount: number) => void;
  setCardConstraint: (cardId: string, constraint: CardConstraintDto | null) => void;
  clearConstraints: () => void;
  setCurveGuardrails: (guardrails: CurveGuardrailsDto) => void;

  setPilots: (pilots: PilotOption[]) => void;
  setSelectedPilotId: (id: string) => void;
  setSelectedOpponentPolicy: (id: string) => void;
  setEvalGames: (games: number) => void;
  setActiveJob: (job: JobStatusResponse | null) => void;
  setEvalReport: (report: DeckEvalReport | null, error?: string | null) => void;

  setProposeResponse: (res: ProposeResponse | null, error?: string | null) => void;
  setProposeLoading: (loading: boolean) => void;
  setActivePreviewPlanId: (planId: string | null) => void;
  setVerifyJob: (job: JobStatusResponse | null) => void;
  setVerifyResult: (res: VerifyResult | null, error?: string | null) => void;
  setLastAppliedMainDeck: (entries: DeckEntry[] | null) => void;
  resetArchitectState: () => void;
}

export const useArchitectStore = create<ArchitectStore>((set) => ({
  drawerOpen: false,
  activeTab: 'meta',
  curveExpanded: false,

  liveCurve: null,
  curveLoading: false,
  curveError: null,

  stores: [],
  digilabAvailable: null,
  fieldSnapshot: null,
  fieldLoading: false,
  fieldError: null,
  rosterOverride: { ...EMPTY_ROSTER_OVERRIDE },

  cardConstraints: {},
  curveGuardrails: {},

  pilots: [],
  selectedPilotId: 'greedy',
  selectedOpponentPolicy: 'greedy',
  evalGames: 50,
  activeJob: null,
  evalReport: null,
  evalError: null,

  proposeResponse: null,
  proposeLoading: false,
  proposeError: null,
  activePreviewPlanId: null,
  verifyJob: null,
  verifyResult: null,
  verifyError: null,
  lastAppliedMainDeck: null,

  setDrawerOpen: (open) => set({ drawerOpen: open }),
  setActiveTab: (tab) => set({ activeTab: tab }),
  setCurveExpanded: (expanded) => set({ curveExpanded: expanded }),

  setLiveCurve: (curve, error = null) => set({ liveCurve: curve, curveError: error, curveLoading: false }),
  setCurveLoading: (loading) => set({ curveLoading: loading }),

  setStores: (stores, digilabAvailable) => set({ stores, digilabAvailable }),
  setFieldSnapshot: (snapshot, error = null) =>
    set({ fieldSnapshot: snapshot, fieldError: error, fieldLoading: false }),
  setFieldLoading: (loading) => set({ fieldLoading: loading }),
  setRosterOverride: (override) => set({ rosterOverride: override }),
  clearRosterOverride: () => set({ rosterOverride: { ...EMPTY_ROSTER_OVERRIDE } }),

  toggleCardLock: (cardId, currentCount) =>
    set((s) => {
      const next = { ...s.cardConstraints };
      const existing = next[cardId];
      if (existing?.locked) {
        delete next[cardId];
      } else {
        next[cardId] = {
          min_count: currentCount,
          max_count: currentCount,
          locked: true,
          locked_count: currentCount,
        };
      }
      return { cardConstraints: next };
    }),

  setCardConstraint: (cardId, constraint) =>
    set((s) => {
      const next = { ...s.cardConstraints };
      if (constraint === null) {
        delete next[cardId];
      } else {
        next[cardId] = constraint;
      }
      return { cardConstraints: next };
    }),

  clearConstraints: () => set({ cardConstraints: {} }),
  setCurveGuardrails: (guardrails) => set({ curveGuardrails: guardrails }),

  setPilots: (pilots) => set({ pilots }),
  setSelectedPilotId: (id) => set({ selectedPilotId: id }),
  setSelectedOpponentPolicy: (id) => set({ selectedOpponentPolicy: id }),
  setEvalGames: (games) => set({ evalGames: games }),
  setActiveJob: (job) => set({ activeJob: job }),
  setEvalReport: (report, error = null) => set({ evalReport: report, evalError: error }),

  setProposeResponse: (res, error = null) =>
    set({ proposeResponse: res, proposeError: error, proposeLoading: false, activePreviewPlanId: null }),
  setProposeLoading: (loading) => set({ proposeLoading: loading }),
  setActivePreviewPlanId: (planId) => set({ activePreviewPlanId: planId }),
  setVerifyJob: (job) => set({ verifyJob: job }),
  setVerifyResult: (res, error = null) => set({ verifyResult: res, verifyError: error }),
  setLastAppliedMainDeck: (entries) => set({ lastAppliedMainDeck: entries }),

  resetArchitectState: () =>
    set({
      drawerOpen: false,
      activeTab: 'meta',
      curveExpanded: false,
      liveCurve: null,
      curveLoading: false,
      curveError: null,
      fieldSnapshot: null,
      fieldLoading: false,
      fieldError: null,
      rosterOverride: { ...EMPTY_ROSTER_OVERRIDE },
      cardConstraints: {},
      curveGuardrails: {},
      activeJob: null,
      evalReport: null,
      evalError: null,
      proposeResponse: null,
      proposeLoading: false,
      proposeError: null,
      activePreviewPlanId: null,
      verifyJob: null,
      verifyResult: null,
      verifyError: null,
      lastAppliedMainDeck: null,
    }),
}));
