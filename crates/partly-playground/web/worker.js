// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

import init, { simulate } from './partly_playground.js';

await init();
self.onmessage = ({ data }) => {
  self.postMessage(JSON.parse(simulate(data.policy, data.key, data.context)));
};
self.postMessage({ ready: true });
