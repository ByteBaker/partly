# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

import asyncio
import copy
import json
import logging
import shutil
import ssl
import threading
import traceback
from pathlib import Path

import certifi
import httpx
import pytest

from partly import (
    Client,
    ClientClosedError,
    Decision,
    FlagNotFoundError,
    InvalidContextError,
    InvalidPolicyError,
    PolicyNotReadyError,
    RefreshError,
    ResultTypeError,
)

POLICY = {"schema_version": 1, "application_id": "app_test", "project": "default", "environment": "development", "revision": 1,
          "flags": {"checkout": {"mode": "percentage", "percentage": 100}}}


def mocked(handler, interval=60, timeout=1):
    client = Client.builder().url("http://partly.test").environment("development").application_id("app_test").secret_key("test-key").poll_interval(interval).timeout(timeout).build()
    client._http = httpx.AsyncClient(transport=httpx.MockTransport(handler))
    return client


async def test_boolean_details_keep_native_decisions_without_json_conversion(monkeypatch):
    from openfeature.evaluation_context import EvaluationContext

    from partly.openfeature import PartlyProvider

    policy = copy.deepcopy(POLICY)
    policy["schema_version"] = 2
    policy["flags"] = {"on": {"mode": "enabled"}, "off": {"mode": "disabled"},
                       "text": {"mode": "typed", "result_type": "string", "selected": "yes", "other": "no", "rollout": {"mode": "enabled"}}}
    client = mocked(lambda _: httpx.Response(200, headers={"etag": '"one"'}, json=policy))
    try:
        await client.init()
        provider = PartlyProvider(client)
        provider.initialize(EvaluationContext())

        def no_json_conversion(*args, **kwargs):
            raise AssertionError("Boolean evaluation must keep the direct native path")

        with monkeypatch.context() as patch:
            patch.setattr("partly.client.json.loads", no_json_conversion)
            for flag, value, variant in [("on", True, "enabled"), ("off", False, "disabled")]:
                result = client.resolve(flag, "boolean")
                assert result == {"value": value, "kind": "boolean", "variant": variant}
                detail = provider.resolve_boolean_details(flag, not value)
                assert detail.value is value and detail.variant == variant
                assert detail.flag_metadata == {}
            with pytest.raises(ResultTypeError):
                client.resolve("text", "boolean")
            with pytest.raises(FlagNotFoundError):
                client.resolve("missing", "boolean")
        assert set(client._usage_pending) == {"on", "off", "text"}
    finally:
        await client.aclose()


async def test_invalid_refresh_keeps_policy_and_etag():
    state = {"bad": False}
    tags = []
    async def handler(request):
        tags.append(request.headers.get("if-none-match"))
        if state["bad"]:
            return httpx.Response(200, headers={"etag": '"bad"'}, json={"schema_version": 999})
        return httpx.Response(200, headers={"etag": '"good"'}, json=POLICY)
    client = mocked(handler)
    try:
        await client.init()
        state["bad"] = True
        for _ in range(2):
            with pytest.raises(InvalidPolicyError):
                await client.refresh()
            assert client.evaluate("checkout", context={"id": "u"}) is Decision.ENABLED
        assert tags == [None, '"good"', '"good"']
        assert client._etag == '"good"'
        assert isinstance(client.last_refresh_error, InvalidPolicyError)
    finally:
        await client.aclose()


async def test_invalid_policy_values_are_redacted_from_errors_and_polling_logs(caplog, monkeypatch):
    rejected = copy.deepcopy(POLICY)
    rejected["flags"]["checkout"] = {"mode": "private-response-value"}
    bad = False
    tags = []
    logged = asyncio.Event()
    warning = logging.getLogger("partly").warning

    def capture_warning(*args):
        warning(*args)
        logged.set()

    monkeypatch.setattr("partly.client.logger.warning", capture_warning)

    def handler(request):
        tags.append(request.headers.get("if-none-match"))
        return httpx.Response(200, headers={"etag": '"bad"' if bad else '"good"'}, json=rejected if bad else POLICY)

    client = mocked(handler, interval=0.01)
    try:
        await client.init()
        snapshot = client._snapshot
        bad = True
        with pytest.raises(InvalidPolicyError) as caught:
            await client.refresh()
        assert "private-response-value" not in str(caught.value)
        await asyncio.wait_for(logged.wait(), 1)
        assert "private-response-value" not in caplog.text
        assert isinstance(client.last_refresh_error, InvalidPolicyError)
        assert client._snapshot is snapshot and client._etag == '"good"'
        assert tags[0] is None and all(tag == '"good"' for tag in tags[1:])
        assert client.evaluate("checkout", context={"id": "u"}) is Decision.ENABLED
    finally:
        await client.aclose()


