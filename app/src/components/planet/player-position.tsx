// The centre of an area from the position that the game shows of the player. The
// user copies or types the text; the app never reads the game. The Rust code
// (`planet_area_player`) reads the text and finds the body.
import { useRef, useState } from "react";
import { planetAreaPlayer, type PlanetPlayerPlace } from "../../lib/commands";
import type { LatitudeLongitude } from "../../lib/planet-area";

interface Props {
  /** Id of the open body. */
  body: string;
  onPlace: (place: LatitudeLongitude) => void;
  onOpenOther: (id: string, place: LatitudeLongitude) => void;
}

export function PlayerPosition({ body, onPlace, onOpenOther }: Props) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** The place, when it is on another body. */
  const [other, setOther] = useState<PlanetPlayerPlace | null>(null);
  // An answer to an older text does not count.
  const asked = useRef(0);

  const change = (next: string) => {
    asked.current += 1;
    setText(next);
    setBusy(false);
    setError(null);
    setOther(null);
  };
  const go = () => {
    if (text.trim() === "" || busy) return;
    const ask = ++asked.current;
    setBusy(true);
    setError(null);
    setOther(null);
    planetAreaPlayer(body, text)
      .then((place) => {
        if (ask !== asked.current) return;
        if (place.body === body) onPlace(place);
        else setOther(place);
      })
      .catch((err) => ask === asked.current && setError(String(err)))
      .finally(() => ask === asked.current && setBusy(false));
  };

  return (
    <div className="flex flex-col gap-1.5">
      <span className="text-xs text-text-sub">Position from the game</span>
      <textarea
        aria-label="Position from the game"
        rows={3}
        placeholder="Zone: nyx1 Pos: -611.9963km 600.8405km 517.6280km"
        value={text}
        onChange={(e) => change(e.target.value)}
        onKeyDown={(e) => {
          if (e.key !== "Enter" || e.shiftKey) return;
          e.preventDefault();
          go();
        }}
        className="bg-surface rounded-md px-3 py-1.5 text-xs text-text placeholder:text-text-faint outline-none focus:ring-1 focus:ring-ring resize-none"
      />
      <button
        disabled={text.trim() === "" || busy}
        onClick={go}
        className="py-1.5 rounded-md text-xs text-text-sub bg-surface hover:bg-surface-hi disabled:text-text-faint disabled:cursor-not-allowed cursor-pointer"
      >
        {busy ? "Finding the place..." : "Go to this position"}
      </button>
      {error && <p className="text-[11px] text-danger leading-relaxed break-words">{error}</p>}
      {other && (
        <div className="flex flex-col gap-1.5">
          <p className="text-[11px] text-warning leading-relaxed">This position is on {other.name}, which is not the open body.</p>
          <button onClick={() => onOpenOther(other.body, other)} className="py-1.5 rounded-md text-xs bg-accent text-on-accent hover:brightness-110 cursor-pointer">
            Open {other.name}
          </button>
        </div>
      )}
      <p className="text-[11px] text-text-dim leading-relaxed">In the game, open the console and enter r_DisplayInfo 3.</p>
      <p className="text-[11px] text-text-dim leading-relaxed">Paste or type the lines with Zone and Pos, or only the three numbers with km or m.</p>
    </div>
  );
}
