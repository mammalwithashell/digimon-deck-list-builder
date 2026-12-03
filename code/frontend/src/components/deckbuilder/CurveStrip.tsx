import { useArchitectStore } from '@/stores/architectStore';

function pct(value: number): string {
  return `${(value * 100).toFixed(1)}%`;
}

function tierHighGood(value: number, ok: number, warn: number): 'ok' | 'warn' | 'bad' {
  if (value >= ok) return 'ok';
  if (value >= warn) return 'warn';
  return 'bad';
}

function tierLowGood(value: number, ok: number, warn: number): 'ok' | 'warn' | 'bad' {
  if (value <= ok) return 'ok';
  if (value <= warn) return 'warn';
  return 'bad';
}

interface CurveStripProps {
  onFocusCard?: (cardId: string) => void;
}

function fmtDelta(delta: number, higherIsBetter: boolean): { text: string; cls: string } | null {
  if (Math.abs(delta) < 0.0005) return null;
  const sign = delta > 0 ? '+' : '';
  const good = higherIsBetter ? delta > 0 : delta < 0;
  return { text: `${sign}${(delta * 100).toFixed(1)}%`, cls: good ? 'good' : 'bad' };
}

export function CurveStrip({ onFocusCard }: CurveStripProps) {
  const liveCurve = useArchitectStore((s) => s.liveCurve);
  const curveLoading = useArchitectStore((s) => s.curveLoading);
  const curveError = useArchitectStore((s) => s.curveError);
  const curveExpanded = useArchitectStore((s) => s.curveExpanded);
  const setCurveExpanded = useArchitectStore((s) => s.setCurveExpanded);
  const proposeResponse = useArchitectStore((s) => s.proposeResponse);
  const activePreviewPlanId = useArchitectStore((s) => s.activePreviewPlanId);

  const metrics = liveCurve?.curve ?? null;
  const previewCurve =
    activePreviewPlanId && proposeResponse
      ? proposeResponse.plans.find((p) => p.plan_id === activePreviewPlanId)?.curve_after ?? null
      : null;

  const dLv3 = metrics && previewCurve ? fmtDelta(previewCurve.p_lv3_mull - metrics.p_lv3_mull, true) : null;
  const dEgg =
    metrics && previewCurve
      ? fmtDelta(previewCurve.p_egg_matched_lv3_mull - metrics.p_egg_matched_lv3_mull, true)
      : null;
  const dT2 =
    metrics && previewCurve
      ? fmtDelta(previewCurve.p_lv3_and_legal_lv4_t2 - metrics.p_lv3_and_legal_lv4_t2, true)
      : null;
  const dBrick =
    metrics && previewCurve ? fmtDelta(previewCurve.p_brick_mull - metrics.p_brick_mull, false) : null;
  const dWhiff =
    metrics && previewCurve && metrics.searcher_count > 0
      ? fmtDelta(previewCurve.worst_searcher_whiff_rate - metrics.worst_searcher_whiff_rate, false)
      : null;

  return (
    <div className="arch-curve-strip" data-testid="architect-curve-strip">
      <div className="arch-curve-head">
        <span className="arch-curve-title">
          HYPERGEOMETRIC CURVE
          {previewCurve && <span className="arch-curve-spinner"> · DIFF PREVIEW</span>}
          {curveLoading && <span className="arch-curve-spinner"> · UPDATING</span>}
        </span>
        {metrics && (
          <button
            type="button"
            className="arch-curve-toggle"
            aria-expanded={curveExpanded}
            onClick={() => setCurveExpanded(!curveExpanded)}
          >
            {curveExpanded ? 'HIDE ▴' : 'DETAILS ▾'}
          </button>
        )}
      </div>

      {curveError && <div className="arch-curve-msg bad">{curveError}</div>}

      {!metrics && !curveError && (
        <div className="arch-curve-msg">
          {curveLoading ? 'Computing opening hand odds...' : 'Add cards to see exact opening hand & mulligan odds.'}
        </div>
      )}

      {metrics && (
        <>
          <div className="arch-curve-pills">
            <div
              className={`arch-curve-pill ${tierHighGood(metrics.p_lv3_mull, 0.80, 0.70)}`}
              title="Probability of seeing at least one Level 3 Digimon after 1-mulligan"
            >
              <span className="k">LV3 MULL</span>
              <span className="v">{pct(metrics.p_lv3_mull)}</span>
              {dLv3 && <span className={`d ${dLv3.cls}`}>{dLv3.text}</span>}
            </div>
            <div
              className={`arch-curve-pill ${tierHighGood(metrics.p_egg_matched_lv3_mull, 0.75, 0.62)}`}
              title="Probability of seeing a Level 3 Digimon that legally digivolves over your Digi-Eggs after 1-mulligan"
            >
              <span className="k">EGG-MATCH</span>
              <span className="v">{pct(metrics.p_egg_matched_lv3_mull)}</span>
              {dEgg && <span className={`d ${dEgg.cls}`}>{dEgg.text}</span>}
            </div>
            <div
              className={`arch-curve-pill ${tierHighGood(metrics.p_lv3_and_legal_lv4_t2, 0.65, 0.52)}`}
              title="Probability of having a Level 3 plus a color-compatible Level 4 by Turn 2"
            >
              <span className="k">3→4 T2</span>
              <span className="v">{pct(metrics.p_lv3_and_legal_lv4_t2)}</span>
              {dT2 && <span className={`d ${dT2.cls}`}>{dT2.text}</span>}
            </div>
            <div
              className={`arch-curve-pill ${tierLowGood(metrics.p_brick_mull, 0.15, 0.25)}`}
              title="Probability of having no Turn 1 play (Lv.3, cheap Tamer, or live Option) even after mulligan"
            >
              <span className="k">BRICK</span>
              <span className="v">{pct(metrics.p_brick_mull)}</span>
              {dBrick && <span className={`d ${dBrick.cls}`}>{dBrick.text}</span>}
            </div>
            <div
              className={`arch-curve-pill ${
                metrics.searcher_count > 0
                  ? tierLowGood(metrics.worst_searcher_whiff_rate, 0.20, 0.35)
                  : ''
              }`}
              title="Worst-case whiff rate across reveal-top-k searchers in the deck"
            >
              <span className="k">WHIFF</span>
              <span className="v">
                {metrics.searcher_count > 0 ? pct(metrics.worst_searcher_whiff_rate) : '—'}
              </span>
              {dWhiff && <span className={`d ${dWhiff.cls}`}>{dWhiff.text}</span>}
            </div>
          </div>

          {curveExpanded && (
            <div className="arch-curve-details">
              <div className="arch-curve-grid">
                <div><span>LV3 Open (No Mull)</span><strong>{pct(metrics.p_lv3_open)}</strong></div>
                <div><span>T1 Play (Mull)</span><strong>{pct(metrics.p_t1_play_mull)}</strong></div>
                <div><span>3→4→5 Chain T3</span><strong>{pct(metrics.p_lv3_lv4_lv5_chain_t3)}</strong></div>
                <div><span>Lv.6 by Turn 4</span><strong>{pct(metrics.p_lv6_by_t4)}</strong></div>
                <div><span>Tamer by Turn 2</span><strong>{pct(metrics.p_tamer_by_t2)}</strong></div>
                <div><span>Opt Color Live</span><strong>{pct(metrics.p_option_color_live)}</strong></div>
                <div><span>Top-Heavy Open</span><strong>{pct(metrics.p_top_heavy_open)}</strong></div>
                <div><span>Evo Dead-Ends</span><strong>{pct(metrics.evo_dead_end_rate)}</strong></div>
                <div><span>Avg Play / Evo</span><strong>{metrics.mean_play_cost.toFixed(1)} / {metrics.mean_evo_cost.toFixed(1)}</strong></div>
                <div><span>Sec Bombs</span><strong>{pct(metrics.security_bomb_density)}</strong></div>
              </div>

              {metrics.searcher_details.length > 0 && (
                <div className="arch-searchers">
                  <div className="arch-searchers-head">REVEAL-TOP SEARCHERS ({metrics.searcher_count} COPIES)</div>
                  {metrics.searcher_details.map((s) => (
                    <div
                      key={s.card_id}
                      className="arch-searcher-row"
                      onClick={() => onFocusCard?.(s.card_id)}
                      role="button"
                      tabIndex={0}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' || e.key === ' ') {
                          e.preventDefault();
                          onFocusCard?.(s.card_id);
                        }
                      }}
                    >
                      <span className="id">{s.card_id} (x{s.copies})</span>
                      <span className="meta">Top-{s.reveal_k} · {s.hits_in_deck} hits</span>
                      <span className={`whiff ${tierLowGood(s.whiff_rate, 0.20, 0.35)}`}>
                        {pct(s.whiff_rate)} whiff
                      </span>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
        </>
      )}
    </div>
  );
}