@pytest.mark.parametrize("case", ["empty", "missing_etag", "unsupported_schema", "percentage", "wrong_type", "extra_field", "too_large"])
async def test_bad_initial_policy_is_an_error(case):
    policy = copy.deepcopy(POLICY)
    headers = {"etag": '"one"'}
    if case == "unsupported_schema": policy["schema_version"] = 3
    if case == "percentage": policy["flags"]["checkout"]["percentage"] = 101
    if case == "wrong_type": policy["flags"]["checkout"]["percentage"] = "100"
    if case == "extra_field": policy["flags"]["checkout"]["traits"] = {}
    if case == "missing_etag": headers = {}
    def handler(request):
        if case == "empty": return httpx.Response(200, headers=headers, content=b"")
        if case == "too_large": return httpx.Response(200, headers=headers, content=b"x" * (1024 * 1024 + 1))
        return httpx.Response(200, headers=headers, json=policy)
    client = mocked(handler)
    try:
        with pytest.raises(InvalidPolicyError): await client.init()
        with pytest.raises(PolicyNotReadyError): client.evaluate("checkout", context={"id": "u"})
        assert client._poll_task is None
    finally:
        await client.aclose()


async def test_304_skips_parsing_and_initial_304_fails(monkeypatch):
    calls = 0
    def handler(request):
        nonlocal calls
        calls += 1
        return httpx.Response(200, headers={"etag": '"one"'}, json=POLICY) if calls == 1 else httpx.Response(304)
    client = mocked(handler)
    try:
        await client.init()
        snapshot = client._snapshot
        def forbidden_parse(body): raise AssertionError("304 must not parse a policy")
        monkeypatch.setattr("partly.client.Snapshot", forbidden_parse)
        assert await client.refresh() is False
        assert client._snapshot is snapshot
    finally:
        await client.aclose()
    cold = mocked(lambda r: httpx.Response(304))
    try:
        with pytest.raises(InvalidPolicyError): await cold.init()
    finally:
        await cold.aclose()


async def test_mismatched_304_keeps_policy_and_etag():
    tags = []
    def handler(request):
        tags.append(request.headers.get("if-none-match"))
        if len(tags) == 1:
            return httpx.Response(200, headers={"etag": '"good"'}, json=POLICY)
        return httpx.Response(304, headers={"etag": '"different"'})
    client = mocked(handler)
    try:
        await client.init()
        snapshot = client._snapshot
        with pytest.raises(InvalidPolicyError) as caught:
            await client.refresh()
        assert tags == [None, '"good"']
        assert client._snapshot is snapshot and client._etag == '"good"'
        assert client.last_refresh_error is caught.value
        assert client.evaluate("checkout", context={"id": "u"}) is Decision.ENABLED
    finally:
        await client.aclose()


async def test_init_refresh_are_async_and_repeated_init_starts_one_poller():
    entered = asyncio.Event()
    release = asyncio.Event()
    calls = 0
    async def handler(request):
        nonlocal calls
        calls += 1
        entered.set()
        await release.wait()
        return httpx.Response(200, headers={"etag": '"one"'}, json=POLICY)
    client = mocked(handler)
    try:
        task = asyncio.create_task(client.init())
        await asyncio.wait_for(entered.wait(), 1)
        ticks = 0
        for _ in range(5):
            await asyncio.sleep(0.005)
            ticks += 1
        assert ticks == 5 and not task.done()
        release.set()
        await task
        poller = client._poll_task
        await asyncio.gather(client.init(), client.init())
        assert client._poll_task is poller and calls == 1
        entered.clear(); release.clear()
        refresh = asyncio.create_task(client.refresh())
        await asyncio.wait_for(entered.wait(), 1)
        assert client.evaluate("checkout", context={"id": "u"}) is Decision.ENABLED
        await asyncio.sleep(0.01)
        assert not refresh.done()
        release.set()
        assert await refresh
    finally:
        release.set()
        await client.aclose()
    assert poller.done()
    with pytest.raises(ClientClosedError): await client.init()
    with pytest.raises(ClientClosedError): await client.refresh()
    await client.aclose()


