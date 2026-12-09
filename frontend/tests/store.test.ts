// [LAYER: UI]
import assert from "node:assert/strict";
import test from "node:test";
import { parseSseBuffer } from "../src/api/stream.ts";
import { formatMoney } from "../src/types/store.ts";

test("formatMoney formats USD and non-USD currencies", () => {
  assert.equal(formatMoney(3200, "USD"), "$32.00");
  assert.equal(formatMoney(0, "USD"), "$0.00");
  assert.equal(formatMoney(1999, "EUR"), "EUR 19.99");
});

test("parseSseBuffer handles split chunks, keep-alive comments, and structured frames", () => {
  const chunk1 = ": keep-alive\n\nevent: stage\ndata: {\"stage\":\"validating\",\"percent\":25}\n\nevent: comp";
  const pass1 = parseSseBuffer(chunk1);
  assert.equal(pass1.events.length, 1);
  assert.equal(pass1.events[0].event, "stage");
  assert.equal(JSON.parse(pass1.events[0].data).percent, 25);
  assert.equal(pass1.remainder, "event: comp");

  const chunk2 = `${pass1.remainder}lete\nid: 42\ndata: {"result":{"ok":true}}\n\n`;
  const pass2 = parseSseBuffer(chunk2);
  assert.equal(pass2.events.length, 1);
  assert.equal(pass2.events[0].event, "complete");
  assert.equal(pass2.events[0].id, "42");
  assert.deepEqual(JSON.parse(pass2.events[0].data), { result: { ok: true } });
  assert.equal(pass2.remainder, "");
});
