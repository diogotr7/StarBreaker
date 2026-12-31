// Choose one area of a planet or moon for the export: on a globe, by a place
// search, by the position that the game shows (`PlayerPosition`) or by numbers. The globe is too rough to aim with, so a preview shows
// the area from above. Three switches add the rocks, trees and plants of the
// game. All pictures, the cost, the number of objects and the limits come from
// the Rust code of the export (`planet_area_commands.rs`).
import { useEffect, useState } from "react";
import { ArrowLeft } from "lucide-react";
import {
  planetAreaClose,
  planetAreaCost,
  planetAreaGlobe,
  planetAreaObjects,
  planetAreaOpen,
  planetAreaPreview,
  type PlanetArea,
  type PlanetAreaBody,
  type PlanetAreaCost,
  type PlanetBody,
  type PlanetObjectCount,
  type PlanetObjects,
} from "../../lib/commands";
import { NO_OBJECTS, OBJECT_SWITCHES, chosenObjects, findPlaces, placeWithin, rounded, type LatitudeLongitude } from "../../lib/planet-area";
import { usePlanetStore } from "../../stores/planet-store";
import { AreaGlobe } from "./area-globe";
import { NumberField } from "./number-field";
import { PlayerPosition } from "./player-position";

/** Width of a new area in metres. */
const FIRST_WIDTH = 10_000;
const NARROWEST = 100;
/** The preview and the count of the objects wait this long for the next change, in milliseconds. */
const CHANGE_DELAY = 150;

const gigabytes = (bytes: number) => `${(bytes / 1e9).toFixed(bytes < 1e9 ? 2 : 1)} GB`;

