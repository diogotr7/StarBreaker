import { test } from "node:test";
import assert from "node:assert/strict";
import { NO_OBJECTS, areaLabel, chosenObjects, findPlaces, fromGlobe, onGlobe, outline, placeWithin } from "./planet-area.ts";

const near = (found, wanted) =>
  assert.ok(found.every((value, i) => Math.abs(value - wanted[i]) < 1e-9), `${found} is not ${wanted}`);

// SphereGeometry of three: the left edge of the texture (longitude -180) is at -X, a quarter further at +Z.
test("a place is where the texture of the sphere has it", () => {
  near(onGlobe({ latitude: 0, longitude: -180 }), [-1, 0, 0]);
  near(onGlobe({ latitude: 0, longitude: -90 }), [0, 0, 1]);
  near(onGlobe({ latitude: 0, longitude: 0 }), [1, 0, 0]);
  near(onGlobe({ latitude: 90, longitude: 0 }, 2), [0, 2, 0]);
});

test("a point of the globe gives its place back", () => {
  const place = { latitude: 36.21, longitude: -146.98 };
  assert.deepEqual(fromGlobe(onGlobe(place)), place);
  assert.deepEqual(fromGlobe(onGlobe(place, 3)), place);
});

test("the sides of an area are half its width from the centre", () => {
  // On the equator of a body with a radius of 1 rad = 1 km: 0.2 km is 0.2 rad.
  const area = { latitude: 0, longitude: 30, width: 200, detail: null };
  const degrees = 0.1 * (180 / Math.PI);
  const place = (east, north) => Object.values(placeWithin(area, 1000, east, north));
  const close = (found, wanted) => assert.ok(found.every((value, i) => Math.abs(value - wanted[i]) < 1e-5), `${found}`);
  close(place(0, 0), [0, 30]);
  close(place(0.5, 0), [0, 30 + degrees]);
  close(place(0, 0.5), [degrees, 30]);
  assert.ok(outline(area, 1000, 1.5).every((point) => Math.abs(Math.hypot(...point) - 1.5) < 1e-12));
  assert.equal(outline(area, 1000, 1, 8).length, 32);
});

test("a search takes the words in any order", () => {
  const places = ["New Babbage", "Shubin Mining Facility SM0-10"].map((name) => ({ name }));
  const names = (query) => findPlaces(places, query).map((place) => place.name);
  assert.deepEqual(names("babb"), ["New Babbage"]);
  assert.deepEqual(names("facility shubin"), ["Shubin Mining Facility SM0-10"]);
  assert.equal(names("").length, 2);
  assert.equal(names("orison").length, 0);
});

test("the objects are off until they are chosen, and the label names them", () => {
  const area = { latitude: 1, longitude: 2, width: 10_000, detail: null, objects: NO_OBJECTS };
  assert.deepEqual(chosenObjects(NO_OBJECTS), []);
  // A width alone chooses nothing.
  assert.deepEqual(chosenObjects({ ...NO_OBJECTS, ground_cover_width: 500 }), []);
  assert.equal(areaLabel(area), "10 km at 1.00, 2.00");
  assert.equal(areaLabel({ ...area, objects: { ...NO_OBJECTS, plants: true, rocks: true } }), "10 km at 1.00, 2.00, rocks, plants");
});