async def test_close_during_init_does_not_leave_a_poller():
    entered = asyncio.Event()
    release = asyncio.Event()
    async def handler(request):
        entered.set()
        await release.wait()
        return httpx.Response(200, headers={"etag": '"one"'}, json=POLICY)
    client = mocked(handler)
    task = asyncio.create_task(client.init())
    await entered.wait()
    close = asyncio.create_task(client.aclose())
    await asyncio.sleep(0)
    release.set()
    with pytest.raises(ClientClosedError): await task
    await close
    assert client._poll_task is None and client._http.is_closed
    assert client._snapshot is None and client._etag is None


@pytest.mark.parametrize("status", [200, 304])
async def test_close_during_refresh_keeps_last_accepted_policy(status):
    entered = asyncio.Event()
    release = asyncio.Event()
    calls = 0

    async def handler(request):
        nonlocal calls
        calls += 1
        if calls == 1:
            return httpx.Response(200, headers={"etag": '"good"'}, json=POLICY)
        entered.set()
        await release.wait()
        return httpx.Response(status, headers={"etag": '"good"'}, json={**POLICY, "flags": {}})

    client = mocked(handler)
    await client.init()
    snapshot = client._snapshot
    refresh = asyncio.create_task(client.refresh())
    await entered.wait()
    close = asyncio.create_task(client.aclose())
    await asyncio.sleep(0)
    release.set()
    try:
        with pytest.raises(ClientClosedError):
            await refresh
    finally:
        await close
    assert client._snapshot is snapshot and client._etag == '"good"'


async def test_policy_validation_does_not_block_the_event_loop(monkeypatch):
    from partly._native import Snapshot

    entered = asyncio.Event()
    release = threading.Event()
    loop = asyncio.get_running_loop()

    def delayed_parse(body):
        loop.call_soon_threadsafe(entered.set)
        release.wait(timeout=2)
        return Snapshot(body)

    monkeypatch.setattr("partly.client.Snapshot", delayed_parse)
    client = mocked(lambda request: httpx.Response(200, headers={"etag": '"good"'}, json=POLICY))
    init = asyncio.create_task(client.init())
    try:
        await asyncio.wait_for(entered.wait(), timeout=1)
        assert not init.done()
        close = asyncio.create_task(client.aclose())
        await asyncio.sleep(0)
        release.set()
        with pytest.raises(ClientClosedError):
            await init
        await close
        assert client._snapshot is None and client._etag is None
    finally:
        release.set()
        await asyncio.gather(init, return_exceptions=True)
        await client.aclose()


async def test_canceled_policy_validation_cannot_replace_snapshot(monkeypatch):
    from partly._native import Snapshot

    entered = asyncio.Event()
    release = threading.Event()
    loop = asyncio.get_running_loop()
    finished = asyncio.Event()
    client = mocked(lambda request: httpx.Response(200, headers={"etag": '"good"'}, json=POLICY))
    await client.init()
    snapshot = client._snapshot

    def delayed_parse(body):
        loop.call_soon_threadsafe(entered.set)
        release.wait(timeout=2)
        result = Snapshot(body)
        loop.call_soon_threadsafe(finished.set)
        return result

    monkeypatch.setattr("partly.client.Snapshot", delayed_parse)
    refresh = asyncio.create_task(client.refresh())
    try:
        await asyncio.wait_for(entered.wait(), timeout=1)
        refresh.cancel()
        with pytest.raises(asyncio.CancelledError):
            await refresh
        release.set()
        await asyncio.wait_for(finished.wait(), timeout=1)
        assert client._snapshot is snapshot and client._etag == '"good"'
    finally:
        release.set()
        await asyncio.gather(refresh, return_exceptions=True)
        await client.aclose()


