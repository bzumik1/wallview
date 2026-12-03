#!/usr/bin/env python3
import argparse
import collections
import glob
import json
import os
import re

PRICES = {
    "fable": (8.0, 0.20, 10.0, 16.0, 40.0),
    "opus": (4.0, 0.20, 5.0, 8.0, 20.0),
    "sonnet": (2.0, 0.10, 2.5, 4.0, 10.0),
    "haiku-small": (0.10, 0.01, 0.125, 0.20, 0.50),
    "haiku": (0.50, 0.05, 0.625, 1.0, 2.50),
}

LOST_MIN_WRITE = 60_000


def project_dir_name(path):
    return re.sub(r"[^A-Za-z0-9]", "-", path)


HOME_PREFIX = project_dir_name(os.path.expanduser("~")) + "-"


def price(model, context):
    for key in ("fable", "opus", "sonnet"):
        if key in model:
            return PRICES[key]
    if "haiku" in model:
        return PRICES["haiku-small" if context <= 100_000 else "haiku"]
    return None


def short_name(directory):
    name = directory.replace(HOME_PREFIX, "")
    name = name.replace("-t3-worktrees-WallView-", "t3:")
    name = name.replace("WallView-out-wt-", "wt/")
    return name[:44]


def context_of(usage):
    return sum(usage.get(k) or 0 for k in ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"))


def context_bucket(tokens):
    if tokens < 100_000:
        return "<100k"
    if tokens < 300_000:
        return "100-300k"
    if tokens < 600_000:
        return "300-600k"
    return ">600k"


def read_calls(path, since):
    seen = set()
    with open(path, errors="replace") as handle:
        for line in handle:
            if '"usage"' not in line:
                continue
            try:
                record = json.loads(line)
            except ValueError:
                continue
            if record.get("timestamp", "") < since:
                continue
            message = record.get("message") or {}
            usage = message.get("usage")
            model = message.get("model", "")
            if not usage or not model or model.startswith("<"):
                continue
            key = (message.get("id"), record.get("requestId"))
            if key in seen:
                continue
            seen.add(key)
            yield record["timestamp"], model, usage


def add(counter, model, usage, lost):
    fresh = usage.get("input_tokens") or 0
    write = usage.get("cache_creation_input_tokens") or 0
    read = usage.get("cache_read_input_tokens") or 0
    out = usage.get("output_tokens") or 0
    write_1h = (usage.get("cache_creation") or {}).get("ephemeral_1h_input_tokens") or 0
    counter["calls"] += 1
    counter["context"] += fresh + write + read
    counter["write"] += write
    counter["write_1h"] += write_1h
    counter["out"] += out
    prices = price(model, fresh + write + read)
    if prices is None:
        return
    p_in, p_read, p_5m, p_1h, p_out = prices
    write_usd = ((write - write_1h) * p_5m + write_1h * p_1h) / 1e6
    counter["usd"] += (fresh * p_in + read * p_read + out * p_out) / 1e6 + write_usd
    if lost:
        counter["lost"] += 1
        counter["lost_usd"] += write_usd


def print_table(title, table):
    print(f"== {title}")
    print(f"{'':44} {'calls':>6} {'context':>9} {'avg ctx':>8} {'out':>7} {'1h wr':>6} {'lost':>5} {'lost $':>7} {'usd':>7}")
    for name, c in sorted(table.items(), key=lambda item: -item[1]["usd"]):
        average = c["context"] / max(c["calls"], 1)
        share_1h = 100 * c["write_1h"] / max(c["write"], 1)
        print(
            f"{name:44} {c['calls']:6d} {c['context'] / 1e6:8.1f}M {average / 1e3:7.0f}k "
            f"{c['out'] / 1e6:6.2f}M {share_1h:5.0f}% {c['lost']:5d} {c['lost_usd']:7.0f} {c['usd']:7.0f}"
        )


def current_context(root):
    session_id = os.environ.get("CLAUDE_CODE_SESSION_ID")
    if not session_id:
        print("unknown: CLAUDE_CODE_SESSION_ID is not set; treat as above 120k")
        return
    matches = glob.glob(os.path.join(root, "*", f"{session_id}.jsonl"))
    if not matches:
        print(f"unknown: no transcript for session {session_id}; treat as above 120k")
        return
    last = None
    for _, _, usage in read_calls(matches[0], ""):
        last = usage
    if last is None:
        print("no usage record yet")
        return
    print(f"context now: {context_of(last) / 1e3:.0f}k tokens (session {session_id})")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--since", default="2026-12-01", help="ISO date or timestamp, UTC")
    parser.add_argument("--match", default="WallView", help="substring of the transcript directory name")
    parser.add_argument("--root", default=os.path.expanduser("~/.claude/projects"))
    parser.add_argument("--hours", type=int, default=6, help="busiest hours to list")
    parser.add_argument("--context", action="store_true", help="context size of this session, by $CLAUDE_CODE_SESSION_ID")
    args = parser.parse_args()

    if args.context:
        current_context(args.root)
        return

    per_thread = collections.defaultdict(collections.Counter)
    per_model = collections.defaultdict(collections.Counter)
    per_kind = collections.defaultdict(collections.Counter)
    per_bucket = collections.defaultdict(collections.Counter)
    per_hour = collections.Counter()
    unpriced = collections.Counter()

    for directory in os.listdir(args.root):
        if args.match not in directory:
            continue
        pattern = os.path.join(args.root, directory, "**", "*.jsonl")
        for path in glob.glob(pattern, recursive=True):
            kind = "subagent" if "/subagents/" in path else "main"
            previous = None
            for timestamp, model, usage in read_calls(path, args.since):
                context = context_of(usage)
                write = usage.get("cache_creation_input_tokens") or 0
                read = usage.get("cache_read_input_tokens") or 0
                lost = previous is not None and write > LOST_MIN_WRITE and read < previous / 2
                previous = context
                add(per_thread[short_name(directory)], model, usage, lost)
                add(per_model[model], model, usage, lost)
                add(per_kind[kind], model, usage, lost)
                add(per_bucket[f"{kind} {context_bucket(context)}"], model, usage, lost)
                if price(model, context) is None:
                    unpriced[model] += 1
                per_hour[timestamp[:13]] += context

    print("'1h wr': share of cache writes with the one-hour TTL; 'lost': calls that wrote more than 60k")
    print("because the cache had expired, and their write cost; usd at API list price, relative only")
    print_table("per transcript directory (one worktree; ~/WallView holds many sessions)", per_thread)
    print_table("per model", per_model)
    print_table("main session vs subagents", per_kind)
    print_table("context size per call", per_bucket)
    print("== busiest hours (context tokens)")
    for hour, tokens in sorted(per_hour.items(), key=lambda item: -item[1])[: args.hours]:
        print(f"{hour}:00Z {tokens / 1e6:8.1f}M")
    for model, calls in unpriced.items():
        print(f"unpriced model {model}: {calls} calls not in usd")


if __name__ == "__main__":
    main()
