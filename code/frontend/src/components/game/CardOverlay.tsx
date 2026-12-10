import { useEffect } from 'react';
import { Card } from '@/components/shared/Card';
import { KeywordBadges, getKeywordMeta } from '@/components/board/KeywordBadges';
import type { PermanentInfo, SourceInfo } from '@/types/game';
import { useGameStore } from '@/stores/gameStore';
import { useSwipeToDismiss } from '@/hooks/useSwipeToDismiss';
import { COLOR_HEX, COLOR_NAMES } from '@/utils/constants';
import { groupModifiers } from '@/utils/modifierDisplay';
import { CardEffectText } from '@/utils/formatCardText';

interface CardOverlayProps {
  permanent: PermanentInfo | null;
  onClose: () => void;
  /**
   * Right-click (context-menu) a card image in the stack to open it in the
   * enlarged CardDetailOverlay — without closing this panel (DCGO's
   * CardInfo → OpenCardDetail flow).
   */
  onInspectCard?: (cardId: string) => void;
}

/**
 * DCGO-style PermanentDetail panel — floating card detail overlay anchored
 * to the bottom-left. Shows a vertical scrollable card stack with
 * color-coded borders and inline inherited effect text, then the linked
 * cards with their link effect text.
 */
export function CardOverlay({ permanent, onClose, onInspectCard }: CardOverlayProps) {
  const hoveredCard = useGameStore((s) => s.hoveredCard);
  const {
    offsetY,
    isSwiping,
    handlers: swipeHandlers,
  } = useSwipeToDismiss({
    onDismiss: onClose,
    enabled: Boolean(permanent),
  });

  // Dismiss on Escape
  useEffect(() => {
    if (!permanent) return;
    const handleKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', handleKey);
    return () => window.removeEventListener('keydown', handleKey);
  }, [permanent, onClose]);

  // Hover-only preview (no permanent clicked) — desktop only to avoid sticky-hover on touch
  if (!permanent && hoveredCard) {
    return (
      <div className="hidden md:block absolute bottom-4 left-4 z-30 pointer-events-none">
        <Card cardId={hoveredCard} size="inspector" />
      </div>
    );
  }

  if (!permanent) return null;

  const effectiveDp = permanent.dpBreakdown?.total ?? permanent.dp;
  const saValue = 1 + permanent.securityAttackModifier;
  const nonZeroSourceDp = permanent.dpBreakdown.sources.filter((s) => s.value !== 0);
  const hasDpBreakdown =
    permanent.dpBreakdown.total != null &&
    (nonZeroSourceDp.length > 0 || permanent.dpBreakdown.temporary !== 0);

  // Reverse sources so top card (last in array) comes first visually
  const stackSources = [...permanent.sources].reverse();
  // Linked cards (from linkedCardIds), each with its printed link effect —
  // the text this Digimon gains from it (rules 4-2-6).
  const linkedIds = permanent.linkedCardIds ?? [];
  const linkEffects = permanent.linkEffects ?? [];
  // Active modifiers, grouped (immunities / restrictions / stat changes / other)
  const modifierGroups = groupModifiers(permanent.modifiers ?? []);
  const gainedSet = new Set(permanent.keywordBreakdown?.gained ?? []);

  const inspectOnRightClick = (cardId: string) => (e: React.MouseEvent) => {
    e.preventDefault();
    onInspectCard?.(cardId);
  };

  return (
    <div
      data-testid="card-overlay-panel"
      style={
        offsetY > 0
          ? {
              transform: `translateY(${offsetY}px)`,
              transition: isSwiping ? 'none' : 'transform 180ms ease',
            }
          : undefined
      }
      className="absolute bottom-2 left-2 md:bottom-4 md:left-4 z-30 w-[min(340px,calc(100vw-16px))] max-h-[76dvh] md:max-h-[calc(100%-32px)] overflow-hidden bg-[var(--ib-graphite)] border border-[var(--ib-line)] rounded-lg shadow-2xl backdrop-blur-sm animate-overlay-open flex flex-col"
    >
      {/* ── Swipeable Header & mobile grabber ── */}
      <div {...swipeHandlers} className="border-b border-[var(--ib-line)] shrink-0">
        <div className="hs-sheet-grabber" aria-hidden="true" />
        <div className="flex items-center justify-between px-3 py-2">
          <span className="text-sm font-semibold text-[var(--ib-bone)] truncate">
            {permanent.topCardName ?? 'Unknown'}
          </span>
          <button
            data-testid="card-overlay-close"
            onClick={onClose}
            className="min-w-[32px] min-h-[32px] flex items-center justify-center text-[var(--ib-bone-dd)] hover:text-[var(--ib-bone-d)] text-lg leading-none"
          >
            &times;
          </button>
        </div>
      </div>

      {/* ── Stats & Effects Summary ── */}
      <div className="px-3 py-2 border-b border-[var(--ib-line)] shrink-0 space-y-1.5">
        {/* Stat badges */}
        <div className="flex flex-wrap gap-1.5">
          {permanent.level != null && permanent.level > 0 && (
            <span className="px-2 py-0.5 bg-yellow-600/80 text-white text-xs font-bold rounded">
              Lv.{permanent.level}
            </span>
          )}
          {effectiveDp != null && (effectiveDp > 0 || (permanent.level != null && permanent.level > 0)) && (
            <span className="px-2 py-0.5 bg-[var(--ib-panel-2)] text-[var(--ib-bone)] text-xs font-bold rounded">
              {effectiveDp.toLocaleString()} DP
            </span>
          )}
          {permanent.securityAttackModifier !== 0 && (
            <span className="px-2 py-0.5 bg-red-700/80 text-white text-xs font-bold rounded">
              SA{permanent.securityAttackModifier > 0 ? '+' : ''}
              {permanent.securityAttackModifier}
            </span>
          )}
          {linkedIds.length > 0 && (
            <span
              data-testid="overlay-linked-summary"
              className="px-2 py-0.5 bg-purple-700/75 text-purple-100 text-xs font-bold rounded inline-flex items-center gap-1"
            >
              <span aria-hidden="true">🔗</span>
              <span>
                {linkedIds.length} Linked
              </span>
            </span>
          )}
        </div>

        {/* Security Attack line (DCGO style) */}
        <div className="text-[11px] text-[var(--ib-bone-dd)]">
          Security Attack: <span className="text-[var(--ib-bone)] font-medium">{saValue}</span>
        </div>

        {/* Keywords */}
        {permanent.keywords.length > 0 && (
          <KeywordBadges
            keywords={permanent.keywords}
            gainedKeywords={permanent.keywordBreakdown?.gained}
            innateKeywords={permanent.keywordBreakdown?.innate}
            variant="inspector"
          />
        )}

        {/* Active effects summary (readable keyword breakdown with innate vs granted distinction) */}
        {permanent.keywords.length > 0 && (
          <div className="text-[11px] text-[var(--ib-bone-dd)] space-y-0.5">
            {permanent.keywords.map((kw) => {
              const isGained = gainedSet.has(kw);
              const meta = getKeywordMeta(kw);
              return (
                <div key={kw} title={meta.description}>
                  <span className="text-[var(--ib-bone-dd)]">-</span>{' '}
                  <span className={isGained ? 'text-cyan-300 font-medium' : 'text-[var(--ib-bone-d)]'}>
                    {meta.label}
                  </span>
                  <span className="text-[var(--ib-bone-dd)] text-[9px] ml-1">
                    {isGained ? '(granted)' : '(innate)'}
                  </span>
                </div>
              );
            })}
          </div>
        )}

        {/* Active modifiers (immunities, restrictions, stat changes) — DCGO-style */}
        {modifierGroups.length > 0 && (
          <div data-testid="active-modifiers" className="pt-1 mt-1 border-t border-[var(--ib-line)] space-y-1">
            <div className="text-[9px] text-[var(--ib-bone-dd)] font-bold uppercase tracking-wide">
              Active Modifiers
            </div>
            {modifierGroups.map((grp) => (
              <div key={grp.group} className="space-y-0.5">
                {grp.items.map((item, i) => (
                  <div key={`${grp.group}-${i}`} className="text-[11px] flex items-baseline gap-1">
                    <span style={{ color: grp.color }}>•</span>
                    <span className="text-[var(--ib-bone)]">{item.label}</span>
                    {item.expiryHint && (
                      <span className="text-[var(--ib-bone-dd)] text-[9px]">({item.expiryHint})</span>
                    )}
                  </div>
                ))}
              </div>
            ))}
          </div>
        )}
      </div>

      {/* ── Scrollable card stack ── */}
      <div className="flex-1 overflow-y-auto px-3 py-2 space-y-2">
        {/* Top card (large) + main effect */}
        {permanent.topCardId && (
          <div
            className="rounded-lg overflow-hidden"
            style={{ borderLeft: `3px solid ${colorBorder(permanent.colors)}` }}
          >
            <div className="p-2 bg-[var(--ib-panel)]">
              <Card
                cardId={permanent.topCardId}
                size="inspector"
                onContextMenu={inspectOnRightClick(permanent.topCardId)}
              />
              {permanent.mainEffectText && (
                <CardEffectText text={permanent.mainEffectText} className="mt-2" />
              )}
            </div>
          </div>
        )}

        {/* Linked cards — highlighted prominently so active Link Effects are easy to read */}
        {linkedIds.length > 0 && (
          <div data-testid="linked-cards-section" className="space-y-1.5">
            <div className="flex items-center justify-between px-1 pt-1">
              <span className="text-[10px] font-bold uppercase tracking-wider text-purple-300 flex items-center gap-1">
                <span aria-hidden="true">🔗</span>
                <span>Linked Cards ({linkedIds.length})</span>
              </span>
              <span className="text-[9px] text-[var(--ib-bone-dd)]">Right-click to zoom</span>
            </div>
            {linkedIds.map((cardId, i) => {
              const linkEffect = linkEffects.find((e) => e.linkIndex === i);
              return (
                <div
                  key={`link-${cardId}-${i}`}
                  data-testid="linked-card"
                  className="rounded-lg overflow-hidden border border-purple-500/40"
                  style={{ borderLeft: '3px solid #a855f7' }}
                >
                  <div className="p-2 bg-purple-950/35">
                    <div className="flex items-center justify-between gap-2 mb-1.5">
                      <div className="flex items-center gap-1.5 min-w-0">
                        <span className="px-1.5 py-0.5 rounded bg-purple-600/80 text-white text-[9px] font-bold uppercase shrink-0">
                          Linked #{i + 1}
                        </span>
                        {linkEffect?.cardName && (
                          <span className="text-[11px] font-semibold text-purple-100 truncate">
                            {linkEffect.cardName}
                          </span>
                        )}
                      </div>
                      <span className="text-[10px] font-mono text-purple-300 shrink-0">{cardId}</span>
                    </div>
                    <div className="flex items-start gap-2">
                      <Card
                        cardId={cardId}
                        cardName={linkEffect?.cardName ?? undefined}
                        size="md"
                        onContextMenu={inspectOnRightClick(cardId)}
                      />
                      {linkEffect && (
                        <div className="flex-1 min-w-0 pt-0.5">
                          <div className="text-[9px] text-purple-300 font-bold uppercase mb-0.5">
                            Link Effect
                          </div>
                          <CardEffectText text={linkEffect.text} />
                        </div>
                      )}
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {/* Source cards (non-top, in stack order) */}
        {stackSources
          .filter((src) => !src.isTop)
          .map((src, i) => (
            <StackCardEntry
              key={`${src.cardId}-${i}`}
              source={src}
              onInspectCard={onInspectCard}
            />
          ))}
      </div>

      {/* ── DP Breakdown (bottom) ── */}
      {hasDpBreakdown && (
        <div className="px-3 py-2 border-t border-[var(--ib-line)] shrink-0">
          <div className="text-[10px] text-[var(--ib-bone-dd)] mb-0.5">DP Breakdown</div>
          <div className="flex flex-wrap gap-x-3 gap-y-0.5 text-[11px]">
            <span className="text-[var(--ib-bone-dd)]">
              Base: <span className="text-[var(--ib-bone)]">{permanent.dpBreakdown.base ?? 0}</span>
            </span>
            {nonZeroSourceDp.map((src, i) => (
              <span key={`${src.cardId}-${i}`} className="text-[var(--ib-bone-dd)]">
                {src.cardName ?? src.cardId}:{' '}
                <span className="text-cyan-300">{src.value > 0 ? `+${src.value}` : src.value}</span>
              </span>
            ))}
            {permanent.dpBreakdown.temporary !== 0 && (
              <span className="text-[var(--ib-bone-dd)]">
                Temp:{' '}
                <span className="text-amber-300">
                  {permanent.dpBreakdown.temporary > 0
                    ? `+${permanent.dpBreakdown.temporary}`
                    : permanent.dpBreakdown.temporary}
                </span>
              </span>
            )}
            <span className="text-[var(--ib-bone-d)] font-medium">
              = {permanent.dpBreakdown.total?.toLocaleString()}
            </span>
          </div>
        </div>
      )}
    </div>
  );
}

/** Single card entry in the digivolution stack, matching DCGO's CardInfo. */
function StackCardEntry({
  source,
  onInspectCard,
}: {
  source: SourceInfo;
  onInspectCard?: (cardId: string) => void;
}) {
  const borderColor = colorBorder(source.colors);
  const hasInherited = source.inheritedEffectText.trim().length > 0;

  // Hidden / face-down source (opponent's cards)
  if (!source.cardId) {
    return (
      <div
        className="rounded-lg overflow-hidden"
        style={{ borderLeft: '3px solid #6b7280' }}
      >
        <div className="p-2 bg-[var(--ib-panel)] text-center text-[var(--ib-bone-dd)] text-sm py-6">
          ???
        </div>
      </div>
    );
  }

  return (
    <div
      className="rounded-lg overflow-hidden"
      style={{ borderLeft: `3px solid ${borderColor}` }}
    >
      <div className="p-2 bg-[var(--ib-panel)]">
        <div className="flex items-start gap-2">
          <Card
            cardId={source.cardId}
            size="md"
            onContextMenu={(e) => {
              e.preventDefault();
              onInspectCard?.(source.cardId);
            }}
          />
          {hasInherited && (
            <div className="flex-1 min-w-0 pt-1">
              <div className="text-[9px] text-amber-500 font-bold uppercase mb-0.5">
                Inherited Effect
              </div>
              <CardEffectText text={source.inheritedEffectText} />
            </div>
          )}
        </div>
        {source.cardName && (
          <div className="text-[10px] text-[var(--ib-bone-dd)] mt-1 truncate">{source.cardName}</div>
        )}
      </div>
    </div>
  );
}

/** Get CSS border color from card color enum values. */
function colorBorder(colors: number[] | undefined): string {
  if (!colors || colors.length === 0) return '#6b7280'; // gray fallback
  const colorVal = colors[0];
  if (colorVal === undefined) return '#6b7280';
  const name = COLOR_NAMES[colorVal];
  if (!name) return '#6b7280';
  return COLOR_HEX[name] ?? '#6b7280';
}
