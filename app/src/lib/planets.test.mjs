import { test } from "node:test";
import assert from "node:assert/strict";
import { bodyRows, exportableIds } from "./planets.ts";

const body = (id, children = [], blocked = null) => ({ id, name: id, kind: null, blocked, children });
const systems = [
  { id: "a", bodies: [body("star", [body("a1", [body("a1x")]), body("a2")])] },
  { id: "b", bodies: [body("b1", [], "no sun")] },
];

test("a body comes before the bodies that go around it", () => {
  const rows = bodyRows(systems[0].bodies).map((row) => [row.body.id, row.depth]);
  assert.deepEqual(rows, [["star", 0], ["a1", 1], ["a1x", 2], ["a2", 1]]);
});

test("a body with a reason cannot be exported", () => {
  assert.deepEqual(exportableIds(systems), ["star", "a1", "a1x", "a2"]);
});
