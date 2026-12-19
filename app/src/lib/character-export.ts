// Pure helpers of the Character Builder's "Export to Blender" (WOR-1674).
import type { Gender } from "./dna";

/** A package name `character build` accepts (ASCII letters, digits, `_`, `-`):
 *  the loaded file's stem, else `Default_<sex>`. */
export function packageNameFor(path: string | null, gender: Gender): string {
  const stem = path ? (path.split(/[\\/]/).pop() ?? "").replace(/\.chf$/i, "") : "";
  const name = stem.replace(/[^A-Za-z0-9_-]/g, "_");
  return name || `Default_${gender}`;
}

/** The option ids of a comma-separated "Selected styles" field. */
export function styleList(text: string): string[] {
  return text
    .split(",")
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}
