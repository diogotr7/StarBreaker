// The Planets section: the star systems as a tree (star, its planets, their
// moons) and the export of the selected bodies, each whole or one area of it
// (`AreaChooser`). The Rust side is the code of `starbreaker planet`
// (`planet_commands.rs`).
import { useEffect, useState } from "react";
import { X } from "lucide-react";
import { AreaChooser } from "../components/planet/area-chooser";
import { ExportProgressOverlay } from "../components/export-progress-overlay";
import { ResizeHandle } from "../components/resize-handle";
import { browseOutputDir, cancelExport, type PlanetBody } from "../lib/commands";
import { areaLabel, type LatitudeLongitude } from "../lib/planet-area";
import { bodyRows, exportableIds } from "../lib/planets";
import { useExportStore } from "../stores/export-store";
import { usePlanetStore } from "../stores/planet-store";

function BodyRow({ body, depth, onChooseArea }: { body: PlanetBody; depth: number; onChooseArea: () => void }) {
  const checked = usePlanetStore((s) => s.selected.has(body.id));
  const toggle = usePlanetStore((s) => s.toggle);
  const area = usePlanetStore((s) => s.areas[body.id]);
  const setArea = usePlanetStore((s) => s.setArea);
  const blocked = body.blocked !== null;
  return (
    <label
      className={`flex items-center gap-2.5 pr-3 py-1 rounded-md text-xs transition-colors select-none ${
        blocked
          ? "text-text-faint cursor-not-allowed"
          : checked
            ? "bg-primary/8 text-text cursor-pointer"
            : "text-text-sub hover:bg-surface/40 cursor-pointer"
      }`}
      style={{ paddingLeft: `${12 + depth * 22}px` }}
    >
      <input
        type="checkbox"
        checked={checked}
        disabled={blocked}
        onChange={() => toggle(body.id)}
        className="accent-accent w-3.5 h-3.5 rounded shrink-0"
      />
      <span className="shrink-0">{body.name}</span>
      {body.kind && <span className="text-[10px] text-text-dim shrink-0">{body.kind}</span>}
      {blocked && (
        <span className="text-[11px] text-warning truncate" title={body.blocked ?? undefined}>
          Cannot be exported: {body.blocked}
        </span>
      )}
      <span className="ml-auto flex items-center gap-1 shrink-0">
        {body.has_areas && !blocked && (
          <button
            onClick={onChooseArea}
            className={`text-[11px] px-2 py-0.5 rounded-md transition-colors cursor-pointer ${
              area ? "text-accent hover:bg-accent/10" : "text-text-dim hover:text-text hover:bg-surface/60"
            }`}
          >
            {area ? areaLabel(area) : "Choose area"}
          </button>
        )}
        {area && (
          <button
            onClick={() => setArea(body.id, null)}
            title="Export the whole body"
            aria-label={`Export the whole of ${body.name}`}
            className="text-text-dim hover:text-text p-0.5 rounded cursor-pointer"
          >
            <X size={12} />
          </button>
        )}
      </span>
      <span className="text-[10px] text-text-faint font-mono shrink-0 w-16 text-right">{body.id}</span>
    </label>
  );
}

