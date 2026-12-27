#!/usr/bin/env python3
"""Summarize the nightly QA reports for Discord and the job summary.

Reads the artifacts of qa-nightly.yml from a folder, one subfolder per platform:

    qa-<os>/headless-<run>.json   headless runs (NERUVIK_QA_REPORT)
    qa-<os>/live.json             the live run (--qa-report)
    mutants/outcomes.json         cargo-mutants, on Sundays

Platforms named in QA_PLATFORMS without a folder count as failed. Those also named in
QA_NOT_STARTED (their job never got a runner) are listed as not tested instead, unless
there are no results from any platform.

A scenario gives the right result when it passes without a known issue, or fails with
one. One that gives the right result in some headless runs and not in others is
unstable. Prints Markdown for the job summary and writes the Discord message to the
file given as the second argument.

    python3 scripts/qa-summary.py artifacts discord.txt
"""
import json
import os
import sys
from pathlib import Path

DISCORD_LIMIT = 1900


def load(path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def right(report):
    return bool(report["passed"]) != bool(report.get("known_issue"))


def name(report):
    return report["file"].replace("\\", "/").removeprefix("qa/scenarios/").removesuffix(".json")


def problem(report):
    if report["passed"]:
        return "passes now: remove known_issue"
    failure = report.get("failure") or {}
    problems = failure.get("problems") or ["failed"]
    return f"step {failure.get('step', '?')}: {problems[0]}"


def platform(folder):
    """Results of one platform: (lines, counts) where counts are failed, unstable, ok."""
    lines, failed, unstable = [], 0, 0
    runs = [load(path) for path in sorted(folder.glob("headless-*.json"))]
    runs = [run for run in runs if run]
    if not runs:
        lines.append("headless: no report (build or test run failed)")
        failed += 1
    else:
        outcomes = {}
        for run in runs:
            for error in run.get("errors", []):
                lines.append(f"headless: {error}")
                failed += 1
            for report in run["scenarios"]:
                outcomes.setdefault(name(report), []).append(report)
        for scenario, reports in sorted(outcomes.items()):
            results = {right(report) for report in reports}
            if results == {False}:
                failed += 1
                lines.append(f"headless ✗ `{scenario}`: {problem(reports[0])}")
            elif len(results) > 1:
                unstable += 1
                bad = next(report for report in reports if not right(report))
                ok = sum(right(report) for report in reports)
                lines.append(f"headless ≈ `{scenario}` unstable ({ok}/{len(reports)}): {problem(bad)}")
    live = load(folder / "live.json")
    if live is None:
        lines.append("live: no report (build failed or the window did not start)")
        failed += 1
    else:
        for error in live.get("errors", []):
            lines.append(f"live: {error}")
            failed += 1
        for report in live["scenarios"]:
            if not right(report):
                failed += 1
                lines.append(f"live ✗ `{name(report)}`: {problem(report)}")
    total = len({name(r) for run in runs for r in run["scenarios"]})
    return lines, failed, unstable, total, len(runs), len(live["scenarios"]) if live else 0


def mutants(folder):
    outcomes = load(folder / "outcomes.json")
    if outcomes is None:
        return None
    counts = {}
    for outcome in outcomes.get("outcomes", []):
        summary = outcome.get("summary", "")
        counts[summary] = counts.get(summary, 0) + 1
    caught, missed = counts.get("CaughtMutant", 0), counts.get("MissedMutant", 0)
    timeout = counts.get("Timeout", 0)
    tested = caught + missed + timeout
    score = f"{100 * (caught + timeout) / tested:.0f}%" if tested else "n/a"
    return f"mutants: {caught + timeout}/{tested} caught ({score}), {missed} missed"


def main():
    root, discord_file = Path(sys.argv[1]), Path(sys.argv[2])
    run_url = os.environ.get("RUN_URL", "")
    commit = os.environ.get("COMMIT", "")[:7]
    sections, all_failed, all_unstable = [], 0, 0
    expected = os.environ.get("QA_PLATFORMS", "").split()
    not_started = os.environ.get("QA_NOT_STARTED", "").split()
    tested = any((root / f"qa-{name}").is_dir() for name in expected)
    skipped = []
    for missing in [name for name in expected if not (root / f"qa-{name}").is_dir()]:
        if tested and missing in not_started:
            skipped.append(missing)
            sections.append((f"⏭️ **{missing}**: not tested (the job never got a runner)", []))
            continue
        all_failed += 1
        sections.append((f"❌ **{missing}**: no results (the job did not run, was cancelled or failed early)", []))
    for folder in sorted(root.glob("qa-*")):
        lines, failed, unstable, total, runs, live = platform(folder)
        all_failed += failed
        all_unstable += unstable
        mark = "✅" if not failed and not unstable else ("⚠️" if not failed else "❌")
        header = f"{mark} **{folder.name[3:]}**: {total} scenarios × {runs} headless runs, {live} live"
        sections.append((header, lines))
    mutant_line = mutants(root / "mutants") if (root / "mutants").is_dir() else None
    if not sections:
        title = "❌ **Neruvik QA nightly**: no reports"
    elif all_failed:
        title = f"❌ **Neruvik QA nightly** `{commit}`: {all_failed} failed, {all_unstable} unstable"
    elif all_unstable:
        title = f"⚠️ **Neruvik QA nightly** `{commit}`: {all_unstable} unstable"
    else:
        title = f"✅ **Neruvik QA nightly** `{commit}`: all scenarios gave the expected result"
    if skipped:
        title += f" (not tested: {', '.join(skipped)})"

    markdown = [title, ""]
    for header, lines in sections:
        markdown.append(header)
        markdown.extend(f"- {line}" for line in lines)
        markdown.append("")
    if mutant_line:
        markdown.append(mutant_line)
    print("\n".join(markdown))

    message = [title]
    for header, lines in sections:
        message.append(header)
        message.extend(f"• {line}" for line in lines[:8])
        if len(lines) > 8:
            message.append(f"• … and {len(lines) - 8} more")
    if mutant_line:
        message.append(mutant_line)
    footer = f"Run: <{run_url}>" if run_url else ""
    text = "\n".join(message)
    if len(text) + len(footer) + 1 > DISCORD_LIMIT:
        text = text[: DISCORD_LIMIT - len(footer) - 2] + "…"
    discord_file.write_text(f"{text}\n{footer}".strip() + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
