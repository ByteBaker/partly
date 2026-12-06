// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

"use strict";
const http = require("node:http");
const https = require("node:https");
const tls = require("node:tls");
const { readFile } = require("node:fs/promises");
const { once } = require("node:events");
const native = require(`./native/${process.platform}-${process.arch}/partly.node`);

class PartlyError extends Error {
  constructor(message) { super(message); this.name = new.target.name; }
}
class FlagNotFoundError extends PartlyError {}
class InvalidContextError extends PartlyError {}
class ContextTypeError extends InvalidContextError {}
class ResultTypeError extends PartlyError {}
class NamedTypeError extends ResultTypeError {}
class PolicyNotReadyError extends PartlyError {}
class AuthenticationError extends PartlyError {}
class KeyRevokedError extends AuthenticationError {}
class InvalidPolicyError extends PartlyError {}
class RefreshError extends PartlyError {}
class TransientError extends RefreshError {
  constructor(message, retryAfter) {
    super(message);
    let delay = 0;
    if (typeof retryAfter === "string") {
      if (/^\d+$/u.test(retryAfter)) delay = Number(retryAfter) * 1000;
      else if (/[A-Za-z]/u.test(retryAfter)) delay = Date.parse(retryAfter) - Date.now();
    }
    this.delay = Math.max(0, Math.min(86400000, delay || 0));
  }
}
class ClientClosedError extends PartlyError {}

const Decision = Object.freeze({ ENABLED: "enabled", DISABLED: "disabled" });
const evaluationErrors = {
  result_type: ResultTypeError, named_type: NamedTypeError,
  flag_not_found: FlagNotFoundError, invalid_context: InvalidContextError, context_type: ContextTypeError,
};

