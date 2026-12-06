# Evaluation rules

Shared policy validation and flag evaluation live in `sdk/rust/src/evaluator`, exposed as `partly::evaluator`. The server and all language bindings depend on the Rust SDK with default features disabled. This compiles the same evaluator without HTTP, storage, or language-binding dependencies.

Within that module, `models.rs` defines policy and error types. `policy.rs` validates snapshots, `rules.rs` handles conditions and regexes, `numbers.rs` preserves numeric precision, and `evaluation.rs` makes decisions and computes percentage buckets. `values/` separates result models, schema validation, and typed resolution. Public types and functions are exported from `mod.rs`; unit tests live in `tests.rs`.

## Policy format

```json
{
  "schema_version": 1,
  "application_id": "app_example",
  "project": "default",
  "environment": "development",
  "revision": 1,
  "flags": {
    "new_checkout": {"mode": "percentage", "percentage": 25},
    "search": {"mode": "enabled"},
    "banner": {"mode": "disabled"},
    "pro_checkout": {
      "mode": "custom",
      "action": "enable",
      "groups": [[
        {"k": "plan", "op": "matches", "v": "pro"},
        {"k": "age", "op": "ge", "v": 18}
      ]]
    }
  }
}
```

Flag, project, environment, and application keys use 1–64 lowercase ASCII letters, digits, `_`, or `-`. Percentages are integers from 0 to 100. Unknown fields, wrong types, and unsupported schema versions are rejected. Empty `flags` is valid. Policies are limited to 1 MiB (`MAX_POLICY_BYTES`).

`Policy::from_json()` parses and validates a policy once. For standalone flag JSON, also run `validate_json_number_limits()` on the original bytes to prevent rounded integer literals. `evaluate(flag_key, &context)` returns `Result<Decision, EvaluationError>`.

Context is a flat map of string keys to strings, numbers, or booleans. Nulls, arrays, and nested objects are rejected. Percentage mode requires a nonblank `id` of 1–256 UTF-8 bytes; other modes only need their rule fields.

## Typed policy format

A Boolean-only policy keeps the v1 shape above. Format v2 adds optional `types` and flags with `mode: "typed"`, `result_type`, `selected`, `other`, and `rollout`. The rollout is one of the existing four modes; nested typed rollouts are rejected. Example:

```json
{"mode":"typed","result_type":"string","selected":"wide","other":"compact","rollout":{"mode":"percentage","percentage":25}}
```

`Policy::resolve(key, &context, kind, expected_name)` returns an owned `Resolution`: `value`, base `kind`, `variant`, and optional `named_type`. Use `kind: "named"` and the exact type name for a native assertion. A wrong result kind or name is separate from a context error. `evaluate` remains Boolean-only and returns the existing `Decision` enum. Construct accepted policies with `Policy::from_json`, or call `validate` before evaluating manually constructed models.

Named type definitions, field limits, numeric result bounds, and compatibility rules are in [typed results](https://github.com/ByteBaker/partly/blob/main/docs/typed-results.md). Both result branches validate when accepting a policy; percentage hashing is unchanged.

## Custom rules

All conditions within a group must match; any group may match. Groups and rulesets cannot be empty. `action: "enable"` enables matches and disables non-matches; `"disable"` reverses this. Missing or wrongly typed required fields always return errors.

| Operators | Type | Comparison |
| --- | --- | --- |
| `le`, `lt`, `ge`, `gt`, `eq` | Number | ≤, <, ≥, >, = |
| `prefix`, `suffix`, `contains` | String | Starts with, ends with, contains |
| `matches` | String | Exact equality |
| `regex` | String | Pattern search; add `^` and `$` to match the whole string |
| `is` | Boolean | Equals literal true or false |

Strings are case-sensitive, with no trimming, normalization, or type conversion. Numeric `18` equals `18.0`; `"18"` and `true` are not numbers. Integers retain precision, including beyond 2^53, and must fit between −2^63 and 2^64−1. Out-of-range literals are rejected. Floats must be finite.

Rust regex patterns compile when accepting the policy. Invalid or oversized patterns, look-around, backreferences, and inline case-insensitive flags are rejected.

Policies allow up to 64 regex rules to bound compilation cost in the server and SDKs; other conditions remain bounded by the 1 MiB policy limit. Each regex may contain at most 1024 UTF-8 bytes, with a 256 KiB compiled-size limit and a 256 KiB DFA cache limit. Unicode classes and repetition can exceed the compiled-size limit even in a short pattern. These limits also apply to typed rollouts. Rejected refreshes keep the previously accepted policy.

All required fields in the selected flag are checked before matching, even if another group matches. Errors identify the flag and key, plus operator and types for type errors, without context values. Other flags' fields are not required.

## Stable percentage selection

The version 1 hash input is:

1. ASCII bytes `partly:v1:`.
2. Flag-key byte length as a four-byte unsigned big-endian integer, then the UTF-8 key bytes.
3. Context-ID byte length encoded the same way, then its UTF-8 bytes.

Compute SHA-256. Read the first four digest bytes as an unsigned big-endian integer, then take the remainder after division by 10,000. Percentage mode selects the subject when this bucket is less than `percentage * 100`.

Flag keys are immutable. The same flag key and ID use the same bucket across environments. Percentage and revision are excluded from the hash: increasing rollout keeps selected users, and adding users leaves existing decisions unchanged.

Fixed vectors:

| Flag key | Context ID | Bucket |
| --- | --- | --- |
| `checkout` | `user-42` | 9426 |
| `new_checkout` | `user-123` | 4195 |
| `checkout` | `用户-1` | 8114 |

Percentages describe hash buckets, not exact user counts. Small samples may differ. No user list is stored.

## Explain an evaluation

To try examples without installing the server, use the [standalone simulator](../crates/partly-playground/README.md). It runs this same evaluator in your browser.

Native clients expose `explain` (`Explain` in Go). This is a Partly SDK enhancement,
separate from the standard OpenFeature getters. It uses the accepted local policy,
returns the normal typed result, and does not report usage or make a network call.

The report contains `result` (value, kind, variant, and optional named type) and
`rollout`. Percentage results show the bucket and threshold. Custom rules show each
group and condition, including whether it matched. A condition's `expected` field
is its configured operand as JSON text, so large integers retain their exact digits.
Actual context values are omitted. Invalid context, unknown flags, missing policies,
and revoked keys produce the normal SDK errors.

In the dashboard, choose **Try context** on a flag. Enter a flat JSON object and
choose **Evaluate**. Clean flags use the saved definition; edited flags use the
current draft. The simulator sends this sample to the control plane and uses the
same Rust evaluator. It does not save context, change flags, or add usage/audit
records. Normal SDK evaluation stays local to the application.

![Trying sample context against a typed checkout flag](images/simulator.png)

The authenticated simulator endpoint is `POST /api/environments/{env}/simulate`:

```json
{"key":"new_checkout","context":{"id":"user-123"}}
```

Include `flag` to test a draft definition. Named types come from the current
environment. Viewer access is enough; the request is limited to 32 KiB. See the
[HTTP contract](openapi.json) for request and explanation schemas.

```sh
cargo test --locked -p partly-rust --no-default-features --lib
```

The optional `openapi` feature generates schemas for the control plane. It is disabled by default; SDK-only builds do not need Utoipa.

## License

[Apache-2.0](../sdk/rust/LICENSE). Preserve the license and attribution notices when redistributing.

Policy `application_id` identifies the selected application. SDKs verify it and the environment against their required builder settings on every full download, including initialization.
