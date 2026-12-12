// Character Builder view: a 2D quad-blend DNA editor (the file's face parts)
// wired to a live Three.js head preview. The toolbar flips gender, toggles
// head-only/full, loads a .chf (the app keeps the whole file: its summary
// shows above the editor, its hair, brows and beard show in the preview),
// exports .chf (the loaded file with the edited face), .glb, and a Blender
// package ("Export to Blender", WOR-1674), and randomizes/resets the DNA.
//
// File IO matches the app's existing convention (see datacore-browser /
// p4k-browser): the frontend picks a path via @tauri-apps/plugin-dialog, then a
// Rust command performs the read/write. No @tauri-apps/plugin-fs dependency.
import { useEffect, useState } from "react";
import { BlenderExportDialog } from "../components/character/blender-export-dialog";
import { CharacterPreview } from "../components/character/character-preview";
import { ExpressionPanel } from "../components/character/expression-panel";
import { FacePartPanel } from "../components/character/face-part-panel";
import { FileSummaryPanel } from "../components/character/file-summary-panel";
import { ExportProgressOverlay } from "../components/export-progress-overlay";
import { useExportStore } from "../stores/export-store";
import { useCharacterStore } from "../stores/character-store";
import { emptyDna, getRandDna } from "../lib/dna";
import {
  type CharacterExportResult,
  chfDefaultFolder,
  dnaExportChfTo,
  dnaExportGlbTo,
  onCharacterExportResult,
  onExportDone,
  onExportProgress,
} from "../lib/commands";

