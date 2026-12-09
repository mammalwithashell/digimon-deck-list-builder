import { useMemo, useState } from 'react';
import type {
  MetaFieldSnapshot,
  RosterConfirmEntry,
  RosterOverride,
} from '@/api/architectApi';

interface RosterOverrideModalProps {
  isOpen: boolean;
  fieldSnapshot: MetaFieldSnapshot | null;
  currentOverride: RosterOverride;
  onClose: () => void;
  onApply: (override: RosterOverride) => void;
}

interface KnownPlayerRow {
  playerName: string;
  primaryArchetype: string;
  defaultAttendance: number;
}

export function RosterOverrideModal({
  isOpen,
  fieldSnapshot,
  currentOverride,
  onClose,
  onApply,
}: RosterOverrideModalProps) {
  const [excludePlayers, setExcludePlayers] = useState<string[]>(currentOverride.exclude_players);
  const [confirmPlayers, setConfirmPlayers] = useState<RosterConfirmEntry[]>(
    currentOverride.confirm_players,
  );
  const [walkinPriorInput, setWalkinPriorInput] = useState<string>(
    currentOverride.walkin_prior !== null ? String(Math.round(currentOverride.walkin_prior * 100)) : '',
  );
  const [newPlayerName, setNewPlayerName] = useState('');
  const [newPlayerArch, setNewPlayerArch] = useState('');
  const [newPlayerProb, setNewPlayerProb] = useState('100');

  const knownPlayers = useMemo<KnownPlayerRow[]>(() => {
    if (!fieldSnapshot) return [];
    const byPlayer = new Map<string, KnownPlayerRow & { maxWeight: number }>();
    for (const opp of fieldSnapshot.opponents) {
      for (const c of opp.contributors) {
        const existing = byPlayer.get(c.player_name);
        if (!existing || c.effective_weight > existing.maxWeight) {
          byPlayer.set(c.player_name, {
            playerName: c.player_name,
            primaryArchetype: opp.archetype,
            defaultAttendance: c.attendance_prob,
            maxWeight: c.effective_weight,
          });
        }
      }
    }
    return Array.from(byPlayer.values())
      .sort((a, b) => b.maxWeight - a.maxWeight)
      .map(({ playerName, primaryArchetype, defaultAttendance }) => ({
        playerName,
        primaryArchetype,
        defaultAttendance,
      }));
  }, [fieldSnapshot]);

  const archetypeOptions = useMemo(
    () => (fieldSnapshot ? fieldSnapshot.opponents.map((o) => o.archetype) : []),
    [fieldSnapshot],
  );

  if (!isOpen) return null;

  const isExcluded = (name: string) =>
    excludePlayers.some((p) => p.toLowerCase() === name.toLowerCase());

  const getConfirmed = (name: string) =>
    confirmPlayers.find((p) => p.player_name.toLowerCase() === name.toLowerCase());

  const toggleExclude = (name: string) => {
    if (isExcluded(name)) {
      setExcludePlayers((prev) => prev.filter((p) => p.toLowerCase() !== name.toLowerCase()));
    } else {
      setExcludePlayers((prev) => [...prev, name]);
      setConfirmPlayers((prev) =>
        prev.filter((p) => p.player_name.toLowerCase() !== name.toLowerCase()),
      );
    }
  };

  const toggleConfirmKnown = (row: KnownPlayerRow) => {
    const existing = getConfirmed(row.playerName);
    if (existing) {
      setConfirmPlayers((prev) =>
        prev.filter((p) => p.player_name.toLowerCase() !== row.playerName.toLowerCase()),
      );
    } else {
      setExcludePlayers((prev) =>
        prev.filter((p) => p.toLowerCase() !== row.playerName.toLowerCase()),
      );
      setConfirmPlayers((prev) => [
        ...prev,
        {
          player_name: row.playerName,
          archetype: row.primaryArchetype,
          attendance_prob: 1.0,
        },
      ]);
    }
  };

  const updateConfirmedArchetype = (name: string, archetype: string) => {
    setConfirmPlayers((prev) =>
      prev.map((p) =>
        p.player_name.toLowerCase() === name.toLowerCase() ? { ...p, archetype } : p,
      ),
    );
  };

  const handleAddConfirmed = () => {
    const name = newPlayerName.trim();
    const arch = newPlayerArch.trim();
    if (!name || !arch) return;
    const probNum = Math.min(100, Math.max(5, Number(newPlayerProb) || 100)) / 100;
    setExcludePlayers((prev) => prev.filter((p) => p.toLowerCase() !== name.toLowerCase()));
    setConfirmPlayers((prev) => [
      ...prev.filter((p) => p.player_name.toLowerCase() !== name.toLowerCase()),
      { player_name: name, archetype: arch, attendance_prob: probNum },
    ]);
    setNewPlayerName('');
    setNewPlayerArch('');
    setNewPlayerProb('100');
  };

  const handleClear = () => {
    setExcludePlayers([]);
    setConfirmPlayers([]);
    setWalkinPriorInput('');
  };

  const handleApply = () => {
    const trimmed = walkinPriorInput.trim();
    const parsedWalkin =
      trimmed === '' ? null : Math.min(1, Math.max(0, Number(trimmed) / 100));
    onApply({
      exclude_players: excludePlayers,
      confirm_players: confirmPlayers,
      archetype_weight_overrides: currentOverride.archetype_weight_overrides ?? {},
      walkin_prior: Number.isFinite(parsedWalkin) ? parsedWalkin : null,
    });
    onClose();
  };

  return (
    <div className="arch-modal-backdrop" role="dialog" aria-modal="true" aria-label="Edit Monday Roster">
      <div className="arch-modal">
        <header className="arch-modal-head">
          <div>
            <span className="eyebrow">STORE NIGHT OVERRIDE</span>
            <h3>EDIT EXPECTED ROSTER</h3>
          </div>
          <button type="button" className="arch-close-btn" onClick={onClose} aria-label="Close roster modal">
            ×
          </button>
        </header>

        <div className="arch-modal-body">
          <p className="arch-help">
            Mark regulars who are out tonight or confirm what someone told you they are bringing.
            Confirmed players override DigiLab history for this snapshot.
          </p>

          {knownPlayers.length > 0 && (
            <section className="arch-roster-section">
              <h4>KNOWN REGULARS ({knownPlayers.length})</h4>
              <div className="arch-roster-list">
                {knownPlayers.map((row) => {
                  const excluded = isExcluded(row.playerName);
                  const confirmed = getConfirmed(row.playerName);
                  return (
                    <div key={row.playerName} className={`arch-roster-row ${excluded ? 'excluded' : ''}`}>
                      <div className="info">
                        <strong>{row.playerName}</strong>
                        <small>
                          Default: {row.primaryArchetype} · {Math.round(row.defaultAttendance * 100)}% att.
                        </small>
                      </div>
                      <div className="controls">
                        <button
                          type="button"
                          className={`arch-chip ${confirmed ? 'on good' : ''}`}
                          onClick={() => toggleConfirmKnown(row)}
                        >
                          {confirmed ? 'CONFIRMED' : 'CONFIRM'}
                        </button>
                        <button
                          type="button"
                          className={`arch-chip ${excluded ? 'on bad' : ''}`}
                          onClick={() => toggleExclude(row.playerName)}
                        >
                          {excluded ? 'OUT' : 'EXCLUDE'}
                        </button>
                      </div>
                      {confirmed && (
                        <div className="arch-roster-override-arch">
                          <label>
                            <span>Deck:</span>
                            <input
                              type="text"
                              list="arch-known-archetypes"
                              value={confirmed.archetype}
                              onChange={(e) =>
                                updateConfirmedArchetype(row.playerName, e.target.value)
                              }
                            />
                          </label>
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            </section>
          )}

          <section className="arch-roster-section">
            <h4>ADD CONFIRMED PLAYER</h4>
            <div className="arch-roster-add">
              <input
                type="text"
                placeholder="Player name (e.g. Alex)"
                aria-label="Confirmed player name"
                value={newPlayerName}
                onChange={(e) => setNewPlayerName(e.target.value)}
              />
              <input
                type="text"
                list="arch-known-archetypes"
                placeholder="Archetype (e.g. Rocks)"
                aria-label="Confirmed player archetype"
                value={newPlayerArch}
                onChange={(e) => setNewPlayerArch(e.target.value)}
              />
              <input
                type="number"
                min={5}
                max={100}
                step={5}
                aria-label="Attendance percentage"
                value={newPlayerProb}
                onChange={(e) => setNewPlayerProb(e.target.value)}
                title="Attendance probability (%)"
              />
              <button type="button" className="btn btn-opp" onClick={handleAddConfirmed}>
                ADD
              </button>
            </div>
            <datalist id="arch-known-archetypes">
              {archetypeOptions.map((a) => (
                <option key={a} value={a} />
              ))}
            </datalist>

            {confirmPlayers.length > 0 && (
              <div className="arch-roster-tags">
                {confirmPlayers.map((c) => (
                  <span key={c.player_name} className="arch-tag good">
                    {c.player_name} → {c.archetype} ({Math.round(c.attendance_prob * 100)}%)
                    <button
                      type="button"
                      onClick={() =>
                        setConfirmPlayers((prev) =>
                          prev.filter((p) => p.player_name !== c.player_name),
                        )
                      }
                      aria-label={`Remove ${c.player_name}`}
                    >
                      ×
                    </button>
                  </span>
                ))}
              </div>
            )}
          </section>

          <section className="arch-roster-section">
            <label className="arch-walkin-row">
              <span>WALK-IN / UNKNOWN FIELD PRIOR OVERRIDE (%)</span>
              <input
                type="number"
                min={0}
                max={100}
                step={1}
                placeholder="Default"
                value={walkinPriorInput}
                onChange={(e) => setWalkinPriorInput(e.target.value)}
              />
            </label>
          </section>
        </div>

        <footer className="arch-modal-foot">
          <button type="button" className="btn btn-ghost" onClick={handleClear}>
            CLEAR ALL
          </button>
          <div className="right">
            <button type="button" className="btn btn-ghost" onClick={onClose}>
              CANCEL
            </button>
            <button type="button" className="btn btn-primary" onClick={handleApply}>
              APPLY &amp; REBUILD
            </button>
          </div>
        </footer>
      </div>
    </div>
  );
}
