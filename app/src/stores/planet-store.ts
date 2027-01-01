// The Planets section: the body tree, the selection, the chosen areas and the export job. The job
// uses the output folder and the progress overlay of the export store.
import { create } from "zustand";
import {
  onPlanetExportProgress,
  planetExport,
  planetList,
  type ChosenArea,
  type PlanetExportDone,
  type PlanetSystem,
} from "../lib/commands";
import { exportableIds } from "../lib/planets";
import { useExportStore } from "./export-store";

interface PlanetState {
  systems: PlanetSystem[];
  loading: boolean;
  /** Why the list did not load. */
  listError: string | null;
  selected: Set<string>;
  /** The area to export of a body, by id. A body that is not here is exported whole. */
  areas: Record<string, ChosenArea>;
  result: PlanetExportDone | null;
  load: () => Promise<void>;
  toggle: (id: string) => void;
  selectAll: () => void;
  clear: () => void;
  /** Choose an area of a body and select the body. null is the whole body again. */
  setArea: (id: string, area: ChosenArea | null) => void;
  /** Export the selection. It runs on when the user opens another section. */
  exportSelected: (outputDir: string) => Promise<void>;
}

export const usePlanetStore = create<PlanetState>()((set, get) => ({
  systems: [],
  loading: false,
  listError: null,
  selected: new Set(),
  areas: {},
  result: null,

  load: async () => {
    if (get().loading || get().systems.length > 0) return;
    set({ loading: true, listError: null });
    try {
      set({ systems: await planetList() });
    } catch (err) {
      set({ listError: String(err) });
    } finally {
      set({ loading: false });
    }
  },

  toggle: (id) =>
    set((s) => {
      const selected = new Set(s.selected);
      if (!selected.delete(id)) selected.add(id);
      return { selected };
    }),
  selectAll: () => set((s) => ({ selected: new Set(exportableIds(s.systems)) })),
  clear: () => set({ selected: new Set() }),
  setArea: (id, area) =>
    set((s) => {
      const { [id]: _, ...others } = s.areas;
      return area ? { areas: { ...others, [id]: area }, selected: new Set(s.selected).add(id) } : { areas: others };
    }),

  exportSelected: async (outputDir) => {
    const { setExporting, setProgress, addExportError } = useExportStore.getState();
    // In the order of the list, not of the clicks.
    const { areas, selected, systems } = get();
    const ids = exportableIds(systems).filter((id) => selected.has(id));
    set({ result: null });
    setExporting(true);
    setProgress(0, 0, ids.length, "", "Preparing export");
    const unlisten = await onPlanetExportProgress((p) => {
      setProgress(p.fraction, p.current, p.total, p.entity_name, p.stage);
      if (p.error) addExportError(p.error);
    });
    try {
      const result = await planetExport(ids.map((id) => ({ id, area: areas[id] ?? null })), outputDir);
      // What failed or was cancelled stays selected.
      set((s) => ({ result, selected: new Set([...s.selected].filter((id) => !result.exported.includes(id))) }));
    } catch (err) {
      set({ result: { exported: [], errors: [String(err)] } });
    } finally {
      unlisten();
      setExporting(false);
    }
  },
}));
