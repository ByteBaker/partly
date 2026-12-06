# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

"""Time public Python client calls after the initialized flag server has exited."""

import asyncio
import json
import statistics
import sys
import time
from datetime import timedelta


async def measure():
    settings = json.loads(sys.stdin.readline())
    name, origin, token = (settings[k] for k in ("name", "origin", "token"))
    context = {"id": "benchmark-entity"}
    if name == "Partly":
        from partly import Client, Decision

        client = Client.builder().url(origin).environment("development").application_id(
            settings["application"]).secret_key(token).poll_interval(3600).build()
        await client.init()

        def read(key, _default):
            return client.evaluate(key, context=context) is Decision.ENABLED
    elif name == "Flipt":
        from flipt_client import FliptClient
        from flipt_client.models import ClientOptions, ClientTokenAuthentication

        client = FliptClient(ClientOptions(url=origin, environment="default", namespace="default",
                             update_interval=timedelta(hours=1), authentication=ClientTokenAuthentication(client_token=token)))

        attributes = {}

        def read(key, _default):
            return client.evaluate_boolean(key, context["id"], attributes).enabled
    else:
        from gofeatureflag_python_provider.options import (
            EvaluationType,
            GoFeatureFlagOptions,
        )
        from gofeatureflag_python_provider.provider import GoFeatureFlagProvider
        from openfeature import api
        from openfeature.evaluation_context import EvaluationContext

        provider = GoFeatureFlagProvider(options=GoFeatureFlagOptions(
            endpoint=origin, api_key=token, evaluation_type=EvaluationType.INPROCESS,
            flag_config_poll_interval_seconds=3600, wasm_pool_size=1, disable_data_collection=True,
        ))
        api.set_provider_and_wait(provider)
        client = api.get_client()
        entity = EvaluationContext(targeting_key=context["id"])

        def read(key, default):
            return client.get_boolean_value(key, default, entity)

    def batch(pairs):
        start = time.perf_counter_ns()
        for _ in range(pairs):
            if read("flag_0000", False) is not True or read("flag_0001", True) is not False:
                raise ValueError("Incorrect local Boolean outcome")
        return (time.perf_counter_ns() - start) / (pairs * 2 * 1000)

    try:
        batch(1)
        print("ready", flush=True)
        if sys.stdin.readline().strip() != "offline":
            raise RuntimeError("Benchmark server did not stop")
        batch(100)
        samples = [batch(5000) for _ in range(5)]
        print(json.dumps({"batches_us_per_call": samples, "median_us": statistics.median(samples)}))
    finally:
        if name == "Partly":
            await client.aclose()
        elif name == "Flipt":
            client.close()
        else:
            api.shutdown()


if __name__ == "__main__":
    asyncio.run(measure())
