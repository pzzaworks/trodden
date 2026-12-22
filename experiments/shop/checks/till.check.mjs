import assert from "node:assert/strict";
import test from "node:test";
import { total } from "../server/money/till.mjs";

test("adds tax", () => assert.equal(total([{ cents: 1000, count: 2 }]), 2360));
