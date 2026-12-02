// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

import { OpenFeature } from '@openfeature/server-sdk';
import { Client } from '../../sdk/node';
import { PartlyProvider } from '../../sdk/node/openfeature';

async function example(client: Client): Promise<boolean> {
  await client.init();
  await OpenFeature.setProviderAndWait(new PartlyProvider(client));
  const flags = OpenFeature.getClient();
  try {
    const result = await flags.getBooleanDetails('checkout', false, { targetingKey: 'user-1' });
    return result.value;
  } finally {
    await OpenFeature.close();
    await client.close();
  }
}
void example;

async function typedProvider(provider: PartlyProvider): Promise<void> {
  const context = { targetingKey: 'user-1' };
  const text: string = (await provider.resolveStringEvaluation('title', 'fallback', context)).value;
  const number: number = (await provider.resolveNumberEvaluation('count', 0, context)).value;
  const settings: { layout: string } = (await provider.resolveObjectEvaluation('settings', { layout: 'compact' }, context)).value;
  const withoutContext: string = (await provider.resolveStringEvaluation('title', 'fallback')).value;
  void [text, number, settings, withoutContext];
  // @ts-expect-error String resolution requires a string default.
  await provider.resolveStringEvaluation('title', 0);
  // @ts-expect-error Numeric resolution requires a numeric default.
  await provider.resolveNumberEvaluation('count', 'fallback');
  // @ts-expect-error Object defaults must be JSON values.
  await provider.resolveObjectEvaluation('settings', { callback: () => {} });
}
void typedProvider;