@pytest.mark.parametrize("etag", [b'"bad\x00tag"', b'"bad\ntag"', b'"bad"tag"', b'"bad tag"', b'"\xe9"'])
async def test_invalid_etag_never_replaces_accepted_tag(etag):
    state = {"bad": False}
    def handler(request):
        tag = etag if state["bad"] else b'"good"'
        return httpx.Response(200, headers={b"etag": tag}, json=POLICY)
    client = mocked(handler)
    try:
        await client.init()
        snapshot = client._snapshot
        state["bad"] = True
        with pytest.raises(InvalidPolicyError):
            await client.refresh()
        assert client._snapshot is snapshot and client._etag == '"good"'
    finally:
        await client.aclose()


async def test_timeout_cancellation_retry_and_scope_validation():
    state = {"slow": True, "scope": False}
    async def handler(request):
        if state["slow"]: await asyncio.sleep(1)
        policy = {**POLICY, "environment": "production"} if state["scope"] else POLICY
        return httpx.Response(200, headers={"etag": '"one"'}, json=policy)
    client = mocked(handler, timeout=0.05)
    try:
        with pytest.raises(RefreshError): await client.init()
        assert client._snapshot is None
        task = asyncio.create_task(client.init())
        await asyncio.sleep(0.005)
        task.cancel()
        with pytest.raises(asyncio.CancelledError): await task
        state["slow"] = False
        await client.init()
        state["scope"] = True
        with pytest.raises(InvalidPolicyError): await client.refresh()
        assert client._snapshot.environment == "development"
        assert client.evaluate("checkout", context={"id": "u"}) is Decision.ENABLED
    finally:
        await client.aclose()


async def test_streaming_body_timeout_closes_response_and_keeps_policy():
    class SlowStream(httpx.AsyncByteStream):
        started = False
        closed = False

        async def __aiter__(self):
            self.started = True
            body = json.dumps({**POLICY, "flags": {}}).encode()
            yield body[:16]
            for offset in range(16, len(body), 16):
                await asyncio.sleep(0.02)
                yield body[offset:offset + 16]

        async def aclose(self):
            self.closed = True

    stream = SlowStream()
    calls = 0
    def handler(request):
        nonlocal calls
        calls += 1
        if calls == 1:
            return httpx.Response(200, headers={"etag": '"good"'}, json=POLICY)
        return httpx.Response(200, headers={"etag": '"slow"'}, stream=stream)
    client = mocked(handler, timeout=0.05)
    try:
        await client.init()
        snapshot = client._snapshot
        with pytest.raises(RefreshError) as caught:
            await client.refresh()
        assert stream.started and stream.closed
        assert client._snapshot is snapshot and client._etag == '"good"'
        assert client.last_refresh_error is caught.value
        assert client.evaluate("checkout", context={"id": "u"}) is Decision.ENABLED
    finally:
        await client.aclose()


@pytest.mark.parametrize("encoding", ["gzip", "deflate", "br", "identity, gzip"])
async def test_compressed_policy_is_rejected_before_reading_and_preserves_cache(encoding):
    class UnreadStream(httpx.AsyncByteStream):
        closed = False

        async def __aiter__(self):
            raise AssertionError("Compressed bytes must never reach the decoder")
            yield b""  # Make this an async iterator without supplying response data.

        async def aclose(self):
            self.closed = True

    stream = UnreadStream()
    bad = False

    def handler(request):
        assert request.headers["accept-encoding"] == "identity"
        if bad:
            return httpx.Response(200, headers={"etag": '"bad"', "content-encoding": encoding}, stream=stream)
        return httpx.Response(200, headers={"etag": '"good"'}, json=POLICY)

    client = mocked(handler)
    try:
        await client.init()
        snapshot = client._snapshot
        bad = True
        with pytest.raises(InvalidPolicyError, match="Compressed policy"):
            await client.refresh()
        assert stream.closed
        assert client._snapshot is snapshot and client._etag == '"good"'
        assert client.evaluate("checkout", context={"id": "u"}) is Decision.ENABLED
    finally:
        await client.aclose()