export function PlanetsView() {
  const systems = usePlanetStore((s) => s.systems);
  const loading = usePlanetStore((s) => s.loading);
  const listError = usePlanetStore((s) => s.listError);
  const selected = usePlanetStore((s) => s.selected);
  const result = usePlanetStore((s) => s.result);
  const load = usePlanetStore((s) => s.load);
  const selectAll = usePlanetStore((s) => s.selectAll);
  const clear = usePlanetStore((s) => s.clear);
  const exportSelected = usePlanetStore((s) => s.exportSelected);
  const exporting = useExportStore((s) => s.exporting);
  const outputDir = useExportStore((s) => s.outputDir);
  const setOutputDir = useExportStore((s) => s.setOutputDir);
  const [optionsWidth, setOptionsWidth] = useState(280);
  /** The body whose area the user chooses now, and the place to begin with. */
  const [choosing, setChoosing] = useState<{ body: PlanetBody; start: LatitudeLongitude | null } | null>(null);

  useEffect(() => {
    load();
  }, [load]);

  const canExport = selected.size > 0 && outputDir !== null && !exporting;
  const bodies = (count: number) => `${count} ${count === 1 ? "body" : "bodies"}`;

  const openBody = (id: string, start: LatitudeLongitude) => {
    const row = systems.flatMap((system) => bodyRows(system.bodies)).find(({ body }) => body.id === id);
    if (row) setChoosing({ body: row.body, start });
  };

  if (choosing) {
    return <AreaChooser key={choosing.body.id} {...choosing} onClose={() => setChoosing(null)} onOpenOther={openBody} />;
  }

  return (
    <div className="flex-1 flex overflow-hidden relative">
      {exporting && (
        <ExportProgressOverlay
          title="Exporting planets..."
          onCancel={() => cancelExport().catch((err) => console.error("Cancel failed:", err))}
        />
      )}

      <div className="flex-1 flex flex-col min-w-0">
        <div
          className="flex items-center gap-2 px-3 border-b border-border bg-bg-alt shrink-0"
          style={{ height: "var(--toolbar-height)" }}
        >
          <span className="flex-1 text-xs text-text-sub">Stars, planets and moons</span>
          {[
            { label: "All", onClick: selectAll },
            { label: "None", onClick: clear },
          ].map((button) => (
            <button
              key={button.label}
              onClick={button.onClick}
              className="text-[11px] text-text-dim hover:text-text px-2 py-1 rounded-md hover:bg-surface/60 transition-colors cursor-pointer shrink-0"
            >
              {button.label}
            </button>
          ))}
          <span className="text-[11px] text-text-faint tabular-nums shrink-0">
            {selected.size}/{exportableIds(systems).length}
          </span>
        </div>

        <div className="flex-1 overflow-y-auto px-1 py-2">
          {loading && <p className="px-3 py-3 text-xs text-text-dim">Reading the star systems...</p>}
          {listError && <p className="px-3 py-3 text-xs text-danger break-words">{listError}</p>}
          {systems.map((system) => (
            <section key={system.id} className="mb-3">
              <h3 className="px-3 py-1 text-xs font-semibold text-text capitalize">{system.id} system</h3>
              {bodyRows(system.bodies).map(({ body, depth }) => (
                <BodyRow key={body.id} body={body} depth={depth} onChooseArea={() => setChoosing({ body, start: null })} />
              ))}
            </section>
          ))}
        </div>
      </div>

      <ResizeHandle width={optionsWidth} onResize={setOptionsWidth} side="left" min={220} max={420} />
      <div className="shrink-0 border-l border-border bg-bg-alt flex flex-col" style={{ width: optionsWidth }}>
        <div className="flex-1 overflow-y-auto p-4 flex flex-col gap-5">
          <h2 className="text-xs font-semibold text-primary uppercase tracking-wider">Planet Export</h2>
          <div className="flex flex-col gap-1.5">
            <span className="text-xs text-text-sub">Output directory</span>
            <button
              onClick={() => browseOutputDir().then((dir) => dir !== null && setOutputDir(dir))}
              className="flex items-center gap-2 w-full bg-surface/50 border border-border rounded-md px-3 py-2 text-xs text-left cursor-pointer hover:bg-surface/80 transition-colors"
            >
              <span className={outputDir ? "text-text truncate" : "text-text-faint"}>
                {outputDir ?? "Choose folder..."}
              </span>
            </button>
          </div>
        </div>

        <div className="p-4 border-t border-border flex flex-col gap-3">
          {result && result.exported.length > 0 && (
            <p className="text-[11px] text-success leading-relaxed">Exported {bodies(result.exported.length)}.</p>
          )}
          {result && result.errors.length > 0 && (
            <div className="max-h-40 overflow-y-auto rounded bg-danger/5 border border-danger/20 px-2 py-1.5">
              {result.errors.map((error) => (
                <p key={error} className="text-[11px] text-danger/80 leading-relaxed break-words">
                  {error}
                </p>
              ))}
            </div>
          )}
          <button
            onClick={() => outputDir !== null && exportSelected(outputDir)}
            disabled={!canExport}
            className={`w-full py-2 rounded-md text-xs font-medium transition-colors ${
              canExport
                ? "bg-accent text-on-accent hover:brightness-110 cursor-pointer"
                : "bg-surface text-text-faint cursor-not-allowed"
            }`}
          >
            {selected.size === 0
              ? "Select bodies to export"
              : outputDir === null
                ? "Choose output directory"
                : `Export ${bodies(selected.size)}`}
          </button>
        </div>
      </div>
    </div>
  );
}
