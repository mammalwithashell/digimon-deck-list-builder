import { create } from 'zustand';
import type {
  CardConstraintDto,
  CurveResponse,
  DeckEvalReport,
  DigiLabStoreInfo,
  JobStatusResponse,
  MetaFieldSnapshot,
  PilotOption,
  RosterOverride,
} from '@/api/architectApi';

export type ArchitectTab = 'meta' | 'diagnostics';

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

  // Per-card lock / min-max constraints
  cardConstraints: Record<string, CardConstraintDto>;

  // Pilot evaluation state
  pilots: PilotOption[];
  selectedPilotId: string;
  selectedOpponentPolicy: string;
  evalGames: number;
  activeJob: JobStatusResponse | null;
  evalReport: DeckEvalReport | null;
  evalError: string | null;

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

  setPilots: (pilots: PilotOption[]) => void;
  setSelectedPilotId: (id: string) => void;
  setSelectedOpponentPolicy: (id: string) => void;
  setEvalGames: (games: number) => void;
  setActiveJob: (job: JobStatusResponse | null) => void;
  setEvalReport: (report: DeckEvalReport | null, error?: string | null) => void;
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

  pilots: [],
  selectedPilotId: 'greedy',
  selectedOpponentPolicy: 'greedy',
  evalGames: 50,
  activeJob: null,
  evalReport: null,
  evalError: null,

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

  setPilots: (pilots) => set({ pilots }),
  setSelectedPilotId: (id) => set({ selectedPilotId: id }),
  setSelectedOpponentPolicy: (id) => set({ selectedOpponentPolicy: id }),
  setEvalGames: (games) => set({ evalGames: games }),
  setActiveJob: (job) => set({ activeJob: job }),
  setEvalReport: (report, error = null) => set({ evalReport: report, evalError: error }),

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
      activeJob: null,
      evalReport: null,
      evalError: null,
    }),
}));
