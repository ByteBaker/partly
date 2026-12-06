# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

import json
import xml.etree.ElementTree as ET
from pathlib import Path

import pytest
from benchmark_compare import percentile, summarize
from benchmark_servers import flags, snapshot_values
from benchmarks.chart import render


def test_three_native_snapshot_shapes_describe_the_same_flags():
    expected = flags(2)
    partly = {"flag_0000": {"mode": "enabled"}, "flag_0001": {"mode": "disabled"}}
    flipt = [{"key": "flag_0000", "enabled": True}, {"key": "flag_0001"}]
    goff = {key: {"variations": {"on": True, "off": False}, "defaultRule": {"variation": "on" if on else "off"}}
            for key, on in expected.items()}
    for name, rows in [("Partly", partly), ("Flipt", flipt), ("GO Feature Flag", goff)]:
        assert snapshot_values(name, {"flags": rows}) == expected
    with pytest.raises(KeyError):
        snapshot_values("Partly", {"flags": {"flag_0000": {"mode": "percentage"}}})


def test_errors_are_counted_and_excluded_from_success_latency():
    assert percentile(range(1, 21), 0.95) == 19
    assert percentile([], 0.95) is None
    values = {"conditional": False, "workers": 2, "seconds": 1, "errors": 1,
              "error_kinds": {"timeout": 1}, "success_us": [100, 300, 500],
              "rss_bytes": 2**20, "server_cpu_seconds": 0.25, "driver_cpu_seconds": 0.5, "sampled_processes": 1}
    row = summarize([values, values])[0]
    assert (row["requests"], row["errors"], row["throughput_rps"]) == (8, {"timeout": 2}, 3)
    assert (row["p50_ms"], row["p95_ms"], row["server_cpu_ms_per_1000_attempts"]) == (0.3, 0.5, 62500)
    fail = {**values, "success_us": [], "errors": 4, "error_kinds": {"timeout": 4}}
    assert summarize([fail])[0]["p95_ms"] is None


def test_readme_graphics_use_the_declared_workload_and_reproduce_exactly(tmp_path):
    report = json.loads((Path(__file__).parents[1] / "docs/benchmark-results/2026-12-06-optimized.json").read_text())
    row = next(row for row in report["fixtures"] if row["product"] == "Partly" and row["flags"] == 100)
    case = next(case for case in row["load"] if case["response"] == 200 and case["concurrency"] == 96)
    case["throughput_rps"] = 123456
    outputs = (tmp_path / "overview.svg", tmp_path / "sdk.svg")
    render(report, *outputs)
    first = [path.read_bytes() for path in outputs]
    for path in outputs:
        svg = ET.parse(path).getroot()
        assert svg.attrib["role"] == "img"
        assert svg.find("{http://www.w3.org/2000/svg}title") is not None
        assert not svg.findall(".//{http://www.w3.org/2000/svg}script")
    labels = " ".join(ET.parse(outputs[0]).getroot().itertext())
    assert all(label in labels for label in ["123.5k/s", "123,456", "16.4 MiB", "0.54 µs", "96 readers"])
    assert "76.56 µs" in " ".join(ET.parse(outputs[1]).getroot().itertext())
    render(report, *outputs)
    assert [path.read_bytes() for path in outputs] == first
