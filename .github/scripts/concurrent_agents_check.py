"""Run several agents against one workspace and fail if any of them loses work.

The suite covers concurrency through library calls. This drives the real binary
the way an agent does, because the bugs that took longest to find in this
repository lived between processes rather than inside one: two servers both
wrote the index whole and the second silently dropped the first one's node.

Five scenarios run here.

`uniform` is the original: N agents each apply one mutation. It covers the
read-modify-write on the index and the operation log.

`edited` is several agents working on one function: each read it once, then
all of them write their own one-line change to its source file at the same
moment. Every change has to be in the file afterwards. A writer that wrote its
text as sent would put back the lines the others had already changed.

`chained` covers the provenance ledger: agents attest at once, and the records
must come out as one chain rather than a fork. Every agent sends the same
prompt and task id, so `previous_seal` is the only input to the seal that
differs between them; distinct seals therefore mean distinct chain positions.

`mixed` adds scanners. A scan rewrites the index for a whole tree, so it is the
operation with the widest write, and it runs beside agents persisting single
symbols. This is the shape that broke before, and the uniform scenario does not
reach it.

`clash` is agents whose changes touch different symbols and do not fit together:
some give functions another parameter while others add calls to them. Nothing is
refused, but whoever has to know is told, in `used_elsewhere` or
`others_changed`. The agents here do what they are told and nothing else, so a
call that does not fit its function in the end is one that nobody heard of.

Each is repeated. A race that is lost only sometimes is missed by a single
run: with the merge deliberately removed, one measured run in three still
reported every symbol intact. REPEATS is what turns this from a coin flip into
a gate, and any repeat losing work fails the check.
"""

import json
import random
import re
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

AGENTS = 6
MUTATORS = 8
SCANNERS = 3
ATTESTERS = 10
EDITORS = 8
CLASHERS = 6
CHANGES = 6
FUNCTIONS = 5
CALLERS = 6
REPEATS = 5

INIT = ('{"jsonrpc":"2.0","id":1,"method":"initialize","params":'
        '{"protocolVersion":"2024-11-05","capabilities":{},'
        '"clientInfo":{"name":"a","version":"1"}}}')


def new_workspace(binary):
    """A scanned workspace with one symbol in it."""
    work = Path(tempfile.mkdtemp())
    (work / "src").mkdir()
    (work / "src" / "lib.rs").write_text(
        "pub fn validate_token(t: &str) -> bool {\n    t.len() > 10\n}\n"
    )
    run(binary, work, "scan", "--path", ".")
    return work


def run(binary, cwd, *args):
    # The binary prints UTF-8; decoding with the platform default fails on a
    # Windows runner, where it is cp1252.
    return subprocess.run([binary, *args], cwd=cwd, check=True, capture_output=True,
                          text=True, encoding="utf-8", errors="replace")


def mutation_call(index):
    return json.dumps({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "axiom_apply_mutation", "arguments": {
            "node_id": f"n{index}",
            "symbol_path": f"agent{index}::sym",
            "content": "fn f() {}",
        }},
    })


def read_nodes(work):
    raw = (work / ".axiom" / "index.json").read_text(encoding="utf-8")
    return json.loads(raw)["nodes"]


def read_records(path):
    """Read a record file that is either a JSON array (the old whole-file
    format) or JSONL, one record per line (the append-only format). A blank or
    torn final line is skipped, as the Rust loaders do."""
    raw = path.read_text(encoding="utf-8")
    if raw.lstrip().startswith("["):
        return json.loads(raw)
    records = []
    for line in raw.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            records.append(json.loads(line))
        except json.JSONDecodeError:
            # Only the last line can be torn, because appends add at the end.
            pass
    return records


def uniform(binary):
    """N agents mutate at once. Every symbol and every operation must survive."""
    work = new_workspace(binary)
    run(binary, work, "symbol", "--path", "validate_token")
    run(binary, work, "blast-radius", "--symbol", "validate_token")

    procs = []
    for i in range(AGENTS):
        p = subprocess.Popen([binary, "serve"], cwd=work, stdin=subprocess.PIPE,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                             text=True, encoding="utf-8", errors="replace")
        p.stdin.write(INIT + "\n" + mutation_call(i) + "\n")
        p.stdin.close()
        procs.append(p)
    for p in procs:
        p.wait()

    nodes = read_nodes(work)
    kept = [i for i in range(AGENTS) if f"agent{i}::sym" in nodes]
    ops = read_records(work / ".axiom" / "crdt_ops.json")

    problems = []
    if len(kept) != AGENTS:
        lost = [i for i in range(AGENTS) if i not in kept]
        problems.append(f"agents lost work, kept {len(kept)} of {AGENTS}, lost {lost}")
    if len(ops) != AGENTS:
        problems.append(f"operation log incomplete: {len(ops)} of {AGENTS}")
    return f"{len(kept)}/{AGENTS} symbols, {len(ops)}/{AGENTS} ops", problems


