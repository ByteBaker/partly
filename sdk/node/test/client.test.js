// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

"use strict";
const { test } = require("node:test");
const assert = require("node:assert/strict");
const http = require("node:http");
const { once } = require("node:events");
const { Client, Decision, ContextTypeError, InvalidContextError, FlagNotFoundError, ClientClosedError, PolicyNotReadyError } = require("..");

test("builder validates without contacting the server", async () => {
  for (const url of ["ftp://host", "http://u:p@host", "http://host/path", "http://host?", "http://host#x", "http://host:99999"]) {
    assert.throws(() => Client.builder().url(url).environment("development").applicationId("app_test").secretKey("key").build(), TypeError);
  }
  for (const timeout of [0, -1, NaN, Infinity, true, 2147484]) {
    assert.throws(() => Client.builder().url("http://localhost").environment("development").applicationId("app_test").secretKey("key").timeout(timeout).build(), TypeError);
  }
  assert.throws(() => Client.builder().url("http://localhost").environment("development").applicationId("app_test").secretKey("key\n").build(), TypeError);
  const client = Client.builder().url("http://127.0.0.1:1").environment("development").applicationId("app_test").secretKey("key").build();
  assert.throws(() => client.evaluate("flag"), PolicyNotReadyError);
  await client.close();
  await assert.rejects(client.init(), ClientClosedError);
});

