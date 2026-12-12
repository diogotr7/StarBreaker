// What the loaded .chf holds (WOR-1674): sex, the customizer's item features
// (hair, beard, brows) and the file's other items (head, eyes, …), each
// makeup / tattoo pattern, and the colours, as the Rust summary gives them
// (names from DataCore records). With no file loaded, it says the editor uses
// the game's default file.
import type { ChfColourRow, ChfItemRow, ChfSummary } from "../../lib/commands";

function srgbCss([r, g, b]: ChfColourRow["rgba"]): string {
  const c = (v: number) => Math.round(Math.min(Math.max(v, 0), 1) * 255);
  return `rgb(${c(r)}, ${c(g)}, ${c(b)})`;
}

/** The colours in file order, grouped by material slot (first appearance order). */
function groupByMaterial(colours: ChfColourRow[]): [string, ChfColourRow[]][] {
  const groups = new Map<string, ChfColourRow[]>();
  for (const c of colours) {
    const list = groups.get(c.material) ?? [];
    list.push(c);
    groups.set(c.material, list);
  }
  return [...groups.entries()];
}

function Row({ label, value, title }: { label: string; value: string; title?: string }) {
  return (
    <div className="flex justify-between gap-2 text-[11px] leading-5" title={title}>
      <span className="text-text-dim truncate">{label}</span>
      <span className={value ? "text-text truncate" : "text-text-faint"}>{value || "none"}</span>
    </div>
  );
}

function ItemRows({ rows }: { rows: ChfItemRow[] }) {
  return rows.map((r) => (
    <Row key={r.port} label={r.feature || r.port} value={r.name} title={r.class ? `${r.port}: ${r.class}` : r.port} />
  ));
}

export function FileSummaryPanel({ path, summary }: { path: string | null; summary: ChfSummary | null }) {
  if (!summary) {
    return (
      <div className="px-3 py-2 text-[11px] text-text-dim border-b border-border">
        No file loaded: the editor uses the game's default character of this sex.
      </div>
    );
  }
  const file = path ? path.split(/[\\/]/).pop() : "";
  return (
    <div className="px-3 py-2 border-b border-border grid grid-cols-3 gap-x-4 gap-y-1">
      <div className="flex flex-col">
        <span className="text-xs font-medium text-text truncate" title={path ?? ""}>
          {file}
        </span>
        <Row label="Sex" value={summary.gender} />
        <Row label="File version" value={String(summary.version)} />
        <ItemRows rows={summary.items} />
      </div>
      <div className="flex flex-col">
        <span className="text-xs font-medium text-text">Items and patterns</span>
        <ItemRows rows={summary.other_items} />
        {summary.patterns.map((p) => (
          <Row key={p.feature} label={p.feature} value={p.image} />
        ))}
      </div>
      <div className="flex flex-col max-h-64 overflow-y-auto">
        <span className="text-xs font-medium text-text">Colours</span>
        {groupByMaterial(summary.colours).map(([material, colours]) => (
          <div key={material} className="flex flex-col">
            <span className="text-[10px] text-text-faint uppercase tracking-wide mt-1">{material}</span>
            {colours.map((c, i) => (
              <div key={`${c.name}-${i}`} className="flex items-center justify-between gap-2 text-[11px] leading-5">
                <span className="text-text-dim truncate">{c.name}</span>
                <span
                  className="w-8 h-3 rounded-sm border border-border shrink-0"
                  style={{ background: srgbCss(c.rgba) }}
                  title={c.rgba.map((v) => v.toFixed(3)).join(", ")}
                />
              </div>
            ))}
          </div>
        ))}
      </div>
    </div>
  );
}