class ClientBuilder {
  #options = { interval: 30, timeout: 5 };
  url(value) { this.#options.url = value; return this; }
  secretKey(value) { this.#options.key = value; return this; }
  environment(value) { this.#options.environment = value; return this; }
  applicationId(value) { this.#options.applicationId = value; return this; }
  pollInterval(value) { this.#options.interval = value; return this; }
  timeout(value) { this.#options.timeout = value; return this; }
  cacheDir(value) { this.#options.cacheDir = value; return this; }
  caBundle(value) { this.#options.ca = value; return this; }
  build() {
    const options = { ...this.#options };
    let url;
    try { url = new URL(options.url); } catch { throw new TypeError("Supply an HTTP(S) control-plane URL"); }
    // eslint-disable-next-line no-control-regex -- Reject URL control characters before the parser normalizes them.
    if (typeof options.url !== "string" || /[\s\x00-\x20\x7f\\@]/u.test(options.url) ||
        !["http:", "https:"].includes(url.protocol) || !url.hostname ||
        url.username || url.password || url.pathname !== "/" || /[?#]/u.test(options.url)) {
      throw new TypeError("Supply an HTTP(S) origin without credentials or a path");
    }
    if (typeof options.key !== "string" || !/^[\x21-\x7e]+$/u.test(options.key)) {
      throw new TypeError("Supply a nonempty ASCII API Key without whitespace");
    }
    for (const value of [options.environment, options.applicationId]) {
      if (typeof value !== "string" || !/^[a-z0-9_-]{1,64}$/u.test(value)) throw new TypeError("Supply an environment name and application ID");
    }
    for (const value of [options.interval, options.timeout]) {
      if (typeof value !== "number" || !Number.isFinite(value) || value <= 0 || value * 1000 > 2147483647) {
        throw new TypeError("Interval and timeout must be positive seconds, at most 2147483");
      }
    }
    if (options.ca !== undefined && (typeof options.ca !== "string" || !options.ca || options.ca.includes("\0"))) {
      throw new TypeError("Supply a nonempty CA bundle path");
    }
    if (options.cacheDir !== undefined && (typeof options.cacheDir !== "string" || !options.cacheDir || options.cacheDir.includes("\0"))) {
      throw new TypeError("Supply a nonempty cache directory path");
    }
    options.url = new URL("/api/policy", url);
    return new Client(options);
  }
}

class Client {
  #options;
  #agent;
  #cache;
  #lastCacheError = null;
  #lastConfirmedAt = null;
  #failures = 0;
  #snapshot;
  #etag;
  #closed = false;
  #revoked = false;
  #queue = Promise.resolve();
  #timer;
  #polling = false;
  #abort = new AbortController();
  #lastError = null;
  #usagePending = new Set();
  #usageTask;
  #usageDue = 0;
  #usageRetryAt = 0;
  constructor(options) {
    this.#options = options;
    if (options.cacheDir) this.#cache = new native.PolicyCache(options.cacheDir, options.url.origin, options.environment, options.applicationId, options.key);
  }
  get lastConfirmedAt() { return this.#lastConfirmedAt; }
  get lastCacheError() { return this.#lastCacheError; }
  async #cacheOp(op, tag = "", body = Buffer.alloc(0)) {
    if (!this.#cache) return {};
    const result = JSON.parse(await this.#cache.run(op, tag, body));
    if (result.error === "key_revoked") {
      this.#revoke();
      throw this.#lastError;
    }
    if (op !== "close") this.#lastCacheError = result.error ?? null;
    return result;
  }
  static builder() { return new ClientBuilder(); }
  get lastRefreshError() { return this.#lastError; }
  hasFlag(flag) {
    if (this.#revoked) throw new KeyRevokedError("API Key revoked; build a new client with a valid key");
    if (!this.#snapshot) throw new PolicyNotReadyError("Await init first");
    return this.#snapshot.containsFlag(flag);
  }
  #checkOpen() { if (this.#revoked) throw new KeyRevokedError("API Key revoked; build a new client with a valid key"); if (this.#closed) throw new ClientClosedError("Client is closed"); }
  #serial(operation) {
    const next = this.#queue.then(operation);
    this.#queue = next.catch(() => {});
    return next;
  }
  init() {
    return this.#serial(async () => {
      this.#checkOpen();
      if (this.#snapshot) return;
      await this.#cacheOp("check");
      this.#checkOpen();
      if (!this.#agent) {
        try {
          const ca = this.#options.ca ? await readFile(this.#options.ca) : tls.rootCertificates;
          this.#checkOpen();
          this.#agent = this.#options.url.protocol === "https:"
            ? new https.Agent({ keepAlive: true, ca, rejectUnauthorized: true, minVersion: "TLSv1.2" })
            : new http.Agent({ keepAlive: true });
        } catch (error) {
          if (error instanceof ClientClosedError) throw error;
          throw new RefreshError("Cannot load TLS trust certificates");
        }
      }
      try { await this.#download(); }
      catch (error) {
        if (!(error instanceof TransientError)) throw error;
        const cached = await this.#cacheOp("load");
        if (cached.body === undefined) throw error;
        let snapshot;
        try { snapshot = await this.#parse(Buffer.from(cached.body)); }
        catch (invalid) {
          if (!(invalid instanceof InvalidPolicyError)) throw invalid;
          this.#checkOpen();
          this.#lastCacheError = "invalid cache";
          throw error;
        }
        this.#checkOpen();
        this.#snapshot = snapshot;
        this.#etag = cached.etag;
        this.#lastConfirmedAt = cached.confirmed_at;
      }
      this.#checkOpen();
      this.#usageDue = performance.now() + 60000;
      this.#polling = true;
      this.#schedule();
    });
  }
  refresh() {
    return this.#serial(async () => {
      this.#checkOpen();
      if (!this.#snapshot) throw new PolicyNotReadyError("Await init first");
      return this.#download();
    });
  }
  #schedule() {
    if (!this.#polling || this.#closed || this.#revoked) return;
    let delay = this.#options.interval * 1000;
    if (this.#lastError instanceof TransientError) {
      this.#failures = Math.min(6, this.#failures + 1);
      const ceiling = Math.min(Math.max(delay, 300000), delay * 2 ** this.#failures);
      delay = Math.max(delay, this.#lastError.delay, ceiling * (0.5 + Math.random() / 2));
    } else this.#failures = 0;
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => {
      this.#serial(async () => {
        if (!this.#closed && !this.#revoked && !this.#timer) await this.#download();
      }).catch(() => {});
      this.#timer = undefined;
    }, delay);
    this.#timer.unref();
  }
  async #request(flags, acceptedTag) {
    const headers = { Authorization: `Bearer ${this.#options.key}`, "X-Partly-Environment": this.#options.environment, "X-Partly-Application": this.#options.applicationId };
    if (flags) headers["Content-Type"] = "application/json";
    else if (acceptedTag) headers["If-None-Match"] = acceptedTag;
    const transport = this.#options.url.protocol === "https:" ? https : http;
    const request = transport.request(flags ? new URL("/api/usage", this.#options.url) : this.#options.url, {
      method: flags ? "POST" : "GET", headers, agent: this.#agent, signal: this.#abort.signal, rejectUnauthorized: true,
    });
    // Keep an error listener after response headers arrive; stream errors are handled below.
    request.on("error", () => {});
    const timer = setTimeout(() => request.destroy(new TransientError("Request timed out")), this.#options.timeout * 1000);
    try {
      request.end(flags ? JSON.stringify({ flags }) : undefined);
      const [response] = await once(request, "response");
      const status = response.statusCode;
      const tag = response.headers.etag;
      if (flags || status !== 200) {
        response.destroy();
        return { status, tag, retryAfter: response.headers["retry-after"], revoked: response.headers["x-partly-error"] === "key_revoked" };
      }
      const chunks = [];
      let length = 0;
      for await (const chunk of response) {
        length += chunk.length;
        if (length > 1024 * 1024) throw new InvalidPolicyError("Policy exceeds 1 MiB");
        chunks.push(chunk);
      }
      return { status, tag, body: Buffer.concat(chunks, length) };
    } finally {
      clearTimeout(timer);
      request.destroy();
    }
  }
  #revoke() {
    this.#revoked = true;
    this.#snapshot = undefined;
    this.#lastConfirmedAt = null;
    this.#etag = undefined;
    this.#usagePending.clear();
    clearTimeout(this.#timer);
    this.#abort.abort();
    this.#lastError = new KeyRevokedError("API Key revoked; build a new client with a valid key");
  }
  #recordUsage(flag) {
    if (this.#closed) return;
    this.#usagePending.add(flag);
    const now = performance.now();
    if (this.#usageTask || now < this.#usageRetryAt || (this.#usagePending.size < 128 && now < this.#usageDue)) return;
    const batch = [];
    for (const name of this.#usagePending) {
      batch.push(name);
      this.#usagePending.delete(name);
      if (batch.length === 128) break;
    }
    if (!this.#usagePending.size || now < this.#usageDue) this.#usageDue = now + 60000;
    this.#usageTask = Promise.resolve().then(() => this.#sendUsage(batch));
  }
  async #sendUsage(batch) {
    try {
      if (this.#closed || this.#revoked) return;
      const { status, revoked } = await this.#request(batch);
      if (status === 401 && revoked) {
        this.#revoke();
        await this.#cacheOp("revoke");
      }
      else if (status !== 204) throw new RefreshError("Usage request was not accepted");
    } catch {
      if (!this.#closed && !this.#revoked) {
        this.#usagePending = new Set([...batch.filter(flag => this.#snapshot.containsFlag(flag)), ...this.#usagePending]);
        this.#usageRetryAt = performance.now() + 60000;
      }
    } finally {
      this.#usageTask = undefined;
    }
  }
  async #parse(body) {
    let snapshot;
    try { snapshot = await native.parsePolicy(body); }
    catch { throw new InvalidPolicyError("Policy validation failed"); }
    this.#checkOpen();
    const scope = JSON.parse(snapshot.scope);
    if (scope[1] !== this.#options.environment || scope[2] !== this.#options.applicationId) throw new InvalidPolicyError("Policy does not match configured scope");
    if (this.#snapshot && this.#snapshot.scope !== snapshot.scope) throw new InvalidPolicyError("Policy scope changed");
    return snapshot;
  }
  async #download() {
    try {
      const acceptedTag = this.#lastCacheError ? undefined : this.#etag;
      const { status, tag, body, revoked, retryAfter } = await this.#request(undefined, acceptedTag);
      if (status === 401 && revoked) {
        this.#revoke();
        await this.#cacheOp("revoke");
        throw this.#lastError;
      }
      this.#checkOpen();
      if (status === 401 || status === 403) throw new AuthenticationError("API Key rejected");
      if (status === 304) {
        if (!acceptedTag || (tag !== undefined && tag !== acceptedTag)) {
          throw new InvalidPolicyError("Unchanged response has no matching policy");
        }
        await this.#cacheOp("confirm", this.#etag);
        this.#checkOpen();
        this.#lastError = null;
        this.#lastConfirmedAt = Math.floor(Date.now() / 1000);
        return false;
      }
      if (status === 429 || (status >= 500 && status < 600)) throw new TransientError(`Policy request returned HTTP ${status}`, retryAfter);
      if (status !== 200) throw new RefreshError(`Policy request returned HTTP ${status}`);
      if (typeof tag !== "string" || !/^"[\x21\x23-\x7e]+"$/u.test(tag)) {
        throw new InvalidPolicyError("Missing or invalid ETag");
      }
      const snapshot = await this.#parse(body);
      this.#checkOpen();
      await this.#cacheOp("save", tag, body);
      this.#checkOpen();
      this.#snapshot = snapshot;
      this.#etag = tag;
      for (const flag of this.#usagePending) {
        if (!snapshot.containsFlag(flag)) this.#usagePending.delete(flag);
      }
      this.#lastError = null;
      this.#lastConfirmedAt = Math.floor(Date.now() / 1000);
      return true;
    } catch (error) {
      const failure = this.#revoked ? new KeyRevokedError("API Key revoked; build a new client with a valid key")
        : this.#closed ? new ClientClosedError("Client is closed")
        : error instanceof PartlyError ? error
        : ["ECONNREFUSED", "ECONNRESET", "EPIPE", "EHOSTUNREACH", "ENETUNREACH", "ENOTFOUND", "EAI_AGAIN", "ETIMEDOUT"].includes(error.code)
          ? new TransientError("Network or timeout failure") : new RefreshError("Network, timeout, or TLS failure");
      this.#lastError = failure;
      throw failure;
    } finally {
      this.#schedule();
    }
  }
  evaluate(flag, context = {}) { return this.resolve(flag, "boolean", context).value ? Decision.ENABLED : Decision.DISABLED; }
  evaluateString(flag, context = {}) { return this.resolve(flag, "string", context).value; }
  evaluateInteger(flag, context = {}) { return this.resolve(flag, "integer", context).value; }
  evaluateFloat(flag, context = {}) { return this.resolve(flag, "float", context).value; }
  evaluateObject(flag, context = {}) { return this.resolve(flag, "object", context).value; }
  evaluateNamed(flag, expectedType, context = {}) { return this.resolve(flag, "named", context, expectedType).value; }
  explain(flag, context = {}) { return this.#evaluate(flag, null, context, null, true); }
  resolve(flag, kind, context = {}, expectedType = null) { return this.#evaluate(flag, kind, context, expectedType, false); }
  #evaluate(flag, kind, context, expectedType, explain) {
    if (this.#revoked) throw new KeyRevokedError("API Key revoked; build a new client with a valid key");
    if (!this.#snapshot) throw new PolicyNotReadyError("Await init first");
    if (typeof flag !== "string") throw new TypeError("Flag key must be a string");
    if (!this.#snapshot.containsFlag(flag)) {
      throw Object.assign(new FlagNotFoundError(`Flag '${flag}' is not defined in the loaded policy`), { flag_key: flag });
    }
    if (!explain) this.#recordUsage(flag);
    if (!explain && (typeof kind !== "string" || (expectedType !== null && typeof expectedType !== "string"))) throw new TypeError("Supply a result kind and an optional expected type name");
    if (context === null || typeof context !== "object" || Object.getOwnPropertySymbols(context).length ||
        ![Object.prototype, null].includes(Object.getPrototypeOf(context))) {
      throw new InvalidContextError("Context must be a flat object");
    }
    const values = Object.create(null);
    for (const [k, value] of Object.entries(context)) {
      if (typeof value === "number" && (!Number.isFinite(value) || (Number.isInteger(value) && !Number.isSafeInteger(value)))) {
        throw new InvalidContextError("Numbers must be finite; integers must be safe JavaScript integers");
      }
      // Capture primitives once; inert placeholders let Rust report the selected rule's expected type.
      values[k] = value === null || ["string", "number", "boolean"].includes(typeof value)
        ? value : Array.isArray(value) ? Object.setPrototypeOf([], null) : Object.create(null);
    }
    const request = Object.assign(Object.create(null), { flag, kind, expected_type: expectedType, context: values });
    if (explain) request.explain = true;
    const result = JSON.parse(this.#snapshot.evaluate(JSON.stringify(request)));
    if (result.error) {
      const ErrorType = evaluationErrors[result.error];
      if (!ErrorType) throw new PartlyError("Unknown native evaluation error");
      const { error: _, message, ...details } = result;
      throw Object.assign(new ErrorType(message), details);
    }
    const resolution = explain ? result.result : result;
    const valueType = { boolean: "boolean", string: "string", integer: "number", float: "number", object: "object" }[resolution.kind];
    if (!valueType || resolution.value === null || typeof resolution.value !== valueType || Array.isArray(resolution.value)) throw new InvalidPolicyError("Invalid native result");
    return result;
  }
  async close() {
    this.#closed = true;
    this.#usagePending.clear();
    clearTimeout(this.#timer);
    this.#abort.abort();
    await this.#queue;
    await this.#usageTask;
    this.#agent?.destroy();
    if (this.#revoked) await this.#cacheOp("revoke");
    await this.#cacheOp("close");
  }
}

module.exports = {
  Client, ClientBuilder, Decision, PartlyError, ResultTypeError, NamedTypeError, FlagNotFoundError, InvalidContextError, ContextTypeError,
  PolicyNotReadyError, AuthenticationError, KeyRevokedError, InvalidPolicyError, RefreshError, ClientClosedError,
};
