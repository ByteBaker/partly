// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

const byId = id => document.getElementById(id);
const policy = byId('policy'), key = byId('key'), context = byId('context');
const run = byId('run'), cancel = byId('cancel'), status = byId('status');
const result = byId('result'), error = byId('error');
const presets = {
  percentage: { key: 'new_checkout', flag: {mode: 'percentage', percentage: 35}, context: {id: 'shopper-204'} },
  custom: { key: 'priority_support', flag: {mode: 'custom', action: 'enable',
    groups: [[{k: 'plan', op: 'matches', v: 'pro'}, {k: 'seats', op: 'ge', v: 10}]]}, context: {plan: 'pro', seats: 12} },
  record: { key: 'checkout_layout', types: {Checkout: {kind: 'record', fields: {layout: 'string', limit: 'integer'}}},
    flag: {mode: 'typed', result_type: 'Checkout', selected: {layout: 'wide', limit: 30}, other: {layout: 'compact', limit: 5},
      rollout: {mode: 'custom', action: 'enable', groups: [[{k: 'device', op: 'matches', v: 'desktop'}]]}}, context: {device: 'desktop'} },
};
const operators = {le: '≤', lt: '<', ge: '≥', gt: '>', eq: '=', prefix: 'starts with', suffix: 'ends with',
  contains: 'contains', matches: 'matches', regex: 'matches regex', is: 'is'};
let worker, timer, ready = false, evaluating = false, evaluateWhenReady = true;

function element(tag, text) {
  const node = document.createElement(tag); node.textContent = text; return node;
}
function draw({ result: value, rollout }) {
  if (value.kind === 'object') {
    const fields = document.createElement('dl');
    for (const [key, field] of Object.entries(value.value)) fields.append(element('dt', key), element('dd', String(field)));
    result.append(fields);
  } else result.append(element('strong', typeof value.value === 'string' ? JSON.stringify(value.value) : String(value.value)));
  result.append(element('p', [value.kind, value.named_type, value.variant].filter(Boolean).join(' · ')), element('h3', 'Rollout'));
  if (rollout.mode === 'custom') {
    result.append(element('p', rollout.action === 'enable' ? 'Select when any group matches.' : 'Select when no group matches.'));
    rollout.groups.forEach((group, index) => {
      const section = document.createElement('section');
      section.append(element('h4', `Group ${index + 1} · ${group.matched ? 'Matched' : 'Did not match'}`));
      for (const rule of group.conditions) section.append(element('p', `${rule.k} ${operators[rule.op]} ${rule.expected} · ${rule.matched ? 'Matched' : 'Did not match'}`));
      result.append(section);
    });
  } else result.append(element('p', rollout.mode === 'percentage' ? `Bucket ${rollout.bucket} of 10000. Select below ${rollout.threshold}.`
    : rollout.mode === 'enabled' ? 'Everyone selected.' : 'Nobody selected.'));
}

function stopWorker() {
  clearTimeout(timer); worker?.terminate(); worker = undefined;
  ready = false; evaluating = false; cancel.hidden = true; run.disabled = false;
}
function showError(message) {
  result.replaceChildren(); error.textContent = message; error.hidden = false; status.textContent = '';
}
function load() {
  stopWorker(); run.disabled = true; status.textContent = 'Loading evaluator…';
  const failed = () => {
    stopWorker(); run.textContent = 'Retry evaluator'; showError('The evaluator could not load. Retry to load the local WebAssembly file.');
  };
  let source;
  try { source = new Worker(new URL('./worker.js', import.meta.url), {type: 'module'}); } catch { failed(); return; }
  worker = source;
  timer = setTimeout(failed, 15000);
  source.onerror = event => { event.preventDefault(); if (source === worker) failed(); };
  source.onmessage = ({ data }) => {
    if (source !== worker) return;
    clearTimeout(timer); run.disabled = false; cancel.hidden = true; evaluating = false; status.textContent = '';
    if (data.ready) {
      ready = true; run.textContent = 'Evaluate';
      if (evaluateWhenReady) evaluate();
    } else if (data.error) showError(data.error);
    else draw(data);
  };
}
function clearResult() {
  error.hidden = true; result.replaceChildren(); evaluateWhenReady = false;
  if (evaluating) load();
  if (ready) status.textContent = 'Ready to evaluate.';
}
function evaluate() {
  clearResult();
  if (!ready) { evaluateWhenReady = true; load(); return; }
  const bytes = new TextEncoder();
  if (bytes.encode(policy.value).length > 65536 || bytes.encode(context.value).length > 16384) {
    showError('Use a policy up to 64 KiB and context up to 16 KiB.'); return;
  }
  evaluating = true; run.disabled = true; cancel.hidden = false; status.textContent = 'Evaluating…';
  timer = setTimeout(() => {
    stopWorker(); showError('Evaluation timed out. Shorten the policy or context and try again.');
  }, 3000);
  worker.postMessage({policy: policy.value, key: key.value, context: context.value});
}
function select(name) {
  const example = presets[name];
  key.value = example.key;
  policy.value = JSON.stringify({schema_version: example.types ? 2 : 1, project: 'default', environment: 'development',
    application_id: 'storefront', revision: 1, types: example.types, flags: {[example.key]: example.flag}}, null, 2);
  context.value = JSON.stringify(example.context, null, 2);
  clearResult(); evaluateWhenReady = true;
  if (ready) evaluate();
}
for (const radio of document.getElementsByName('preset')) radio.onchange = () => select(radio.value);
for (const field of [policy, key, context]) field.oninput = clearResult;
run.onclick = evaluate;
cancel.onclick = () => { evaluateWhenReady = false; load(); };
select('percentage'); load();
