// The square of an area on a globe with the radius 1, by the rule of the exporter
// (`Area` in `starbreaker_3d::planet`), and the words for its numbers.
import type { ChosenArea, PlanetArea, PlanetObjects, PlanetPlace } from "./commands";

type Vector = [number, number, number];

export interface LatitudeLongitude {
  latitude: number;
  longitude: number;
}

const DEGREE = Math.PI / 180;

/** The direction to a place in the axes of the body: +Z is north, +X is the longitude 0. */
function direction({ latitude, longitude }: LatitudeLongitude): Vector {
  const [up, around] = [latitude * DEGREE, longitude * DEGREE];
  return [Math.cos(up) * Math.cos(around), Math.cos(up) * Math.sin(around), Math.sin(up)];
}

/** 5 decimals are 0.2 m on a body of 1000 km. So the numbers on the screen are the numbers of the export. */
export function rounded({ latitude, longitude }: LatitudeLongitude): LatitudeLongitude {
  return { latitude: Number(latitude.toFixed(5)), longitude: Number(longitude.toFixed(5)) };
}

function placeOf([x, y, z]: Vector): LatitudeLongitude {
  return rounded({ latitude: Math.atan2(z, Math.hypot(x, y)) / DEGREE, longitude: Math.atan2(y, x) / DEGREE });
}

/** Three.js has +Y up, so the body is turned on its side. This turn puts the longitude 0 where the texture of a sphere has it. */
const toThree = ([x, y, z]: Vector): Vector => [x, z, -y];

/** A place on the globe, `distance` from its centre. */
export function onGlobe(place: LatitudeLongitude, distance = 1): Vector {
  return toThree(direction(place)).map((axis) => axis * distance) as Vector;
}

/** The place under a point of the globe. */
export function fromGlobe([x, y, z]: Vector): LatitudeLongitude {
  return placeOf([x, -z, y]);
}

/** The direction to a point of an area. `east` and `north` go from -0.5 to 0.5, from side to side. */
function within(area: PlanetArea, radius: number, east: number, north: number): Vector {
  const centre = direction(area);
  const around = area.longitude * DEGREE;
  const toEast: Vector = [-Math.sin(around), Math.cos(around), 0];
  // centre x east
  const toNorth: Vector = [-centre[2] * toEast[1], centre[2] * toEast[0], centre[0] * toEast[1] - centre[1] * toEast[0]];
  const [right, up] = [east, north].map((part) => Math.tan((part * area.width) / radius));
  return centre.map((axis, i) => axis + toEast[i] * right + toNorth[i] * up) as Vector;
}

/** The place at a point of an area. */
export function placeWithin(area: PlanetArea, radius: number, east: number, north: number): LatitudeLongitude {
  return placeOf(within(area, radius, east, north));
}

/** The outline of an area on the globe, `distance` from its centre, as points of a closed line. */
export function outline(area: PlanetArea, radius: number, distance: number, steps = 32): Vector[] {
  const corners = [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]];
  return corners.flatMap(([east, north], side) => {
    const [nextEast, nextNorth] = corners[(side + 1) % 4];
    return Array.from({ length: steps }, (_, step) => {
      const part = step / steps;
      const point = within(area, radius, east + (nextEast - east) * part, north + (nextNorth - north) * part);
      const length = Math.hypot(...point);
      return toThree(point.map((axis) => (axis / length) * distance) as Vector);
    });
  });
}

/** The places whose name has each word of `query`. */
export function findPlaces(places: PlanetPlace[], query: string): PlanetPlace[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return places.filter((place) => words.every((word) => place.name.toLowerCase().includes(word)));
}

/** The switches of the objects, in the order of the screen. */
export const OBJECT_SWITCHES = ["rocks", "trees", "plants"] as const;

export const NO_OBJECTS: PlanetObjects = { rocks: false, trees: false, plants: false, ground_cover_width: null };

/** The switches that are on. */
export function chosenObjects(objects: PlanetObjects): string[] {
  return OBJECT_SWITCHES.filter((kind) => objects[kind]);
}

export function areaLabel(area: ChosenArea): string {
  const place = `${Number((area.width / 1000).toFixed(2))} km at ${area.latitude.toFixed(2)}, ${area.longitude.toFixed(2)}`;
  return [place, ...chosenObjects(area.objects)].join(", ");
}
