# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

"""Generate README comparison graphics from a recorded run; no plotting dependencies."""

import argparse
import json
from html import escape
from pathlib import Path

NAMES = ("Partly", "Flipt", "GO Feature Flag")
BLUE, INK, MUTED, BORDER = "#285de0", "#17243b", "#526176", "#dbe2ec"


def text(x, y, value, size=16, color=INK, weight=400, anchor="start"):
    return (f'<text x="{x}" y="{y}" font-size="{size}" fill="{color}" '
            f'font-weight="{weight}" text-anchor="{anchor}">{escape(str(value))}</text>')


def box(x, y, width, height, fill, stroke="none"):
    return (f'<rect x="{x}" y="{y}" width="{width:.2f}" height="{height}" '
            f'fill="{fill}" stroke="{stroke}"/>')


def document(title, description, height, content):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="1040" height="{height}" viewBox="0 0 1040 {height}" '
            f'role="img" aria-labelledby="title description">\n'
            f'<title id="title">{escape(title)}</title>\n'
            f'<desc id="description">{escape(description)}</desc>\n'
            '<style>text{font-family:Inter,-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;'
            'font-variant-numeric:tabular-nums}</style>\n'
            + box(0, 0, 1040, height, "#fff") + '\n' + '\n'.join(content) + '\n</svg>\n')


def panel(x, title, hint, headline, values, format_value):
    content = [box(x, 74, 320, 280, "#fff", BORDER),
               text(x + 24, 105, title, 20, weight=600),
               text(x + 24, 129, hint, 14, MUTED),
               text(x + 24, 186, headline, 52, BLUE, 700)]
    for index, (name, value) in enumerate(zip(NAMES, values, strict=True)):
        y = 223 + index * 42
        color = BLUE if name == "Partly" else MUTED
        content += [text(x + 24, y, name, 15, color, 600 if name == "Partly" else 400),
                    text(x + 296, y, format_value(value), 15, color, 600, "end"),
                    box(x + 24, y + 9, 272, 6, "#f0f3f8"),
                    box(x + 24, y + 9, 272 * value / max(values), 6,
                        BLUE if name == "Partly" else "#a6b2c4")]
    return content


def render(report, output, sdk_output):
    rows = {row["product"]: row for row in report["fixtures"] if row["flags"] == 100}
    memory = [rows[name]["idle_rss_mib"] for name in NAMES]
    reads = [next(case["throughput_rps"] for case in rows[name]["load"]
                  if case["response"] == 200 and case["concurrency"] == 96) for name in NAMES]
    sdk = [report["local_sdk"][name]["median_us"] for name in NAMES]
    date = report["utc"][:10]
    content = [text(24, 42, "Measured performance", 26, weight=650),
               text(1016, 42, f"Source build · {date}", 15, MUTED, anchor="end")]
    content += panel(24, "Idle server memory", "100 flags · lower is better",
                     f"{memory[0]:.1f} MiB", memory, lambda v: f"{v:.1f}")
    content += panel(360, "Local Python evaluation", "µs per call · lower is better",
                     f"{sdk[0]:.2f} µs", sdk, lambda v: f"{v:.2f}")
    content += panel(696, "Full policy reads", "96 readers · higher is better",
                     f"{reads[0] / 1000:.1f}k/s", reads, lambda v: f"{v:,.0f}")
    content += [text(24, 385, "HTTP: 100 Boolean flags, loopback. Python: 10 flags, server stopped.", 15, MUTED),
                text(24, 409, "Python APIs: native Partly / Flipt; GO Feature Flag uses OpenFeature. Same host for all tools.", 14, MUTED)]
    overview = document("Partly, Flipt and GO Feature Flag: measured performance",
                        f"Partly: {memory[0]:.2f} MiB idle RSS, {sdk[0]:.3f} microseconds per local Python "
                        f"lookup, {reads[0]:,.0f} full policy reads per second at 96 readers. "
                        "Bars start at zero; smaller memory and evaluation time are better. "
                        "See docs/benchmarks.md for all workloads, methods and limitations.", 432, content)

    content = [text(24, 42, "Local Python evaluation", 26, weight=650),
               text(24, 71, "Server stopped · microseconds per lookup · lower is better", 17, MUTED)]
    labels = ("Partly · native SDK", "Flipt · native SDK", "GO Feature Flag · OpenFeature provider")
    for index, (label, value) in enumerate(zip(labels, sdk, strict=True)):
        y = 130 + index * 80
        color = BLUE if index == 0 else INK
        content += [text(24, y, label, 20, color, 600 if index == 0 else 400),
                    text(1016, y, f"{value:.2f} µs", 25, color, 600, "end"),
                    box(24, y + 18, 992, 10, "#f0f3f8"),
                    box(24, y + 18, 992 * value / max(sdk), 10, BLUE if index == 0 else "#a6b2c4")]
    content += [text(24, 350, "Median of five 10,000-call batch averages, including binding and provider overhead.", 16, MUTED),
                text(24, 376, f"Linear scale from zero. Boolean flags, one caller, same host. Measured {date}.", 15, MUTED)]
    detail = document("Local Python evaluation with the server offline",
                      "; ".join(f"{name}: {value:.3f} microseconds" for name, value in zip(NAMES, sdk, strict=True)),
                      400, content)
    output.write_text(overview)
    sdk_output.write_text(detail)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("sdk_output", type=Path)
    args = parser.parse_args()
    render(json.loads(args.report.read_text()), args.output, args.sdk_output)