def mixed(binary):
    """Mutators and scanners at once, started together.

    A scan writes the index for the whole tree. If it wrote its own view whole
    instead of merging, it would carry off whatever a mutator recorded between
    the scan's read and its write.
    """
    work = new_workspace(binary)
    start = threading.Barrier(MUTATORS + SCANNERS)
    problems = []

    def mutator(i):
        start.wait()
        p = subprocess.Popen([binary, "serve"], cwd=work, stdin=subprocess.PIPE,
                             stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                             text=True, encoding="utf-8", errors="replace")
        _, err = p.communicate(INIT + "\n" + mutation_call(i) + "\n")
        if p.returncode != 0:
            problems.append(f"mutator {i} exited {p.returncode}: {err[:200]}")

    def scanner(i):
        start.wait()
        try:
            run(binary, work, "scan", "--path", ".")
        except subprocess.CalledProcessError as e:
            problems.append(f"scanner {i} failed: {e.stderr[:200]}")

    threads = [threading.Thread(target=mutator, args=(i,)) for i in range(MUTATORS)]
    threads += [threading.Thread(target=scanner, args=(i,)) for i in range(SCANNERS)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()

    nodes = read_nodes(work)
    kept = [i for i in range(MUTATORS) if f"agent{i}::sym" in nodes]
    if len(kept) != MUTATORS:
        lost = [i for i in range(MUTATORS) if i not in kept]
        problems.append(
            f"a scan carried off mutations: kept {len(kept)} of {MUTATORS}, lost {lost}"
        )
    # The scan's own symbol must still be there: subtracting what a re-scan
    # purged must not subtract what it just found.
    if not any("validate_token" in name for name in nodes):
        problems.append("the scanned symbol is missing from the index")
    return f"{len(kept)}/{MUTATORS} mutations survived {SCANNERS} scans", problems


def chained(binary):
    """Agents attest at once. The ledger must be one chain, not a fork.

    `seal` is a digest over `previous_seal`, so a record cannot be re-linked
    after it is built: the tail has to be read under the lock that does the
    write. Every agent here sends the same prompt and task id, which leaves
    `previous_seal` as the only differing input to the seal. If two agents read
    the same tail, they produce the same seal, and the duplicate is the fork.
    """
    work = new_workspace(binary)
    start = threading.Barrier(ATTESTERS)
    problems = []

    def attester(i):
        record = json.dumps({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "axiom_record_verification", "arguments": {
                "task_id": "task_shared", "passed": True, "command": "cargo test"}},
        })
        attest = json.dumps({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "axiom_attest_commit", "arguments": {
                "prompt": "identical work",
                "symbol_path": "src/lib.rs::validate_token",
                "ctop_task_id": "task_shared"}},
        })
        start.wait()
        p = subprocess.Popen([binary, "serve"], cwd=work, stdin=subprocess.PIPE,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                             text=True, encoding="utf-8", errors="replace")
        p.communicate(INIT + "\n" + record + "\n" + attest + "\n")
        if p.returncode != 0:
            problems.append(f"attester {i} exited {p.returncode}")

    threads = [threading.Thread(target=attester, args=(i,)) for i in range(ATTESTERS)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()

    ledger = work / ".axiom" / "attestations.json"
    if not ledger.exists():
        return "no ledger", ["no ledger was written at all"]
    records = read_records(ledger)

    if len(records) != ATTESTERS:
        problems.append(f"records lost: {len(records)} of {ATTESTERS}")
    if records and records[0]["previous_seal"]:
        problems.append("the first record names a predecessor that is not in the ledger")
    for i in range(1, len(records)):
        if records[i]["previous_seal"] != records[i - 1]["seal"]:
            problems.append(
                f"chain breaks between record {i - 1} and {i}: "
                f"it names {records[i]['previous_seal'][:20] or '(none)'}, "
                f"the record before seals as {records[i - 1]['seal'][:20]}"
            )
            break
    distinct = len({r["seal"] for r in records})
    if distinct != len(records):
        problems.append(
            f"only {distinct} distinct seals among {len(records)} records, "
            "so agents shared a chain position"
        )
    return f"{len(records)}/{ATTESTERS} records, {distinct} distinct seals", problems


def tool_call(id_, name, arguments):
    return json.dumps({"jsonrpc": "2.0", "id": id_, "method": "tools/call",
                       "params": {"name": name, "arguments": arguments}})


def tool_result(stdout, id_):
    """The payload of the response with this id in a serve session's output,
    and whether it was flagged as an error. A missing response is an error."""
    for line in stdout.splitlines():
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        if message.get("id") == id_ and "result" in message:
            result = message["result"]
            text = result["content"][0]["text"]
            try:
                payload = json.loads(text)
            except json.JSONDecodeError:
                payload = text
            return payload, bool(result.get("isError"))
    return f"no response with id {id_}", True


def edited(binary):
    """Agents change different lines of one function at once, from one read."""
    work = Path(tempfile.mkdtemp())
    (work / "src").mkdir()
    body = "".join(f"    let v{i} = {i};\n" for i in range(EDITORS))
    source = work / "src" / "lib.rs"
    source.write_bytes(f"pub fn target() {{\n{body}}}\n".encode("utf-8"))
    run(binary, work, "scan", "--path", ".")

    query = subprocess.run([binary, "serve"], cwd=work, capture_output=True, text=True,
                           encoding="utf-8", errors="replace",
                           input=INIT + "\n" + tool_call(2, "axiom_query_symbol",
                                                         {"symbol_path": "target"}) + "\n")
    answer, is_error = tool_result(query.stdout, 2)
    if is_error or "source_text" not in answer:
        return "no base", [f"the query returned no source_text: {answer}"]
    base = answer["source_text"]

    start = threading.Barrier(EDITORS)
    problems = []

    def editor(i):
        write = tool_call(3, "axiom_apply_mutation", {
            "symbol_path": "target",
            "write_source": True,
            "base_content": base,
            "content": base.replace(f"= {i};", f"= {100 + i};"),
        })
        start.wait()
        p = subprocess.Popen([binary, "serve"], cwd=work, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             text=True, encoding="utf-8", errors="replace")
        out, _ = p.communicate(INIT + "\n" + write + "\n")
        reply, failed = tool_result(out, 3)
        if failed:
            problems.append(f"editor {i} was refused: {reply}")

    threads = [threading.Thread(target=editor, args=(i,)) for i in range(EDITORS)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()

    text = source.read_bytes().decode("utf-8")
    landed = [i for i in range(EDITORS) if f"let v{i} = {100 + i};" in text]
    if len(landed) != EDITORS:
        lost = [i for i in range(EDITORS) if i not in landed]
        problems.append(f"edits lost from the file: kept {len(landed)} of {EDITORS}, "
                        f"lost {lost}")
    return f"{len(landed)}/{EDITORS} edits in the file", problems


class Session:
    """An agent with a server that stays up, as a client has it."""

    def __init__(self, binary, work, name):
        self.name, self.sent = name, 1
        self.server = subprocess.Popen([binary, "serve"], cwd=work, stdin=subprocess.PIPE,
                                       stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                       text=True, encoding="utf-8", errors="replace")
        self.send(INIT)
        self.ask()

    def send(self, line):
        self.server.stdin.write(line + "\n")
        self.server.stdin.flush()
        answer = self.server.stdout.readline()
        if not answer:
            raise RuntimeError(f"the server of {self.name} ended")
        return answer

    def call(self, tool, arguments):
        self.sent += 1
        return tool_result(self.send(tool_call(self.sent, tool, arguments)), self.sent)[0]

    def ask(self):
        """A question about nothing, which is answered with what there is to know."""
        return self.call("axiom_search_regex", {"query": "nothing has this"})

    def read(self, symbol):
        return self.call("axiom_query_symbol", {"symbol_path": symbol})["source_text"]

    def write(self, symbol, base, content):
        return self.call("axiom_apply_mutation", {
            "symbol_path": symbol, "write_source": True, "agent_identity": self.name,
            "base_content": base, "content": content})

    def close(self):
        self.server.stdin.close()
        self.server.wait()


def parameters(declaration):
    return len(re.findall(r"a\d+:", declaration.split("{")[0]))


def call_of(name, count):
    return f"{name}({', '.join(['1'] * count)})"


def do_as_told(agent, answer):
    """Make every call named in an answer fit the function as it is now."""
    def named(answer):
        about = [answer.get(key, {}) for key in ("used_elsewhere", "others_changed")]
        return [(changed["symbol"], user) for one in about
                for changed in one.get("declarations", []) for user in changed["used_in"]]

    todo = named(answer)
    while todo:
        function, user = todo.pop()
        name = function.rsplit("::", 1)[1]
        text = agent.read(user)
        fits = call_of(name, parameters(agent.read(function)))
        changed = re.sub(rf"\b{name}\([^()]*\)", fits, text)
        if changed != text:
            answer = agent.write(user, text, changed)
            todo += named(answer)
            if answer["status"] == "CONFLICT":
                todo.append((function, user))


def clash(binary, attempt):
    """Agents change functions, and add calls to them, and do what they are told."""
    work = Path(tempfile.mkdtemp())
    (work / "src").mkdir()
    functions = "\n".join(f"pub fn f{i}(a0: u32) -> u32 {{\n    a0\n}}\n"
                          for i in range(FUNCTIONS))
    callers = "\n".join(f"pub fn u{i}() {{\n    let start = {i};\n    let end = {i};\n}}\n"
                        for i in range(CALLERS))
    (work / "src" / "lib.rs").write_bytes(b"mod functions;\nmod callers;\n")
    (work / "src" / "functions.rs").write_bytes(functions.encode("utf-8"))
    (work / "src" / "callers.rs").write_bytes(
        f"use crate::functions::*;\n\n{callers}".encode("utf-8"))
    run(binary, work, "scan", "--path", ".")

    agents = [Session(binary, work, f"agent{i}") for i in range(CLASHERS)]
    problems = []

    def work_of(i):
        chance, agent = random.Random(f"{attempt} {i}"), agents[i]
        try:
            for change in range(CHANGES):
                function = f"src/functions.rs::f{chance.randrange(FUNCTIONS)}"
                declaration = agent.read(function)
                count = parameters(declaration)
                if chance.random() < 0.4:
                    symbol, text = function, declaration
                    changed = text.replace("u32)", f"u32, a{count}: u32)", 1)
                else:
                    symbol = f"src/callers.rs::u{chance.randrange(CALLERS)}"
                    text = agent.read(symbol)
                    call = call_of(function.rsplit("::", 1)[1], count)
                    changed = text.replace(
                        "    let end", f"    let _x{i}_{change} = {call};\n    let end")
                do_as_told(agent, agent.write(symbol, text, changed))
        except Exception as e:
            problems.append(f"{agent.name}: {type(e).__name__}: {e}")

    threads = [threading.Thread(target=work_of, args=(i,)) for i in range(CLASHERS)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()

    # What the last changes mean for the others they hear with their next question.
    told = True
    while told and not problems:
        told = False
        for agent in agents:
            answer = agent.ask()
            told = told or "others_changed" in answer
            do_as_told(agent, answer)
    for agent in agents:
        agent.close()

    declared = (work / "src" / "functions.rs").read_text(encoding="utf-8")
    takes = {name: parameters(rest) for name, rest in
             re.findall(r"pub fn (f\d+)(\(.*)", declared)}
    calls = re.findall(r"\b(f\d+)\(([^()]*)\)",
                       (work / "src" / "callers.rs").read_text(encoding="utf-8"))
    wrong = [name for name, given in calls if given.count("1") != takes[name]]
    if wrong:
        problems.append(f"calls that do not fit, and nobody was told: {wrong}")
    if not calls or max(takes.values()) == 1:
        problems.append("nothing was changed that could clash")
    return f"{len(calls) - len(wrong)}/{len(calls)} calls fit their function", problems


def main(binary: str) -> int:
    failures = []
    for name, scenario in (("uniform", uniform), ("edited", edited), ("mixed", mixed),
                           ("chained", chained), ("clash", clash)):
        for attempt in range(1, REPEATS + 1):
            summary, problems = (scenario(binary, attempt) if scenario is clash
                                 else scenario(binary))
            status = "ok" if not problems else "FAILED"
            print(f"{name} {attempt}/{REPEATS}: {summary} [{status}]")
            for problem in problems:
                failures.append(f"{name} repeat {attempt}: {problem}")

    for problem in failures:
        print("FAIL:", problem, file=sys.stderr)
    if not failures:
        print(f"no work lost across {REPEATS} repeats of each scenario")
    return 1 if failures else 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: concurrent_agents_check.py <path to axiom binary>")
    sys.exit(main(sys.argv[1]))