async def test_optional_context_is_empty_without_accepting_other_non_dictionaries():
    policy = {**POLICY, "flags": {**POLICY["flags"], "on": {"mode": "enabled"}, "off": {"mode": "disabled"}}}
    client = mocked(lambda r: httpx.Response(200, headers={"etag": '"one"'}, json=policy))
    try:
        await client.init()
        for flag, decision in [("on", Decision.ENABLED), ("off", Decision.DISABLED)]:
            assert client.evaluate(flag) is decision
            assert client.evaluate(flag, context=None) is decision
        with pytest.raises(InvalidContextError):
            client.evaluate("checkout")
        for context in ([], "", False, 0):
            with pytest.raises(InvalidContextError):
                client.evaluate("on", context=context)
        with pytest.raises(FlagNotFoundError):
            client.evaluate("absent")
    finally:
        await client.aclose()


async def test_explicit_decisions_context_and_native_hash():
    policy = copy.deepcopy(POLICY)
    policy["flags"]["checkout"]["percentage"] = 94
    client = mocked(lambda r: httpx.Response(200, headers={"etag": '"one"'}, json=policy))
    try:
        await client.init()
        # Fixed Rust bucket for this pair is 9426, outside 94% and inside 95%.
        assert client.evaluate("checkout", context={"id": "user-42"}) is Decision.DISABLED
        policy["flags"]["checkout"]["percentage"] = 95
        await client.refresh()
        assert client.evaluate("checkout", context={"id": "user-42"}) is Decision.ENABLED
        for user in (None, 42, "", " ", "x" * 257):
            with pytest.raises(InvalidContextError): client.evaluate("checkout", context={"id": user})
        with pytest.raises(FlagNotFoundError): client.evaluate("absent", context={"id": "u"})
        with pytest.raises(TypeError): bool(Decision.DISABLED)
    finally:
        await client.aclose()


def test_builder_validation_and_no_network(monkeypatch):
    def forbidden(*args, **kwargs): raise AssertionError("build must not create HTTP resources")
    monkeypatch.setattr(httpx, "AsyncClient", forbidden)
    monkeypatch.setattr(ssl, "create_default_context", forbidden)
    builder = Client.builder().url("http://localhost:8080").environment("development").application_id("app_test").secret_key("test")
    assert builder.build()._http is None
    assert builder.ca_bundle(Path("missing-ca.pem")).build()._ca_bundle == "missing-ca.pem"
    for value in (0, -1, float("inf"), float("nan"), True, 10**1000):
        with pytest.raises(ValueError): builder.poll_interval(value).build()
    for url in (None, 42, "", "ftp://localhost", "http://u:p@localhost", "http://@localhost",
                "http://localhost/path", "http://localhost:99999", "http://localhost?", "http://localhost#",
                "http://localhost\n"):
        with pytest.raises(ValueError): Client.builder().url(url).environment("development").application_id("app_test").secret_key("test").build()
    for key in ("test\x00key", "test\x7fkey", "test\nkey", "test key"):
        with pytest.raises(ValueError): Client.builder().url("http://localhost").environment("development").application_id("app_test").secret_key(key).build()
    for path in (42, False, b"ca.pem", "", "bad\0path"):
        with pytest.raises(ValueError): Client.builder().url("https://localhost").environment("development").application_id("app_test").secret_key("test").ca_bundle(path).build()


@pytest.mark.parametrize("url", [
    "http://user:private-url-marker@example.com",
    "http://user:private-url-marker＠example.com",
    "http://[private-url-marker]",
    "http://example.com:private-url-marker",
])
def test_builder_url_errors_do_not_expose_supplied_values(url):
    with pytest.raises(ValueError, match="Supply a control-plane URL") as caught:
        Client.builder().url(url).environment("development").application_id("app_test").secret_key("test").build()
    assert "private-url-marker" not in "".join(traceback.format_exception(caught.value))


