// The "training not yet recorded" marker (start.mjs): kept until an online game has reached the
// arena, where the queued `?tutorial done` is sent. Run with `node --test web/test/start-unrecorded.test.mjs`.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import vm from "node:vm";

const source = fs.readFileSync(new URL("../client/start.mjs", import.meta.url), "utf8");
const block = source.slice(
  source.indexOf("// unrecorded:begin"),
  source.indexOf("// unrecorded:end"),
);
assert.ok(block.includes("tellZoneTrainingDone") && block.includes("trainingToldToZone"));

function page(marked) {
  const store = new Map(marked ? [["dare.tutorial.unrecorded", "1"]] : []);
  const sent = [];
  const ticks = [];
  const context = {
    TUTORIAL_UNRECORDED_KEY: "dare.tutorial.unrecorded",
    localStorage: {
      getItem: (k) => store.get(k) ?? null,
      removeItem: (k) => store.delete(k),
    },
    game: { tutorial_command: (line) => sent.push(line) },
    console,
    setInterval: (fn) => { ticks.push(fn); return ticks.length; },
    clearInterval: () => { ticks.length = 0; },
  };
  vm.createContext(context);
  vm.runInContext(
    `${block}; this.tell = tellZoneTrainingDone; this.reached = trainingToldToZone;`,
    context,
  );
  return { ticks, store, sent, tell: context.tell, reached: context.reached };
}

test("a failed connection keeps the marker for the next try", () => {
  const p = page(true);
  p.tell("ada");
  assert.deepEqual(p.sent, ["?tutorial done"]);
  assert.ok(p.store.has("dare.tutorial.unrecorded"), "queued is not sent");
  // the page reloads on failure; nothing reached the arena
  assert.ok(p.store.has("dare.tutorial.unrecorded"));
});

test("it is sent again while the pilot stays, and cleared after the last", () => {
  const p = page(true);
  p.tell("ada");
  p.reached();
  p.reached(); // a second "playing" starts no second timer
  assert.equal(p.ticks.length, 1);
  const tick = p.ticks[0];
  for (let i = 0; i < 7; i++) tick();
  assert.equal(p.sent.length, 8, "queued once, resent seven times");
  assert.ok(p.store.has("dare.tutorial.unrecorded"), "still held while it may be dropped");
  tick();
  assert.equal(p.sent.length, 9);
  assert.ok(!p.store.has("dare.tutorial.unrecorded"));
});

test("the offline training reaching its arena does not clear it", () => {
  const p = page(true);
  p.reached(); // nothing was queued: this is the training's own "playing"
  assert.ok(p.store.has("dare.tutorial.unrecorded"));
});

test("a guest, or no marker, queues nothing", () => {
  const g = page(true);
  g.tell("guest");
  assert.deepEqual(g.sent, []);
  const n = page(false);
  n.tell("ada");
  assert.deepEqual(n.sent, []);
});
