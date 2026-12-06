// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

/* global $, node, input, label, button, environment, canManage, dashboardRequest, ops,
   track, untrack, isDirty, beforeUnload, confirmDiscard, resultSummary, auditChange */
/* exported openSimulator, openConfiguration */
"use strict";

function toolDialog(title, description, opener) {
  const dialog = node('dialog', '', 'tool-dialog');
  dialog.setAttribute('aria-label', title);
  const content = node('div', '', 'dialog-content');
  const error = node('p', '', 'notice error');
  error.setAttribute('role', 'alert'); error.hidden = true;
  const actions = node('div', '', 'dialog-actions');
  const close = button('Close', '', async () => {
    if (isDirty(dialog) && !await confirmDiscard()) return;
    untrack(dialog); dialog.close(); dialog.remove(); opener.focus();
  });
  dialog.oncancel = event => { event.preventDefault(); close.click(); };
  content.append(node('h2', title), node('p', description, 'muted'));
  actions.append(close); dialog.append(content, error, actions);
  document.body.append(dialog); dialog.showModal(); close.focus();
  function showError(message) { error.textContent = message; error.hidden = !message; }
  return { dialog, content, actions, close, showError };
}

function openSimulator(opener, key, flagDraft) {
  const { dialog, content, actions, showError } = toolDialog('Try context',
    `Test ${environment}/${key || '(new flag)'}. The control plane evaluates your sample without storing or logging it. Your flag and usage reports stay unchanged.`, opener);
  const field = node('textarea'); field.rows = 4; field.spellcheck = false;
  field.value = '{}'; field.maxLength = 32768; field.placeholder = '{"id":"customer-42"}';
  const output = node('div', '', 'simulation-result'); output.setAttribute('aria-live', 'polite');
  content.append(label('Context JSON', field), node('p', 'Enter a flat object with text, number or Boolean values.', 'small muted'), output);
  track(dialog, () => field.value);
  let generation = 0;
  field.oninput = () => { generation++; output.replaceChildren(); showError(''); run.disabled = false; };
  const run = button('Evaluate', 'primary', async () => {
    const request = ++generation;
    run.disabled = true; output.replaceChildren(); showError('');
    try {
      if (!key) throw new Error('Enter a flag key in the editor first.');
      let context;
      try { context = JSON.parse(field.value); } catch { throw new Error('Enter valid JSON for the context.'); }
      if (!context || Array.isArray(context) || typeof context !== 'object' ||
          Object.values(context).some(value => !['string', 'number', 'boolean'].includes(typeof value))) {
        throw new Error('Context must be a flat object with text, number or Boolean values.');
      }
      // Send the sample as entered so the shared evaluator receives exact 64-bit integers.
      const flag = flagDraft();
      const body = `{"key":${JSON.stringify(key)},${flag === undefined ? '' : `"flag":${JSON.stringify(flag)},`}"context":${field.value}}`;
      const response = await dashboardRequest(`/environments/${environment}/simulate`, 'POST', body);
      const { result, rollout } = await response.json();
      if (!dialog.open || request !== generation) return;
      output.append(node('h3', 'Result'), resultSummary(result.value), node('p',
        `${[result.kind, result.named_type, result.variant].filter(Boolean).join(' · ')}`, 'muted'));
      const reason = { enabled: 'Everyone selected', disabled: 'Nobody selected',
        percentage: `Bucket ${rollout.bucket} of 10000 · select below ${rollout.threshold}`,
        custom: rollout.action === 'enable' ? 'Select when any group matches' : 'Select when no group matches' };
      output.append(node('h3', 'Rollout'), node('p', reason[rollout.mode]));
      for (const [i, group] of (rollout.groups || []).entries()) {
        const groupBox = node('section', '', 'audit-state');
        groupBox.append(node('h4', `Group ${i + 1} · ${group.matched ? 'Matched' : 'Did not match'}`));
        for (const condition of group.conditions) {
          const rule = node('p', '', 'audit-condition');
          rule.append(node('code', condition.k), ` ${ops[condition.op][0]} ${condition.expected} · ${condition.matched ? 'Matched' : 'Did not match'}`);
          groupBox.append(rule);
        }
        output.append(groupBox);
      }
    } catch (error) { if (request === generation && dialog.open) showError(error.message); }
    finally { if (request === generation) run.disabled = false; }
  });
  actions.append(run);
}