function AreaPreview({ body, area, radius, onPick }: { body: string; area: PlanetArea; radius: number; onPick: (place: LatitudeLongitude) => void }) {
  const [picture, setPicture] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { latitude, longitude, width } = area;

  useEffect(() => {
    let live = true;
    const timer = setTimeout(() => {
      planetAreaPreview(body, { latitude, longitude, width, detail: null })
        .then((blob) => {
          if (!live) return;
          setPicture(URL.createObjectURL(blob));
          setError(null);
        })
        .catch((err) => live && setError(String(err)));
    }, CHANGE_DELAY);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [body, latitude, longitude, width]);
  useEffect(() => () => void (picture && URL.revokeObjectURL(picture)), [picture]);

  const pick = (event: React.MouseEvent) => {
    const box = event.currentTarget.getBoundingClientRect();
    onPick(placeWithin(area, radius, (event.clientX - box.left) / box.width - 0.5, 0.5 - (event.clientY - box.top) / box.height));
  };

  return (
    <div className="flex flex-col gap-1.5">
      <span className="text-xs text-text-sub">From above, north at the top</span>
      <div onClick={pick} title="Click to move the centre here" className="relative aspect-square rounded-md overflow-hidden bg-bg-deep cursor-crosshair">
        {picture && <img src={picture} alt="The area from above" draggable={false} className="w-full h-full" />}
        {!error && <span className="absolute left-1/2 top-1/2 size-2 -translate-1/2 rounded-full border border-white shadow pointer-events-none" />}
        {error && <p className="absolute inset-0 p-3 text-[11px] text-danger break-words bg-bg-deep">{error}</p>}
      </div>
    </div>
  );
}

function Cost({ cost, error }: { cost: PlanetAreaCost | null; error: string | null }) {
  if (error) return <p className="text-[11px] text-danger leading-relaxed break-words">{error}</p>;
  if (!cost) return <p className="text-[11px] text-text-dim">Working out the size...</p>;
  const rows = [
    ["Detail", `${cost.step.toFixed(2)} m per point`],
    ["Finest in the game", `${cost.finest_step.toFixed(2)} m`],
    ["Points", `${(cost.points / 1e6).toFixed(1)} million`],
    ["Memory in Blender", `about ${gigabytes(cost.memory)}`],
    ["File on disk", `about ${gigabytes(cost.file)}`],
  ];
  return <Rows rows={rows} />;
}

function Rows({ rows }: { rows: string[][] }) {
  return (
    <div className="flex flex-col gap-1 text-[11px]">
      {rows.map(([name, value]) => (
        <div key={name} className="flex justify-between text-text-dim">
          <span>{name}</span>
          <span className="text-text-sub tabular-nums">{value}</span>
        </div>
      ))}
    </div>
  );
}

function ObjectCount({ count, error }: { count: PlanetObjectCount | null; error: string | null }) {
  if (error) return <p className="text-[11px] text-danger leading-relaxed break-words">{error}</p>;
  if (!count) return <p className="text-[11px] text-text-dim">Counting the objects...</p>;
  // The count stopped early, so its numbers are too small. The reason is under the page.
  if (count.blocked) return null;
  const rows = [...Object.entries(count.kinds), ["All objects", count.objects] as const].map(([name, number]) => [name, number.toLocaleString("en")]);
  return <Rows rows={[...rows, ["Memory in Blender", `about ${gigabytes(count.memory)} more`]]} />;
}

interface ObjectSwitchesProps {
  objects: PlanetObjects;
  note: string;
  onChange: (objects: PlanetObjects) => void;
  /** The number of objects. */
  children: React.ReactNode;
}

function ObjectSwitches({ objects, note, onChange, children }: ObjectSwitchesProps) {
  const cover = objects.ground_cover_width;
  return (
    <div className="flex flex-col gap-1.5">
      <span className="text-xs text-text-sub">Objects of the game</span>
      {OBJECT_SWITCHES.map((kind) => (
        <label key={kind} className="flex items-center gap-2 text-xs text-text-sub cursor-pointer select-none">
          <input
            type="checkbox"
            checked={objects[kind]}
            onChange={(e) => onChange({ ...objects, [kind]: e.target.checked })}
            className="accent-accent w-3.5 h-3.5 rounded shrink-0"
          />
          <span className="capitalize">{kind}</span>
        </label>
      ))}
      <NumberField
        label="Ground cover"
        unit="km"
        value={cover === null ? null : cover / 1000}
        placeholder="whole area"
        min={0}
        max={Infinity}
        onChange={(width) => onChange({ ...objects, ground_cover_width: width === null ? null : width * 1000 })}
      />
      {children}
      <p className="text-[11px] text-text-dim leading-relaxed">
        Ground cover is grass, small stones and saplings, in a square of this width in the middle of the area. 0 is none.
      </p>
      <p className="text-[11px] text-text-dim leading-relaxed whitespace-pre-line">{note}</p>
    </div>
  );
}

interface AreaChooserProps {
  body: PlanetBody;
  /** The centre to begin with, in place of the chosen one. */
  start: LatitudeLongitude | null;
  onClose: () => void;
  /** Choose on another body, from this place. */
  onOpenOther: (id: string, place: LatitudeLongitude) => void;
}

export function AreaChooser({ body, start, onClose, onOpenOther }: AreaChooserProps) {
  const chosen = usePlanetStore((s) => s.areas[body.id]) ?? null;
  const setArea = usePlanetStore((s) => s.setArea);
  const [info, setInfo] = useState<PlanetAreaBody | null>(null);
  const [globe, setGlobe] = useState<Blob | null>(null);
  const [openError, setOpenError] = useState<string | null>(null);
  const [area, setDraft] = useState<PlanetArea | null>(start ? { ...(chosen ?? { width: FIRST_WIDTH, detail: null }), ...rounded(start) } : chosen);
  const [focus, setFocus] = useState<LatitudeLongitude>(start ?? chosen ?? { latitude: 15, longitude: 0 });
  const [cost, setCost] = useState<PlanetAreaCost | null>(null);
  const [costError, setCostError] = useState<string | null>(null);
  const [objects, setObjects] = useState<PlanetObjects>(chosen?.objects ?? NO_OBJECTS);
  const [count, setCount] = useState<PlanetObjectCount | null>(null);
  const [countError, setCountError] = useState<string | null>(null);
  const [query, setQuery] = useState("");

  useEffect(() => {
    let live = true;
    planetAreaOpen(body.id)
      .then((found) => {
        if (live) setInfo(found);
        return live ? planetAreaGlobe(body.id) : null;
      })
      .then((picture) => live && setGlobe(picture))
      .catch((err) => live && setOpenError(String(err)));
    return () => {
      live = false;
      planetAreaClose().catch((err) => console.error("Closing the body failed:", err));
    };
  }, [body.id]);

  useEffect(() => {
    if (!info || !area) return;
    let live = true;
    planetAreaCost(body.id, area)
      .then((found) => {
        if (!live) return;
        setCost(found);
        setCostError(null);
      })
      .catch((err) => {
        if (!live) return;
        setCost(null);
        setCostError(String(err));
      });
    return () => {
      live = false;
    };
  }, [body.id, info, area]);

  // Also with all switches off: that call stops a count that still runs.
  useEffect(() => {
    if (!info || !area) return;
    let live = true;
    const timer = setTimeout(() => {
      planetAreaObjects(body.id, { ...area, objects })
        .then((found) => live && setCount(found))
        .catch((err) => live && setCountError(String(err)));
    }, CHANGE_DELAY);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [body.id, info, area, objects]);

  // The old count is not that of the new choice.
  const forgetCount = () => {
    setCount(null);
    setCountError(null);
  };
  const changeObjects = (next: PlanetObjects) => {
    forgetCount();
    setObjects(next);
  };

  const change = (part: Partial<PlanetArea>) => {
    // The old cost is not that of the new area.
    setCost(null);
    forgetCount();
    setDraft((old) => ({ latitude: 0, longitude: 0, width: Math.min(FIRST_WIDTH, info?.widest ?? FIRST_WIDTH), detail: null, ...old, ...part }));
  };
  const goTo = (place: LatitudeLongitude) => {
    const centre = rounded(place);
    change(centre);
    setFocus(centre);
  };

  const places = info ? findPlaces(info.places, query) : [];
  const withObjects = chosenObjects(objects).length > 0;
  const objectsFit = !withObjects || (count !== null && count.blocked === null);
  const usable = area !== null && cost !== null && cost.blocked === null && objectsFit;
  // The slider goes in equal steps from one width to a multiple of it.
  const widest = info?.widest ?? FIRST_WIDTH;
  const sliderToWidth = (part: number) => Number((NARROWEST * (widest / NARROWEST) ** part).toPrecision(2));

  return (
    <div className="flex-1 flex overflow-hidden">
      <div className="flex-1 flex flex-col min-w-0">
        <div className="flex items-center gap-2 px-3 border-b border-border bg-bg-alt shrink-0" style={{ height: "var(--toolbar-height)" }}>
          <button onClick={onClose} className="flex items-center gap-1.5 text-xs text-text-dim hover:text-text px-2 py-1 rounded-md hover:bg-surface/60 cursor-pointer">
            <ArrowLeft size={14} /> Back
          </button>
          <span className="text-xs text-text">{body.name}</span>
          <span className="ml-auto text-[11px] text-text-dim">Drag to turn, scroll to zoom, click to place the area</span>
        </div>
        <div className="relative flex-1 min-h-0 bg-bg-deep">
          {info && globe && <AreaGlobe picture={globe} radius={info.radius} area={area} focus={focus} onPick={change} />}
          {!globe && !openError && (
            <p className="absolute inset-0 flex items-center justify-center text-xs text-text-dim">Reading the ground of {body.name}...</p>
          )}
          {openError && <p className="absolute inset-0 flex items-center justify-center px-8 text-xs text-danger break-words">{openError}</p>}
        </div>
      </div>

      <div className="w-72 shrink-0 border-l border-border bg-bg-alt flex flex-col">
        <div className="flex-1 overflow-y-auto p-4 flex flex-col gap-4">
          <div className="flex flex-col gap-1.5">
            <input
              type="text"
              aria-label="Search places"
              placeholder="Search places..."
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && places.length > 0 && goTo(places[0])}
              className="bg-surface rounded-md px-3 py-1.5 text-xs text-text placeholder:text-text-faint outline-none focus:ring-1 focus:ring-ring"
            />
            <div className="h-32 overflow-y-auto rounded-md border border-border">
              {places.map((place) => (
                <button
                  key={place.entity}
                  onClick={() => goTo(place)}
                  title={place.entity}
                  className="block w-full text-left px-2.5 py-1 text-[11px] text-text-sub hover:bg-surface/60 truncate cursor-pointer"
                >
                  {place.name}
                </button>
              ))}
              {info && places.length === 0 && <p className="px-2.5 py-1.5 text-[11px] text-text-dim">No place with this name.</p>}
            </div>
          </div>

          <PlayerPosition body={body.id} onPlace={goTo} onOpenOther={onOpenOther} />

          {area && info ? (
            <>
              <div className="flex flex-col gap-1.5">
                <NumberField label="Latitude" unit="°" value={area.latitude} min={-90} max={90} onChange={(value) => value !== null && goTo({ ...area, latitude: value })} />
                <NumberField label="Longitude" unit="°" value={area.longitude} min={-180} max={180} onChange={(value) => value !== null && goTo({ ...area, longitude: value })} />
                <NumberField label="Width" unit="km" value={area.width / 1000} min={NARROWEST / 1000} max={Math.floor(widest / 1000)} onChange={(value) => value !== null && change({ width: value * 1000 })} />
                <input
                  type="range"
                  aria-label="Width"
                  min={0}
                  max={1}
                  step={0.005}
                  value={Math.log(area.width / NARROWEST) / Math.log(widest / NARROWEST)}
                  onChange={(e) => change({ width: Math.min(sliderToWidth(Number(e.target.value)), widest) })}
                  className="w-full accent-accent h-1.5 my-1"
                />
                <NumberField label="Detail" unit="m" value={area.detail} placeholder="finest" min={0.1} max={area.width} onChange={(detail) => change({ detail })} />
              </div>
              <AreaPreview body={body.id} area={area} radius={info.radius} onPick={change} />
              <Cost cost={cost} error={costError} />
              <ObjectSwitches objects={objects} note={info.objects_note} onChange={changeObjects}>
                {withObjects && <ObjectCount count={count} error={countError} />}
              </ObjectSwitches>
            </>
          ) : (
            <p className="text-xs text-text-dim leading-relaxed">No area chosen: the whole body is exported. Click the globe, pick a place or paste a position.</p>
          )}
        </div>

        {cost?.blocked && <p className="px-4 py-2 border-t border-border text-[11px] text-warning leading-relaxed break-words">Too large: {cost.blocked}</p>}
        {withObjects && count?.blocked && <p className="px-4 py-2 border-t border-border text-[11px] text-warning leading-relaxed break-words">Too many objects: {count.blocked}</p>}
        <div className="p-4 border-t border-border flex gap-2">
          <button
            onClick={() => {
              setArea(body.id, null);
              onClose();
            }}
            className="flex-1 py-2 rounded-md text-xs text-text-sub bg-surface hover:bg-surface-hi cursor-pointer"
          >
            Whole body
          </button>
          <button
            disabled={!usable}
            onClick={() => {
              setArea(body.id, area && { ...area, objects });
              onClose();
            }}
            className={`flex-1 py-2 rounded-md text-xs font-medium ${usable ? "bg-accent text-on-accent hover:brightness-110 cursor-pointer" : "bg-surface text-text-faint cursor-not-allowed"}`}
          >
            Use this area
          </button>
        </div>
      </div>
    </div>
  );
}
