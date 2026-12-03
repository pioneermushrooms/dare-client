// The package's page ships blank and refuses to start until the operator names their zone and
// gateway; the Foundation site's page names its own, since the game has no zone built in.
// Run with `node --test web/test/*.test.mjs`.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { setupProblem } from "../package/play/setup.mjs";

const shipped = JSON.parse(fs.readFileSync(new URL("../package/play/config.json", import.meta.url), "utf8"));

test("the shipped config is blank and the page says what to fill in", () => {
  assert.equal(shipped.zone, "");
  assert.equal(shipped.gateway, "");
  const problem = setupProblem(shipped);
  assert.match(problem, /isn't set up yet/);
  assert.match(problem, /"zone"/);
  assert.match(problem, /"gateway"/);
});

test("a filled-in config is ready", () => {
  assert.equal(setupProblem({ zone: "zone.mine.net:5000", gateway: "https://zone.mine.net:4443/play/transport" }), "");
  assert.equal(setupProblem({ zone: "127.0.0.1:5000", gateway: "https://127.0.0.1:4443/play/transport" }), "");
});

test("malformed or example values are refused", () => {
  const gateway = "https://zone.mine.net:4443/play/transport";
  assert.match(setupProblem({ zone: "zone.mine.net", gateway }), /host:port/);
  assert.match(setupProblem({ zone: "zone.mine.net:0", gateway }), /host:port/);
  assert.match(setupProblem({ zone: ":5000", gateway }), /host:port/);
  assert.match(setupProblem({ zone: "zone.mine.net:5000", gateway: "http://zone.mine.net:4443/play/transport" }), /https/);
  assert.match(setupProblem({ zone: "zone.mine.net:5000", gateway: "not a url" }), /https/);
  assert.match(setupProblem({ zone: "zone.example.org:5000", gateway }), /"zone" is still the example/);
  assert.match(setupProblem({ zone: "zone.mine.net:5000", gateway: "https://zone.example.org:4443/play/transport" }), /"gateway" is still the example/);
});

test("the package page checks its setup before enabling Enter", () => {
  const page = fs.readFileSync(new URL("../package/play/play.mjs", import.meta.url), "utf8");
  assert.match(page, /import \{ setupProblem \} from "\.\/setup\.mjs"/);
  assert.match(page, /const missing = setupProblem\(config\) \|\|/);
});

test("the Foundation page names its zone before the game starts", () => {
  const page = fs.readFileSync(new URL("../client/start.mjs", import.meta.url), "utf8");
  const set = page.indexOf("game.configure_zone(ZONE");
  assert.ok(set > 0, "start.mjs must call configure_zone");
  assert.ok(set < page.indexOf("game.start_dare_in("), "configure_zone must come before start_dare_in");
});
