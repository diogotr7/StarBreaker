import { test } from "node:test";
import assert from "node:assert/strict";
import { packageNameFor, styleList } from "./character-export.ts";

test("a package name is the file stem with only the characters character build accepts", () => {
  assert.equal(packageNameFor("/games/sc/user/client/0/customcharacters/Me.chf", "Male"), "Me");
  assert.equal(packageNameFor("C:\\chars\\My Char.v2.CHF", "Female"), "My_Char_v2");
  assert.equal(packageNameFor(null, "Female"), "Default_Female");
  assert.equal(packageNameFor("/x/.chf", "Male"), "Default_Male");
});

test("the selected styles field gives trimmed option ids", () => {
  assert.deepEqual(styleList(" hair_33, ,makeup_a ,"), ["hair_33", "makeup_a"]);
  assert.deepEqual(styleList(""), []);
});