@pytest.mark.parametrize("initial", ["missing", "invalid"])
async def test_ca_bundle_failure_is_safe_and_retryable(tmp_path, monkeypatch, initial):
    bundle = tmp_path / "private-key.pem"
    if initial == "invalid":
        await asyncio.to_thread(bundle.write_text, "not a certificate")
    original_client = httpx.AsyncClient
    created = []

    def create_client(**options):
        assert isinstance(options["verify"], ssl.SSLContext)
        assert options["verify"].check_hostname
        assert options["verify"].verify_mode == ssl.CERT_REQUIRED
        assert options["trust_env"] is False and options["follow_redirects"] is False
        client = original_client(**options, transport=httpx.MockTransport(
            lambda request: httpx.Response(200, headers={"etag": '"good"'}, json=POLICY)
        ))
        created.append(client)
        return client

    monkeypatch.setattr(httpx, "AsyncClient", create_client)
    client = Client.builder().url("https://partly.test").environment("development").application_id("app_test").secret_key("private-key").ca_bundle(bundle).build()
    try:
        with pytest.raises(RefreshError, match="CA bundle") as caught:
            await client.init()
        assert "private-key" not in str(caught.value)
        assert client.last_refresh_error is caught.value
        assert not created and client._http is None and client._snapshot is None and client._poll_task is None
        await asyncio.to_thread(shutil.copyfile, certifi.where(), bundle)
        await client.init()
        assert client.last_refresh_error is None
        assert client.evaluate("checkout", context={"id": "u"}) is Decision.ENABLED
    finally:
        await client.aclose()
    assert len(created) == 1 and created[0].is_closed


@pytest.mark.parametrize("finish", ["close", "cancel", "success"])
async def test_tls_context_loading_is_async_and_cannot_create_client_after_close(monkeypatch, finish):
    entered = asyncio.Event()
    release = threading.Event()
    loop = asyncio.get_running_loop()
    main_thread = threading.get_ident()
    create_context = ssl.create_default_context
    original_client = httpx.AsyncClient
    created = []

    def load_context(*, cafile):
        assert threading.get_ident() != main_thread
        assert cafile == certifi.where()
        loop.call_soon_threadsafe(entered.set)
        release.wait(timeout=2)
        return create_context(cafile=cafile)

    def create_client(**options):
        assert threading.get_ident() == main_thread
        assert options["verify"].verify_mode == ssl.CERT_REQUIRED and options["verify"].check_hostname
        client = original_client(**options, transport=httpx.MockTransport(
            lambda request: httpx.Response(200, headers={"etag": '"good"'}, json=POLICY)
        ))
        created.append(client)
        return client

    monkeypatch.setattr(ssl, "create_default_context", load_context)
    monkeypatch.setattr(httpx, "AsyncClient", create_client)
    client = Client.builder().url("https://partly.test").environment("development").application_id("app_test").secret_key("test-key").build()
    init = asyncio.create_task(client.init())
    try:
        await asyncio.wait_for(entered.wait(), 1)
        assert not init.done() and not created
        if finish == "cancel":
            init.cancel()
            with pytest.raises(asyncio.CancelledError):
                await init
            await client.aclose()
        elif finish == "close":
            close = asyncio.create_task(client.aclose())
            await asyncio.sleep(0)
            release.set()
            with pytest.raises(ClientClosedError):
                await init
            await close
        else:
            release.set()
            await init
            assert client.evaluate("checkout", context={"id": "u"}) is Decision.ENABLED
    finally:
        release.set()
        await asyncio.gather(init, return_exceptions=True)
        await client.aclose()
    assert len(created) == (1 if finish == "success" else 0)
    assert all(client.is_closed for client in created)


async def test_response_cleanup_failure_does_not_commit_snapshot():
    class BrokenStream(httpx.AsyncByteStream):
        async def __aiter__(self):
            yield json.dumps({**POLICY, "flags": {}}).encode()

        async def aclose(self):
            raise httpx.ReadError("Connection failed during response cleanup")

    state = {"broken": False}
    def handler(request):
        if state["broken"]:
            return httpx.Response(200, headers={"etag": '"broken"'}, stream=BrokenStream())
        return httpx.Response(200, headers={"etag": '"good"'}, json=POLICY)
    client = mocked(handler)
    try:
        await client.init()
        state["broken"] = True
        with pytest.raises(RefreshError): await client.refresh()
        assert client._etag == '"good"'
        assert client.evaluate("checkout", context={"id": "u"}) is Decision.ENABLED
    finally:
        await client.aclose()


@pytest.mark.parametrize("field", ["environment", "application_id"])
@pytest.mark.parametrize("value", [None, "", "wrong scope", "app\n", "A", "x" * 65])
def test_scope_is_required_and_validated_before_network(field, value):
    builder = Client.builder().url("http://localhost").secret_key("key").environment("development").application_id("app_test")
    getattr(builder, field)(value)
    with pytest.raises(ValueError):
        builder.build()