function openConfiguration() {
  const path = `/environments/${environment}/config`;
  const pageHasDraft = isDirty();
  const { dialog, content, actions, close, showError } = toolDialog('Configuration',
    `Transfer types, flags and application assignments for ${environment}. The file excludes API Keys.`, $('configuration'));
  const download = button('Export JSON', '', async () => {
    download.disabled = true; showError('');
    try {
      const blob = await (await dashboardRequest(path)).blob();
      if (!dialog.open) return;
      const link = node('a'); link.href = URL.createObjectURL(blob);
      link.download = `partly-${environment}.json`; link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 1000);
    } catch (error) { if (dialog.open) showError(error.message); }
    finally { download.disabled = false; }
  });
  content.append(download);
  if (!canManage) return;
  const file = input('config', '', 'file'); file.accept = '.json,application/json';
  const changes = node('div', '', 'config-changes');
  const preview = button('Preview changes', '', previewFile);
  const apply = button('Apply changes', 'primary', applyFile);
  preview.disabled = true; apply.hidden = true;
  content.append(label('Import configuration file', file), node('p',
    'Listed items are merged into this environment. New applications start without API Keys.', 'small muted'), preview, changes);
  actions.append(apply);
  let token;
  let confirmations = [];
  function resetPreview() {
    changes.replaceChildren(); token = undefined; confirmations = []; apply.hidden = true; showError('');
    preview.disabled = !file.files.length;
  }
  file.onchange = resetPreview;
  track(dialog, () => [file.value, ...confirmations.map(control => control.value)]);
  async function previewFile() {
    const selected = file.files[0]; resetPreview(); preview.disabled = true;
    try {
      if (selected.size > 2 * 1024 * 1024) throw new Error('Split this file into imports smaller than 2 MiB.');
      const response = await dashboardRequest(`${path}/preview`, 'POST', selected);
      // Use the lexical number from the response when a JavaScript Number would round it.
      const plan = JSON.parse(await response.text(), (_key, value, context) => {
        if (typeof value !== 'number' || !Number.isInteger(value) || Number.isSafeInteger(value)) return value;
        if (!context?.source) throw new Error('Use a browser that supports exact JSON numbers to review this configuration.');
        return context.source;
      });
      if (selected !== file.files[0] || !dialog.open) return;
      for (const item of plan.changes) {
        const section = node('section', '', 'config-change');
        section.append(node('h3', `${item.action === 'create' ? 'Create' : 'Update'} ${item.kind} · ${item.name}`));
        const state = value => item.kind === 'app' && value ? { name: item.name, flags: value } : value;
        section.append(auditChange({ item_type: item.kind, action: item.action === 'create' ? 'created' : 'updated',
          details: { before: state(item.before), after: state(item.after) } }));
        if (item.kind === 'flag') {
          section.append(node('p', item.applications.length ? `Affected applications: ${item.applications.join(', ')}` : 'No applications use this flag.'));
          if (item.action === 'update') {
            const expected = `${environment}/${item.name}`; const control = input('confirmation');
            control.dataset.expected = expected; control.autocomplete = 'off'; control.spellcheck = false;
            const prompt = node('label'); prompt.append(node('span', 'Type the exact name to confirm'), node('code', expected, 'confirmation-target'), control);
            section.append(prompt); confirmations.push(control);
            control.oninput = () => { apply.disabled = confirmations.some(field => field.value !== field.dataset.expected); };
          }
        }
        changes.append(section);
      }
      if (!plan.changes.length) changes.append(node('p', 'No changes to apply.'));
      token = plan.token; apply.hidden = !plan.changes.length; apply.disabled = confirmations.length > 0;
    } catch (error) { if (selected === file.files[0] && dialog.open) showError(error.message); }
    finally { if (selected === file.files[0]) preview.disabled = false; }
  }
  async function applyFile() {
    if (pageHasDraft && !await confirmDiscard()) return;
    const body = new Blob(['{"config":', file.files[0], ',"token":', JSON.stringify(token),
      ',"confirmations":', JSON.stringify(confirmations.map(field => field.value)), '}']);
    // Keep the original file bytes intact, including 64-bit integer rule operands.
    for (const control of [close, file, preview, apply, ...confirmations]) control.disabled = true;
    try {
      await dashboardRequest(`${path}/import`, 'POST', body);
      sessionStorage.setItem('partly-imported', environment);
      window.removeEventListener('beforeunload', beforeUnload); location.reload();
    } catch (error) {
      close.disabled = false; file.disabled = false; resetPreview(); showError(error.message);
    }
  }
}