test("concurrent init, native errors, and close during a download", async () => {
  let requests = 0;
  const policy = { schema_version: 1, application_id: "app_test", project: "default", environment: "development", revision: 1,
    flags: { flag: { mode: "custom", action: "enable", groups: [[{ k: "age", op: "ge", v: 18 }]] } } };
  const server = http.createServer((request, response) => {
    requests++;
    if (requests > 1) return;
    response.writeHead(200, { ETag: '"one"' });
    response.end(JSON.stringify(policy));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const client = Client.builder().url(`http://127.0.0.1:${server.address().port}`).environment("development").applicationId("app_test").secretKey("key").build();
  try {
    await Promise.all(Array.from({ length: 10 }, () => client.init()));
    assert.equal(requests, 1);
    assert.equal(client.evaluate("flag", { age: 21 }), Decision.ENABLED);
    assert.equal(client.evaluate("flag", { age: 17 }), Decision.DISABLED);
    assert.throws(() => client.evaluate("flag", { age: "private-value" }), error =>
      error instanceof ContextTypeError && error instanceof InvalidContextError &&
      error.k === "age" && error.op === "ge" && error.expected_type === "number" &&
      error.actual_type === "string" && !error.message.includes("private-value"));
    for (const age of [NaN, Infinity, 9007199254740992, null, {}, [], undefined, () => 18]) {
      assert.throws(() => client.evaluate("flag", { age }), InvalidContextError);
    }
    assert.throws(() => client.evaluate("flag", { age: 21, [Symbol("id")]: "private" }), InvalidContextError);
    const started = once(server, "request");
    const refresh = client.refresh();
    const rejected = assert.rejects(refresh, ClientClosedError);
    await started;
    assert.equal(client.evaluate("flag", { age: 21 }), Decision.ENABLED);
    await client.close();
    await rejected;
    assert.deepEqual(client.explain("flag", { age: 21 }).rollout, { mode: "custom", action: "enable",
      groups: [{ matched: true, conditions: [{ k: "age", op: "ge", expected: "18", matched: true }] }] });
    assert.equal(client.evaluate("flag", { age: 21 }), Decision.ENABLED);
    await client.close();
  } finally {
    await client.close();
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  }
});

test("context capture preserves values and shared error details", async () => {
  const policy = { schema_version: 1, application_id: "app_test", project: "default", environment: "development", revision: 1,
    flags: {
      adult: { mode: "custom", action: "enable", groups: [[{ k: "age", op: "ge", v: 18 }]] },
      huge: { mode: "custom", action: "enable", groups: [[{ k: "age", op: "eq", v: 9007199254740992 }]] },
      always: { mode: "enabled" },
    } };
  const server = http.createServer((_request, response) => {
    response.writeHead(200, { ETag: '"one"' });
    response.end(JSON.stringify(policy));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const client = Client.builder().url(`http://127.0.0.1:${server.address().port}`).environment("development").applicationId("app_test").secretKey("key").build();
  try {
    await client.init();
    const context = { age: 17 };
    Object.defineProperty(context, "toJSON", { value: () => ({ age: 21 }) });
    assert.equal(client.evaluate("adult", context), Decision.DISABLED);
    let reads = 0;
    assert.equal(client.evaluate("huge", {
      get age() { return ++reads === 1 ? 18 : 9007199254740992; },
    }), Decision.DISABLED);
    assert.equal(reads, 1);
    for (const [age, actual_type] of [[null, "null"], [[], "array"], [{}, "object"]]) {
      assert.throws(() => client.evaluate("adult", { age }), error => {
        assert.ok(error instanceof ContextTypeError);
        assert.deepEqual(
          [error.flag_key, error.k, error.op, error.expected_type, error.actual_type],
          ["adult", "age", "ge", "number", actual_type],
        );
        return true;
      });
      assert.throws(() => client.evaluate("always", { age }), error =>
        error instanceof ContextTypeError && error.op === null &&
        error.expected_type === "string, number, or boolean" && error.actual_type === actual_type);
    }
    assert.throws(() => client.evaluate("adult", { extra: null }), error =>
      error instanceof InvalidContextError && !(error instanceof ContextTypeError) && error.k === "age");
    for (const invalid of [null, [], { age: null }, { age: NaN }, { age: 1n }]) {
      assert.throws(() => client.evaluate("missing", invalid), error =>
        error instanceof FlagNotFoundError && error.flag_key === "missing");
    }
    const nested = { toJSON() { throw new Error("Must not run"); } };
    assert.throws(() => client.evaluate("adult", { age: nested }), ContextTypeError);
    Object.defineProperty(Object.prototype, "toJSON", {
      configurable: true, value() { throw new Error("Must not run"); },
    });
    try {
      assert.equal(client.evaluate("adult", { age: 17 }), Decision.DISABLED);
      assert.throws(() => client.evaluate("adult", { age: [] }), ContextTypeError);
    } finally {
      delete Object.prototype.toJSON;
    }
  } finally {
    await client.close();
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  }
});

test("application scope is required and validated", () => {
  for (const value of [undefined, "", "Bad", "app name", "app\n", "x".repeat(65)]) {
    assert.throws(() => Client.builder().url("http://localhost").secretKey("key").environment("development").applicationId(value).build(), TypeError);
    assert.throws(() => Client.builder().url("http://localhost").secretKey("key").environment(value).applicationId("app_test").build(), TypeError);
  }
});

test("persistent cache only recovers transient outages and respects Retry-After", async t => {
  const { mkdtemp, rm } = require("node:fs/promises");
  const { tmpdir } = require("node:os");
  const { join } = require("node:path");
  const { AuthenticationError, RefreshError, KeyRevokedError } = require("..");
  const dir = await mkdtemp(join(tmpdir(), "partly-cache-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const requests = [];
  let status = 200;
  let revoked = false;
  const server = http.createServer((request, response) => {
    requests.push(request.headers["if-none-match"]);
    const code = status === 200 && request.headers["if-none-match"] ? 304 : status;
    response.writeHead(code, { ETag: '"one"', "Retry-After": "120", "X-Partly-Error": revoked ? "key_revoked" : "" });
    response.end(JSON.stringify({ schema_version: 1, application_id: "app_test", project: "default",
      environment: "development", revision: 1, flags: { enabled: { mode: "enabled" } } }));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => { server.closeAllConnections(); server.close(); });
  const builder = Client.builder().url(`http://127.0.0.1:${server.address().port}`).environment("development")
    .applicationId("app_test").secretKey("key").cacheDir(dir).pollInterval(0.01);
  const { PolicyCache } = require(`../native/${process.platform}-${process.arch}/partly.node`);
  const cache = new PolicyCache(dir, `http://127.0.0.1:${server.address().port}`, "development", "app_test", "key");
  assert.deepEqual(JSON.parse(await cache.run("save", '"future"', Buffer.from('{"schema_version":999}'))), {});
  await cache.run("close", "", Buffer.alloc(0));
  const incompatible = builder.build();
  try {
    status = 503;
    await assert.rejects(incompatible.init(), error => error instanceof RefreshError && error === incompatible.lastRefreshError);
    assert.equal(incompatible.lastCacheError, "invalid cache");
    assert.throws(() => incompatible.hasFlag("enabled"), PolicyNotReadyError);
  } finally { await incompatible.close(); }
  const writer = builder.build();
  const contender = builder.build();
  try {
    status = 403;
    await assert.rejects(writer.init(), AuthenticationError);
    status = 200;
    await contender.init();
    assert.ok(contender.lastCacheError);
    assert.equal(contender.evaluate("enabled"), Decision.ENABLED);
    await writer.close();
    await contender.refresh();
    assert.equal(contender.lastCacheError, null);
    assert.equal(await contender.refresh(), false);
    assert.equal(requests.at(-1), '"one"');
  } finally {
    await Promise.all([writer.close(), contender.close()]);
  }
  const cold = builder.build();
  try {
    status = 403;
    await assert.rejects(cold.init(), AuthenticationError);
    assert.throws(() => cold.hasFlag("enabled"), PolicyNotReadyError);
    status = 503;
    requests.length = 0;
    await cold.init();
    assert.ok(cold.lastRefreshError instanceof RefreshError && cold.lastConfirmedAt);
    assert.equal(cold.evaluate("enabled"), Decision.ENABLED);
    await new Promise(resolve => setTimeout(resolve, 60));
    assert.deepEqual(requests, [undefined]);
    status = 304;
    assert.equal(await cold.refresh(), false);
    assert.equal(requests.at(-1), '"one"');
    assert.equal(cold.lastRefreshError, null);
    await once(server, "request", { signal: AbortSignal.timeout(1000) });
    status = 429;
    await assert.rejects(cold.refresh(), RefreshError);
    const count = requests.length;
    await new Promise(resolve => setTimeout(resolve, 60));
    assert.equal(requests.length, count);
    status = 401;
    revoked = true;
    await assert.rejects(cold.refresh(), KeyRevokedError);
  } finally { await cold.close(); }
  const restarted = builder.build();
  try {
    status = 403;
    requests.length = 0;
    await assert.rejects(restarted.init(), KeyRevokedError);
    assert.equal(restarted.lastConfirmedAt, null);
    assert.deepEqual(requests, []);
  } finally { await restarted.close(); }
});
