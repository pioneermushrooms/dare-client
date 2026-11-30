// Enter (start.mjs play()) pressed before the page knows who is signed in: the home page's enter=1 (Fly in
// Foundation and Skip tutorial come back that way) presses it as soon as the button is enabled. A signed-in
// pilot must not be asked to sign in. Run with `node --test web/test/start-play.test.mjs`.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import vm from "node:vm";

const source = fs.readFileSync(new URL("../client/start.mjs", import.meta.url), "utf8");
const from = source.indexOf("async function play() {");
const block = source.slice(from, source.indexOf("\n}\n", from) + 3);
assert.ok(from > 0 && block.includes("askToSignIn"));

function page({ signedInAs, gate = "play" }) {
  const calls = [];
  let known;
  const context = {
    console,
    foundationTrainingGate: async () => gate,
    foundationChatLeave: async () => {},
    button: { disabled: false, classList: { remove() {} } },
    label: {},
    entry: { hidden: false },
    picker: { value: "" },
    me: null,
    flyAsGuest: false,
    showProgress: false,
    say: () => {},
    showLoading: () => Promise.resolve(),
    showPilot: () => {},
    guestPassword: () => "",
    askToSignIn: async () => { calls.push("askToSignIn"); },
    gamePass: async () => { calls.push("gamePass"); return { name: context.me, pass: "p" }; },
    enter: (name) => { calls.push(`enter ${name}`); },
  };
  context.meKnown = new Promise((resolve) => { known = () => { context.me = signedInAs; resolve(); }; });
  vm.createContext(context);
  vm.runInContext(`${block}; this.play = play;`, context);
  return { calls, play: context.play, known: () => known() };
}

test("Enter before the sign-in check: a signed-in pilot flies without the sign-in box", async () => {
  const p = page({ signedInAs: "ada" });
  const playing = p.play();
  await new Promise((r) => setTimeout(r, 10));
  assert.deepEqual(p.calls, [], "nothing happens until the check is back");
  p.known();
  await playing;
  assert.deepEqual(p.calls, ["gamePass", "enter ada"]);
});

test("Enter before the sign-in check: a signed-out visitor gets the sign-in box", async () => {
  const p = page({ signedInAs: null });
  const playing = p.play();
  p.known();
  await playing;
  assert.deepEqual(p.calls, ["askToSignIn"]);
});

test("training: the gate answers train, so no sign-in and no zone", async () => {
  const p = page({ signedInAs: "ada", gate: "train" });
  const playing = p.play();
  p.known();
  await playing;
  assert.deepEqual(p.calls, []);
});
