#!/usr/bin/env python3
"""Measure the blast radius over a scanned tree, symbol by symbol.

The README quotes numbers about how much of a suite the blast radius prunes.
Those numbers move with the graph, so they are produced here rather than
written down by hand: run this, and quote what it prints.

It asks a running `axiom serve` about every non-test symbol in
`.axiom/index.json`, counts the tests each one selects, and reports how many
symbols reach a test at all, how many tests they select, how much of the suite
that prunes, and how much two different symbols' answers overlap. The same calls
are timed, along with a query and a text search per symbol.

Two of those deserve reading carefully. A symbol that reaches no test is the
honest answer for a private helper nothing exercises directly, not a claim that
changing it is safe. And a low mean Jaccard says two symbols select different
tests, which is what makes the selection worth anything: a selector that always
returns the same tests prunes just as much and predicts nothing.

    axiom scan --path .
    python .github/scripts/blast_radius_stats.py --binary target/release/axiom

It reads the index only to enumerate symbols and to tell a test from a non-test;
every selection comes from the server. An answer that is an error stops it, since
timing one is how a search once looked four times faster than it was. A large
tree wants `--sample N`.
"""

import argparse
import json
import os
import random
import statistics
import subprocess
import sys
import time
from itertools import combinations

MAX_PAIRS = 200_000

parser = argparse.ArgumentParser(description=__doc__)
# Windows needs the extension, and the guard test that fails points a reader
# straight at this script, so it has to run on the machine that reads it.
default_binary = "target/release/axiom" + (".exe" if os.name == "nt" else "")
parser.add_argument("--binary", default=default_binary, help="the axiom binary to ask")
parser.add_argument("--path", default=".", help="a tree that has been scanned")
parser.add_argument("--depth", type=int, default=1, help="blast-radius depth")
parser.add_argument("--sample", type=int, default=0, help="ask about N symbols rather than all")
parser.add_argument("--seed", type=int, default=1, help="sample seed, so a run is repeatable")
args = parser.parse_args()

# Resolved before the loop, because each call runs with cwd set to the scanned
# tree: a relative binary would then be looked for under that tree, and on
# Windows a forward-slashed relative program name is not found at all.
binary = os.path.abspath(args.binary)

index_path = os.path.join(args.path, ".axiom", "index.json")
if not os.path.exists(index_path):
    sys.exit(f"no index at {index_path}: run `axiom scan --path {args.path}` first")

nodes = json.load(open(index_path, encoding="utf-8"))["nodes"]
suite = sum(1 for v in nodes.values() if v.get("kind") == "test")
symbols = sorted(k for k, v in nodes.items() if v.get("kind") != "test")
population = len(symbols)
if args.sample and args.sample < population:
    symbols = random.Random(args.seed).sample(symbols, args.sample)

server = subprocess.Popen(
    [binary, "serve"], cwd=args.path,
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)


def call(tool, **arguments):
    """What a tool answers, and how many milliseconds that took."""
    request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
               "params": {"name": tool, "arguments": arguments}}
    start = time.perf_counter()
    server.stdin.write(json.dumps(request).encode() + b"\n")
    server.stdin.flush()
    line = server.stdout.readline()
    took = (time.perf_counter() - start) * 1000
    result = json.loads(line).get("result", {})
    if "content" not in result or result.get("isError"):
        sys.exit(f"{tool} {arguments} was answered with {line.decode()[:500]}")
    answer = json.loads(result["content"][0]["text"])
    if "index_stale" in answer:
        sys.exit(f"scan the tree with this binary first: {answer['index_stale']}")
    return answer, took


# The first answer waits for the index to be read, and is timed on its own.
_, first = call("axiom_search_regex", query=symbols[0], max_results=1)
selected = []
times = {"query": [], "blast radius": [], "search": []}
for done, symbol in enumerate(symbols):
    answer, took = call("axiom_get_blast_radius", symbol_path=symbol, max_depth=args.depth)
    times["blast radius"].append(took)
    picked = {t for t in answer["impacted_tests"] if nodes.get(t, {}).get("kind") == "test"}
    if picked:
        selected.append(picked)
    answer, took = call("axiom_query_symbol", symbol_path=symbol)
    assert answer["symbol_path"] == symbol, answer
    times["query"].append(took)
    _, took = call("axiom_search_regex", query=symbol.replace("#", ".").split("::")[-1].split(".")[-1])
    times["search"].append(took)
    if done and done % 50 == 0:
        print(f"  {done}/{len(symbols)}", file=sys.stderr)
server.stdin.close()
server.wait()

if not suite:
    sys.exit("the index holds no tests, so there is nothing to prune")

sizes = sorted(len(p) for p in selected)
mean = statistics.mean(sizes) if sizes else 0.0
median = statistics.median(sizes) if sizes else 0.0
pairs = list(combinations(selected, 2))[:MAX_PAIRS]
overlaps = [len(a & b) / len(a | b) for a, b in pairs]

sampled = "" if len(symbols) == population else f" (sampled {len(symbols)}, seed {args.seed})"
print(f"tree              {os.path.abspath(args.path)}")
print(f"depth             {args.depth}")
print(f"suite             {suite} tests")
print(f"non-test symbols  {population}{sampled}")
print(f"reach >= 1 test   {len(selected)} of {len(symbols)} asked")
print(f"tests selected    mean {mean:.1f}, median {median:.0f}, max {sizes[-1] if sizes else 0}")
print(f"pruned            mean {100.0 * (1 - mean / suite):.1f}%, median {100.0 * (1 - median / suite):.1f}%")
print(f"mean Jaccard      {statistics.mean(overlaps):.2f}" if overlaps else "mean Jaccard      n/a")
print(f"first answer      {first:.0f} ms, once per server")
for name, took in times.items():
    took.sort()
    print(f"{name:<17} median {statistics.median(took):.1f} ms, 90% within {took[int(len(took) * 0.9)]:.1f} ms")