export function CharacterBuilder() {
  const dna = useCharacterStore((s) => s.dna);
  const full = useCharacterStore((s) => s.full);
  const glb = useCharacterStore((s) => s.glb);
  const loading = useCharacterStore((s) => s.loading);
  const error = useCharacterStore((s) => s.error);
  const setDna = useCharacterStore((s) => s.setDna);
  const setGender = useCharacterStore((s) => s.setGender);
  const setFull = useCharacterStore((s) => s.setFull);
  const regenerate = useCharacterStore((s) => s.regenerate);
  const loadExpressions = useCharacterStore((s) => s.loadExpressions);
  const headIdMax = useCharacterStore((s) => s.headIdMax);
  const loadHeadIdMax = useCharacterStore((s) => s.loadHeadIdMax);
  const loaded = useCharacterStore((s) => s.loaded);
  const loadChfFile = useCharacterStore((s) => s.loadChf);
  const unloadChf = useCharacterStore((s) => s.unloadChf);
  const exporting = useExportStore((s) => s.exporting);
  const setProgress = useExportStore((s) => s.setProgress);
  const addExportError = useExportStore((s) => s.addExportError);
  const setResult = useExportStore((s) => s.setResult);
  const [showExport, setShowExport] = useState(false);
  const [exportResult, setExportResult] = useState<CharacterExportResult | null>(null);

  // The export job reports on the export view's events (shared overlay).
  useEffect(() => {
    let cancelled = false;
    const unlisteners: Array<() => void> = [];
    const keep = (p: Promise<() => void>) =>
      p.then((u) => (cancelled ? u() : unlisteners.push(u)));
    keep(
      onExportProgress((p) => {
        setProgress(p.fraction, p.current, p.total, p.entity_name, p.stage);
        if (p.error) addExportError(p.error);
      }),
    );
    keep(onExportDone((r) => setResult(r)));
    keep(onCharacterExportResult((r) => setExportResult(r)));
    return () => {
      cancelled = true;
      for (const u of unlisteners) u();
    };
  }, [setProgress, addExportError, setResult]);

  // Build the initial preview once on mount.
  useEffect(() => {
    regenerate();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // (Re)load idle expressions and the head-id bound on mount and whenever gender changes.
  useEffect(() => {
    loadExpressions();
    loadHeadIdMax();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dna.gender]);

  const loadChf = async () => {
    const { open } = await import("@tauri-apps/plugin-dialog");
    // Open in the game's saved-character folder (found beside Data.p4k).
    const folder = await chfDefaultFolder().catch(() => null);
    const path = await open({
      title: "Load .chf",
      multiple: false,
      defaultPath: folder ?? undefined,
      filters: [{ name: "Character file", extensions: ["chf"] }],
    });
    if (typeof path !== "string") return;
    await loadChfFile(path);
  };

  const saveChf = async () => {
    const { save } = await import("@tauri-apps/plugin-dialog");
    const path = await save({
      title: "Export .chf",
      defaultPath: loaded ? loaded.path.split(/[\\/]/).pop() : "character.chf",
      filters: [{ name: "Character file", extensions: ["chf"] }],
    });
    if (!path) return;
    try {
      await dnaExportChfTo(dna, path);
    } catch (err) {
      console.error("Export .chf failed:", err);
    }
  };

  const saveGlb = async () => {
    const { save } = await import("@tauri-apps/plugin-dialog");
    const path = await save({
      title: "Export .glb",
      defaultPath: "character.glb",
      filters: [{ name: "glTF binary", extensions: ["glb"] }],
    });
    if (!path) return;
    try {
      await dnaExportGlbTo(dna, full, path);
    } catch (err) {
      console.error("Export .glb failed:", err);
    }
  };

  const toolbarBtn =
    "px-3 py-1 rounded-md text-xs font-medium bg-surface text-text-sub " +
    "hover:bg-surface-hi hover:text-text transition-colors cursor-pointer shrink-0";

  return (
    <div className="flex-1 flex overflow-hidden relative">
      {exporting && <ExportProgressOverlay title="Exporting to Blender..." />}
      {showExport && <BlenderExportDialog onClose={() => setShowExport(false)} />}
      {/* ── Left: editor ── */}
      <div className="flex-1 flex flex-col min-w-0">
        {/* Toolbar */}
        <div
          className="flex items-center gap-2 px-3 border-b border-border bg-bg-alt shrink-0 overflow-x-auto"
          style={{ height: "var(--toolbar-height)" }}
        >
          <button
            onClick={() => setGender(dna.gender === "Male" ? "Female" : "Male")}
            className={toolbarBtn}
            title="Toggle gender"
          >
            {dna.gender}
          </button>

          <label className="flex items-center gap-1.5 cursor-pointer shrink-0">
            <input
              type="checkbox"
              checked={full}
              onChange={(e) => setFull(e.target.checked)}
              className="accent-accent w-3 h-3"
            />
            <span className="text-[11px] text-text-dim">Full head</span>
          </label>

          <div className="flex-1" />

          <button onClick={loadChf} className={toolbarBtn}>
            Load .chf
          </button>
          {loaded && (
            <button onClick={unloadChf} className={toolbarBtn} title="Use the game's default character">
              Close file
            </button>
          )}
          <button onClick={saveChf} className={toolbarBtn}>
            Export .chf
          </button>
          <button onClick={saveGlb} className={toolbarBtn}>
            Export .glb
          </button>
          <button onClick={() => setShowExport(true)} className={toolbarBtn}>
            Export to Blender
          </button>
          <button
            onClick={() => headIdMax !== null && setDna(getRandDna(dna.gender, headIdMax))}
            disabled={headIdMax === null}
            className={toolbarBtn}
          >
            Randomize
          </button>
          <button
            onClick={() => setDna(emptyDna(dna.gender))}
            className={toolbarBtn}
          >
            Reset
          </button>
        </div>

        <FileSummaryPanel
          path={loaded && loaded.summary.gender === dna.gender ? loaded.path : null}
          summary={loaded && loaded.summary.gender === dna.gender ? loaded.summary : null}
        />
        {exportResult && !exporting && (
          <div
            className={`px-3 py-1.5 text-[11px] border-b border-border break-all ${exportResult.ok ? "text-success" : "text-danger"}`}
          >
            {exportResult.ok
              ? `Exported ${exportResult.scene} (${exportResult.created ? "made" : "existed"}, ${exportResult.written} files written, ${exportResult.kept} kept)` +
                (exportResult.not_worn.length ? `. Not worn: ${exportResult.not_worn.join("; ")}` : "")
              : `Export to Blender failed: ${exportResult.error}`}
          </div>
        )}

        <ExpressionPanel />

        {/* Face-part grid */}
        <div className="flex-1 overflow-y-auto p-3">
          {error && (
            <p className="mb-3 text-xs text-danger break-all">{error}</p>
          )}
          <div className="grid grid-cols-3 gap-2">
            {dna.face_parts.map((_, i) => (
              <FacePartPanel key={i} index={i} />
            ))}
          </div>
        </div>
      </div>

      {/* ── Right: live preview ── */}
      <div className="w-1/2 max-w-[640px] shrink-0 border-l border-border bg-bg-deep relative">
        <CharacterPreview glb={glb} />
        {loading && (
          <div className="absolute top-2 right-2 text-[11px] text-text-dim bg-bg-alt/80 px-2 py-1 rounded">
            Updating…
          </div>
        )}
      </div>
    </div>
  );
}
