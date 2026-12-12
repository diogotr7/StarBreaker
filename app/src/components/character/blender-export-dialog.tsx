// "Export to Blender" options (WOR-1674): export folder (the export view's,
// shared), package name, texture size, outfit (naked, or an armour set of the
// export root's catalogue), and the face choice set with its count and
// estimated size. Export starts the Rust job (`character_export_blender`,
// the code of `starbreaker character build`); the shared progress overlay
// shows it.
import { useEffect, useState } from "react";
import { useCharacterStore } from "../../stores/character-store";
import { useExportStore } from "../../stores/export-store";
import {
  browseOutputDir,
  characterCatalogue,
  characterChoicesEstimate,
  characterExportBlender,
  type ChoiceEstimate,
  type ChoiceSetKind,
  type OutfitSet,
} from "../../lib/commands";
import { packageNameFor, styleList } from "../../lib/character-export";

const TEXTURE_SIZES = [
  { mip: 0, label: "Full size" },
  { mip: 1, label: "1/2" },
  { mip: 2, label: "1/4" },
  { mip: 3, label: "1/8" },
];

const CHOICE_SETS: { value: ChoiceSetKind; label: string }[] = [
  { value: "file", label: "From the file only" },
  { value: "selected", label: "Selected styles" },
  { value: "all", label: "All for this sex" },
];

function megabytes(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function BlenderExportDialog({ onClose }: { onClose: () => void }) {
  const dna = useCharacterStore((s) => s.dna);
  const loaded = useCharacterStore((s) => s.loaded);
  const outputDir = useExportStore((s) => s.outputDir);
  const setOutputDir = useExportStore((s) => s.setOutputDir);
  const setExporting = useExportStore((s) => s.setExporting);
  const setProgress = useExportStore((s) => s.setProgress);
  const addExportError = useExportStore((s) => s.addExportError);
  const setResult = useExportStore((s) => s.setResult);

  const fileGender = loaded?.summary.gender === dna.gender ? loaded : null;
  const [pkg, setPkg] = useState(packageNameFor(fileGender?.path ?? null, dna.gender));
  const [mip, setMip] = useState(0);
  const [sets, setSets] = useState<OutfitSet[]>([]);
  const [setsError, setSetsError] = useState<string | null>(null);
  const [outfit, setOutfit] = useState("");
  const [choices, setChoices] = useState<ChoiceSetKind>("file");
  const [styles, setStyles] = useState("");
  const [estimate, setEstimate] = useState<ChoiceEstimate | null>(null);
  const [estimateError, setEstimateError] = useState<string | null>(null);

  // The outfit menu: the catalogue of the export root (written there if missing).
  useEffect(() => {
    if (!outputDir) return;
    let live = true;
    setSetsError(null);
    characterCatalogue(outputDir, dna.gender)
      .then((s) => live && setSets(s))
      .catch((e) => live && setSetsError(String(e)));
    return () => {
      live = false;
    };
  }, [outputDir, dna.gender]);

  // The count and size of the choice set.
  useEffect(() => {
    let live = true;
    const timer = setTimeout(() => {
      setEstimateError(null);
      characterChoicesEstimate(dna, choices, styleList(styles))
        .then((e) => live && setEstimate(e))
        .catch((e) => live && setEstimateError(String(e)));
    }, 300);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [dna, choices, styles]);

  const wear = sets.find((s) => s.key === outfit)?.pieces ?? [];
  const canExport = !!outputDir && pkg.length > 0;

  const start = () => {
    if (!outputDir) return;
    setExporting(true);
    setProgress(0, 0, 1, pkg, "Preparing export");
    characterExportBlender({
      output_dir: outputDir,
      package: pkg,
      dna,
      texture_mip: mip,
      wear,
      choices,
      styles: styleList(styles),
    }).catch((err) => {
      addExportError(String(err));
      setResult({ success: 0, errors: 1, succeeded_ids: [] });
    });
    onClose();
  };

  const field = "w-full bg-surface border border-border rounded px-2 py-1 text-xs text-text";
  const label = "text-[11px] text-text-dim";

  return (
    <div className="absolute inset-0 z-20 bg-bg/70 flex items-center justify-center">
      <div className="w-[420px] bg-bg-alt border border-border rounded-lg p-5 flex flex-col gap-3 shadow-lg">
        <h3 className="text-sm font-semibold text-text">Export to Blender</h3>
        <p className="text-[11px] text-text-faint">
          Source: {fileGender ? fileGender.path : `the game's default ${dna.gender.toLowerCase()} character`}
        </p>

        <label className={label}>Export folder</label>
        <div className="flex gap-2">
          <input className={field} value={outputDir ?? ""} readOnly placeholder="Choose a folder" />
          <button
            className="px-2 rounded text-xs bg-surface hover:bg-surface-hi cursor-pointer"
            onClick={() => browseOutputDir().then((d) => d && setOutputDir(d))}
          >
            Browse
          </button>
        </div>

        <label className={label}>Package name</label>
        <input className={field} value={pkg} onChange={(e) => setPkg(e.target.value.replace(/[^A-Za-z0-9_-]/g, "_"))} />

        <label className={label}>Texture size</label>
        <select className={field} value={mip} onChange={(e) => setMip(Number(e.target.value))}>
          {TEXTURE_SIZES.map((t) => (
            <option key={t.mip} value={t.mip}>
              {t.label}
            </option>
          ))}
        </select>

        <label className={label}>Outfit</label>
        <select className={field} value={outfit} onChange={(e) => setOutfit(e.target.value)} disabled={!outputDir}>
          <option value="">Naked (the file's own items)</option>
          {sets.map((s) => (
            <option key={s.key} value={s.key} title={s.names.join(", ")}>
              {s.key} ({s.pieces.length} pieces)
            </option>
          ))}
        </select>
        {setsError && <p className="text-[11px] text-danger break-all">{setsError}</p>}

        <label className={label}>Face choices in the package</label>
        <select className={field} value={choices} onChange={(e) => setChoices(e.target.value as ChoiceSetKind)}>
          {CHOICE_SETS.map((c) => (
            <option key={c.value} value={c.value}>
              {c.label}
            </option>
          ))}
        </select>
        {choices === "selected" && (
          <input
            className={field}
            value={styles}
            onChange={(e) => setStyles(e.target.value)}
            placeholder="Option ids, comma-separated (hair_33, …)"
          />
        )}
        <p className="text-[11px] text-text-dim">
          {estimateError
            ? estimateError
            : estimate
              ? `${estimate.written} extra options, about ${megabytes(estimate.bytes)} of source files`
              : "Counting…"}
        </p>

        <div className="flex justify-end gap-2 pt-1">
          <button className="px-3 py-1 rounded-md text-xs bg-surface hover:bg-surface-hi cursor-pointer" onClick={onClose}>
            Close
          </button>
          <button
            className="px-3 py-1 rounded-md text-xs font-medium bg-accent text-bg disabled:opacity-40 cursor-pointer"
            disabled={!canExport}
            onClick={start}
          >
            Export
          </button>
        </div>
      </div>
    </div>
  );
}
