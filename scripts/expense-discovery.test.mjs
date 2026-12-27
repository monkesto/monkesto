import { test } from "node:test";
import assert from "node:assert/strict";
import { applyOrganizationEvent } from "../src/expense/view/discovery-state.ts";

const event = (organizationId, kind, value = {}) => ({ organizationId, change: { case: kind, value } });

test("historical removal followed by rejoining preserves the name and membership", () => {
  const organizations = new Map();
  for (const change of [
    event("a", "created", { name: "First organization" }),
    event("a", "memberAdded"),
    event("b", "created", { name: "Second organization" }),
    event("b", "memberAdded"),
    event("a", "memberRemoved"),
    event("a", "memberAdded"),
  ]) applyOrganizationEvent(organizations, change);
  assert.deepEqual(organizations.get("a"), { id: "a", name: "First organization", member: true });
  assert.equal(organizations.get("b").member, true);
});

test("incomplete replay cannot create an unnamed selectable organization", () => {
  const organizations = new Map();
  assert.throws(() => applyOrganizationEvent(organizations, event("a", "memberAdded")), /Incomplete/);
  assert.equal(organizations.size, 0);
});
