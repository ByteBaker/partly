// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

import { createRequire } from "node:module";
import { createInterface } from "node:readline";

const { Client, ContextTypeError, Decision, RefreshError } = createRequire(import.meta.url)("../../../sdk/node");
const errors = {
  ResultTypeError: "result_type", NamedTypeError: "named_type",
  FlagNotFoundError: "flag_not_found",
  InvalidContextError: "invalid_context",
  ContextTypeError: "context_type",
  PolicyNotReadyError: "policy_not_ready",
  KeyRevokedError: "key_revoked", AuthenticationError: "authentication",
  InvalidPolicyError: "invalid_policy",
  RefreshError: "refresh",
  ClientClosedError: "client_closed",
};
let client;

try {
  for await (const line of createInterface({ input: process.stdin })) {
    const command = JSON.parse(line);
    let result = { ok: true };
    try {
      switch (command.op) {
        case "build": {
          const builder = Client.builder().url(command.url).environment(command.environment).applicationId(command.application_id).secretKey(command.key)
            .pollInterval(command.interval).timeout(command.timeout);
          if (command.ca_bundle) builder.caBundle(command.ca_bundle);
          if (command.cache_dir) builder.cacheDir(command.cache_dir);
          client = builder.build();
          break;
        }
        case "init":
          await client.init();
          break;
        case "evaluate": {
          const decision = client.evaluate(command.flag, command.context);
          if (decision !== Decision.ENABLED && decision !== Decision.DISABLED) {
            throw new Error("SDK returned an unknown decision");
          }
          result = { decision: decision === Decision.ENABLED ? "enabled" : "disabled" };
          break;
        }
        case "explain":
          result = client.explain(command.flag, command.context);
          break;
        case "resolve": {
          result = client.resolve(command.flag, command.kind, command.context, command.expected_type);
          const method = { string: 'evaluateString', integer: 'evaluateInteger', float: 'evaluateFloat', object: 'evaluateObject' }[command.kind];
          const value = command.kind === 'named' ? client.evaluateNamed(command.flag, command.expected_type, command.context) : client[method](command.flag, command.context);
          if (JSON.stringify(value) !== JSON.stringify(result.value)) throw new Error('Typed getter mismatch');
          if (typeof value === 'object') { value.extra = 'mutation'; if (client.evaluateObject(command.flag, command.context).extra) throw new Error('Result changed cached policy'); }
          break;
        }
        case "refresh":
          result = { updated: await client.refresh() };
          break;
        case "close":
          await client.close();
          break;
        default:
          throw new Error(`Unknown contract operation: ${command.op}`);
      }
    } catch (error) {
      const name = error instanceof RefreshError ? "RefreshError" : error.name;
      if (!Object.hasOwn(errors, name)) throw error;
      result = { error: errors[name] };
      if (error instanceof ContextTypeError) {
        const { flag_key, k, op, expected_type, actual_type } = error;
        Object.assign(result, { flag_key, k, op, expected_type, actual_type });
      }
    }
    process.stdout.write(`${JSON.stringify(result)}\n`);
  }
} finally {
  if (client) await client.close();
}
