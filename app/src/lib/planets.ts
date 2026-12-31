// The body tree of the Planets section.
import type { PlanetBody, PlanetSystem } from "./commands";

/** Every body of the tree with its depth: a star before its planets, a planet before its moons. */
export function bodyRows(bodies: PlanetBody[], depth = 0): { body: PlanetBody; depth: number }[] {
  return bodies.flatMap((body) => [{ body, depth }, ...bodyRows(body.children, depth + 1)]);
}

/** Ids of the bodies that can be exported, in the order of the list. */
export function exportableIds(systems: PlanetSystem[]): string[] {
  return systems
    .flatMap((system) => bodyRows(system.bodies))
    .filter(({ body }) => body.blocked === null)
    .map(({ body }) => body.id);
}
