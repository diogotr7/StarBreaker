// The export job's progress overlay: bar, entity and stage, errors, and an
// optional Cancel. Reads the export store, which the `export-progress` /
// `export-done` events fill. Used by the export view and by the Character
// Builder's "Export to Blender" (WOR-1674).
import { useExportStore } from "../stores/export-store";

interface Props {
  title: string;
  /** No Cancel button when the job cannot be cancelled. */
  onCancel?: () => void;
}

export function ExportProgressOverlay({ title, onCancel }: Props) {
  const progressFraction = useExportStore((s) => s.progressFraction);
  const progress = useExportStore((s) => s.progress);
  const progressTotal = useExportStore((s) => s.progressTotal);
  const progressLabel = useExportStore((s) => s.progressLabel);
  const progressStage = useExportStore((s) => s.progressStage);
  const exportErrors = useExportStore((s) => s.exportErrors);

  const allDone = progressTotal > 0 && progress >= progressTotal;
  // Never display 100% until all export slots are marked complete, to avoid the
  // aggregate fraction rounding up prematurely when most (but not all) entities
  // are done and the last one is near the end (e.g. 2/3 done + 0.99 → 0.9966 rounds to 100).
  const progressPercent = allDone ? 100 : Math.min(Math.round(progressFraction * 100), 99);
  const progressBarFraction = allDone ? progressFraction : Math.min(progressFraction, 0.99);

  return (
    <div className="absolute inset-0 z-10 bg-bg/80 backdrop-blur-sm flex items-center justify-center">
      <div className="w-[360px] bg-bg-alt border border-border rounded-lg p-6 flex flex-col gap-4 shadow-lg">
        <h3 className="text-sm font-semibold text-text">{title}</h3>

        <div className="flex flex-col gap-1.5">
          <div className="w-full bg-surface rounded-full h-2 overflow-hidden">
            <div
              className="bg-accent h-full rounded-full transition-all duration-300"
              style={{ width: `${progressBarFraction * 100}%` }}
            />
          </div>
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0 flex-1">
              <p className="text-[11px] text-text-dim truncate">
                {progressLabel || "Preparing export..."}
              </p>
              {progressStage && (
                <p className="text-[10px] text-text-faint truncate mt-0.5">{progressStage}</p>
              )}
            </div>
            <div className="text-right shrink-0">
              <p className="text-[11px] text-text tabular-nums">{progressPercent}%</p>
              <p className="text-[10px] text-text-faint tabular-nums mt-0.5">
                {progress}/{progressTotal}
              </p>
            </div>
          </div>
        </div>

        {exportErrors.length > 0 && (
          <div className="max-h-24 overflow-y-auto rounded bg-danger/5 border border-danger/20 px-3 py-2">
            {exportErrors.map((err, i) => (
              <p key={i} className="text-[11px] text-danger/80 leading-relaxed">
                {err}
              </p>
            ))}
          </div>
        )}

        {onCancel && (
          <button
            onClick={onCancel}
            className="w-full py-2 rounded-md text-xs font-medium bg-danger/15 text-danger
                       hover:bg-danger/25 transition-colors cursor-pointer"
          >
            Cancel
          </button>
        )}
      </div>
    </div>
  );
}