async def test_revocation_clears_policy_stops_poller_and_rejects_queued_refreshes():
    from partly import KeyRevokedError

    requests = 0
    revoked = False

    async def handler(request):
        nonlocal requests
        requests += 1
        assert request.headers["x-partly-environment"] == "development"
        assert request.headers["x-partly-application"] == "app_test"
        if revoked:
            return httpx.Response(401, headers={"X-Partly-Error": "key_revoked"})
        return httpx.Response(200, headers={"ETag": '"one"'}, json=POLICY)

    client = mocked(handler, interval=0.01)
    try:
        await client.init()
        revoked = True
        results = await asyncio.gather(client.refresh(), client.refresh(), return_exceptions=True)
        assert all(isinstance(error, KeyRevokedError) for error in results)
        assert client._snapshot is None and client._etag is None
        assert isinstance(client.last_refresh_error, KeyRevokedError)
        count = requests
        await asyncio.sleep(0.04)
        assert requests == count
        assert client._poll_task.done()
        with pytest.raises(KeyRevokedError):
            await client.init()
        with pytest.raises(KeyRevokedError):
            client.evaluate("checkout", context={"id": "u"})
        assert requests == count
    finally:
        await client.aclose()


async def test_persistent_cache_limits_offline_init_and_retains_diagnostics(tmp_path):
    from partly import AuthenticationError, KeyRevokedError

    directory = tmp_path / "cache"
    builder = (Client.builder().url("http://partly.test").environment("development").application_id("app_test")
               .secret_key("test-key").cache_dir(directory).poll_interval(0.01))
    status = 200
    revoked = False
    requests = []
    received = asyncio.Event()

    def client():
        def handler(request):
            received.set()
            requests.append(request.headers.get("if-none-match"))
            code = 304 if status == 200 and requests[-1] else status
            return httpx.Response(code, headers={"etag": '"one"', "retry-after": "120",
                                                  "x-partly-error": "key_revoked" if revoked else ""}, json=POLICY)
        instance = builder.build()
        instance._http = httpx.AsyncClient(transport=httpx.MockTransport(handler))
        return instance

    writer, contender = client(), client()
    assert not directory.exists()
    incompatible = client()
    try:
        await incompatible._cache_op("save", '"future"', b'{"schema_version":999}')
        status = 503
        with pytest.raises(RefreshError) as outage:
            await incompatible.init()
        assert incompatible.last_refresh_error is outage.value
        assert incompatible.last_cache_error == "invalid cache"
        with pytest.raises(PolicyNotReadyError):
            incompatible.has_flag("checkout")
    finally:
        await incompatible.aclose()
    try:
        status = 403
        with pytest.raises(AuthenticationError):
            await writer.init()
        status = 200
        await contender.init()
        assert contender.last_cache_error and contender.has_flag("checkout")
        await writer.aclose()
        await contender.refresh()
        assert contender.last_cache_error is None
        assert not await contender.refresh() and requests[-1] == '"one"'
    finally:
        await writer.aclose()
        await contender.aclose()
    cold = client()
    try:
        status = 403
        with pytest.raises(AuthenticationError):
            await cold.init()
        with pytest.raises(PolicyNotReadyError):
            cold.has_flag("checkout")
        requests.clear()
        status = 503
        await cold.init()
        assert cold.last_confirmed_at is not None and isinstance(cold.last_refresh_error, RefreshError)
        assert cold.has_flag("checkout")
        await asyncio.sleep(0.06)
        assert requests == [None]
        status = 304
        assert not await cold.refresh()
        assert requests[-1] == '"one"' and cold.last_refresh_error is None and cold.last_cache_error is None
        received.clear()
        await asyncio.wait_for(received.wait(), 1)
        status = 429
        with pytest.raises(RefreshError):
            await cold.refresh()
        count = len(requests)
        await asyncio.sleep(0.06)
        assert len(requests) == count
        status, revoked = 401, True
        with pytest.raises(KeyRevokedError):
            await cold.refresh()
    finally:
        await cold.aclose()
    restarted = client()
    try:
        status, revoked = 403, False
        requests.clear()
        with pytest.raises(KeyRevokedError):
            await restarted.init()
        assert restarted.last_confirmed_at is None and not requests
    finally:
        await restarted.aclose()
