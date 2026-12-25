#!/usr/bin/env python3
"""Follow docs/agents.md and docs/agent-checks.md in a new app, as an agent would.

    cargo build -p lipan-cli
    python3 -B scripts/check-agent-workflow.py target/debug/lipan

Runs the shell blocks of both pages word for word, so a command that stops
working or leaves the docs fails here. Then breaks the check and the app, and
expects the reports to say where. Only the dependency differs from what a user
gets: the generated app uses this checkout instead of the published release.
"""

import json
import re

from ci_scope import documentation
import cli_smoke as common

DOCS = common.ROOT / "docs"
CHECKS = DOCS / "agent-checks.md"
GUIDE = common.ROOT / "crates/lipan-cli/templates/agent.md"
SCENARIO = "scenarios/add.yaml"
SIZES = ["80x24", "120x40"]
# Pages with lipan commands that a reader may copy.
PAGES = [CHECKS, GUIDE, *(DOCS / f"{name}.md" for name in (
    "agents", "automation", "debugger", "diagnose", "semantic-diff",
))]
# Commands in the starter pages that this script does not run, and why.
ELSEWHERE = {
    "cargo run": "needs a terminal",
    "cargo snap": "an alias of this checkout",
    "lipan debug --features tui-lipan/devtools": "check-debug.py",
    "lipan debug --scenario PATH --viewport WxH": "check-debug.py",
    "lipan dev": "check-dev-reload.py",
    "lipan dev --verify scenarios/ --json": "check-live-verify.py",
    "lipan playground": "needs a terminal",
    "lipan record --output repro.json": "check-scenarios.py",
    "lipan replay --scenario repro.json": "check-scenarios.py",
    "lipan verify --scenario scenarios/add.yaml --update-baselines": "check-scenarios.py",
}


def parse(page):
    """The prose of a page, and its fenced blocks as (heading, first line, body)."""
    prose, fences, heading, mark = [], [], None, None
    for line in page.read_text().splitlines(keepends=True):
        fence = re.match(r"\s*(```+|~~~+)", line)
        if mark is None and fence:
            mark = fence[1]
            fences.append((heading, line.rstrip("\n"), []))
        elif mark is None:
            prose.append(line)
            if line.startswith("## "):
                heading = line[3:].strip()
        elif fence and line.strip() == mark:
            mark = None
        else:
            fences[-1][2].append(line)
    assert mark is None, f"{page.name} does not close a block"
    return "".join(prose), [(heading, start, "".join(body)) for heading, start, body in fences]


def blocks(page, language="sh"):
    """The fenced blocks of a starter page by the heading above them."""
    found = {}
    for heading, start, body in parse(page)[1]:
        # Nothing runs the blocks of another shell, or ones without a language.
        assert start in ("```sh", "```yaml"), f"{page.name}: use ```sh or ```yaml, not {start!r}"
        if start == f"```{language}":
            assert heading not in found, f"two {language} blocks under {heading!r} in {page.name}"
            found[heading] = body
    return found


def spans(page):
    """The code in backticks within a page's prose."""
    return [" ".join(text.split()) for text in re.findall(r"`([^`]+)`", parse(page)[0])]


def inline(page):
    return {text for text in spans(page) if re.match(r"(lipan|cargo) \S", text)}


def commands(script):
    """The separate commands of a script, each on one line."""
    for part in re.split(r"[\n|]", script.replace("\\\n", " ")):
        yield " ".join(part.split())


class Shell:
    """Runs commands as a reader would, with lipan on the PATH."""

    def __init__(self, lipan, cwd, env):
        self.lipan = lipan
        self.cwd = cwd
        self.env = env | {"PATH": f"{lipan.parent}:{env['PATH']}"}
        self.ran = set()

    def __call__(self, command, status=0):
        # Prose leaves out the temporary directory.
        self.ran.update(commands(re.sub(r'"\$\w+/([^"]+)"', r"\1", command)))
        return common.run(["sh", "-euc", command], self.cwd, self.env, status)


def options(sh):
    """Every documented lipan command and option has to exist."""
    known = set(re.findall(r"^lipan ([\w-]+)", sh("lipan --help"), re.MULTILINE))
    assert {"new", "verify", "debug", "diagnose", "diff"} <= known, known
    help_for = {}
    checked = 0
    for page in PAGES:
        path = str(page.relative_to(common.ROOT))
        assert not documentation(path), f"ci_scope.py skips this script for changes to {path}"
        code = [*spans(page), *(body for _, _, body in parse(page)[1])]
        for line in (line for script in code for line in commands(script)):
            if not (found := re.search(r"(?<![\w-])lipan (?!-)(\S+)(.*)", line)):
                continue
            command, rest = found[1], found[2].split(" -- ")[0]
            assert command in known, f"{page.name}: no command {command!r} in `{line}`"
            flags = set(re.findall(r"(?<!\S)--[^\s=]+", rest)) - {"--help"}
            if not flags:
                continue
            if command not in help_for:
                text = sh(f"lipan {command} --help")
                help_for[command] = set(re.findall(r"--[a-z][a-z0-9-]*", text))
                if "[cargo build options]" in text:
                    help_for[command] |= {"--example", "--features", "--bin"}
            unknown = flags - help_for[command]
            assert not unknown, f"{page.name}: `lipan {command}` has no {unknown}"
            checked += len(flags)
    assert checked > 20, f"found only {checked} documented options"
    print("ok: every documented lipan command and option exists", flush=True)


def create(sh, root):
    """The first block of the guide, with the executable under test and a pin."""
    start = blocks(DOCS / "agents.md")
    assert set(start) == {"Start in the app"}, f"run the new blocks of agents.md here: {set(start)}"
    install, new, enter, *then = start["Start in the app"].splitlines()
    assert install == "cargo install lipan-cli" and then, (install, then)
    assert "AGENTS.md" in sh(new)
    sh.cwd = app = root / enter.removeprefix("cd ")
    guide = (app / "AGENTS.md").read_text()
    assert guide == GUIDE.read_text(), guide
    written, documented = (app / SCENARIO).read_text(), blocks(CHECKS, "yaml")
    assert documented == {"Check the counter on Unix": written}, (documented, written)
    capture = blocks(CHECKS)["Inspect without a terminal"]
    assert list(blocks(GUIDE).values()) == [capture], f"{GUIDE.name} should only run\n{capture}"

    # Keep the version, so that Cargo rejects a requirement this checkout does not meet.
    manifest = app / "Cargo.toml"
    pin = rf'tui-lipan = {{ version = "\1", path = {json.dumps(str(common.ROOT))} }}'
    text, count = re.subn(r'^tui-lipan = "([\d.]+)"$', lambda m: m.expand(pin),
                          manifest.read_text(), flags=re.MULTILINE)
    assert count == 1, manifest.read_text()
    manifest.write_text(text)
    for command in then:
        sh(command)
    tree = sh("cargo tree -p tui-lipan --depth 0")
    assert f"({common.ROOT})" in tree, f"tested another tui-lipan: {tree}"
    print("ok: lipan new --agent writes the documented app and it compiles", flush=True)
    return app


def unit_test(sh, passes=True):
    shown = sh("cargo test", status=0 if passes else 101)
    result = "ok" if passes else "FAILED"
    assert f"test tests::keyboard_add_increments_count ... {result}" in shown, shown
    assert ("1 passed; 0 failed" if passes else "0 passed; 1 failed") in shown, shown


def captured(shown):
    assert "Count 0" in shown and "Add one" in shown, shown


def verified(shown):
    report = json.loads(shown)
    assert report["version"] == 1 and report["ok"] is True, report
    assert [run["viewport"] for run in report["runs"]] == SIZES, report
    for run in report["runs"]:
        assert run["ok"] is True and "failure" not in run, run
        assert [(step["step"], step["ok"]) for step in run["steps"]] == [
            (1, True), (2, True), (3, True)
        ], run


def changed(changes):
    """The fields that changed, for a list with nothing but changed controls."""
    assert all(change["change"] == "changed" for change in changes), changes
    return {change["id"]: change["fields"] for change in changes}


def check_increment(changes):
    fields = changed(changes)
    assert set(fields) == {"add", "count"}, changes
    assert fields["add"] == {"focused": {"before": False, "after": True}}, changes
    name = fields["count"]["name"]
    assert set(fields["count"]) == {"name"}, changes
    assert name["before"].startswith("Count 0 ") and name["after"].startswith("Count 1 "), changes


def stepped(shown):
    replies = [json.loads(line) for line in shown.splitlines()]
    assert [(reply["command"], reply["ok"]) for reply in replies] == [
        (command, True) for command in
        ("start", "step", "inspect", "inspect", "continue", "history", "quit")
    ], shown
    start, step, focused, count, rest, history, _ = replies
    assert (start["viewport"], start["scenario_steps"]) == (SIZES[0], 3), start
    check_increment(step["steps"][1]["changes"])
    assert focused["node"]["automation_id"] == "add" and focused["node"]["focused"], focused
    assert count["node"]["automation_id"] == "count", count
    assert count["node"]["name"].startswith("Count 1 "), count
    assert [step["scenario_step"] for step in rest["steps"]] == [3], rest
    assert [step["ok"] for step in history["history"]] == [True] * 3, history


def compared(shown):
    *replies, diff = [json.loads(line) for line in shown.splitlines()]
    assert [(reply["command"], reply["ok"]) for reply in replies] == [
        (command, True) for command in ("start", "snapshot", "act", "snapshot", "quit")
    ], shown
    assert diff["version"] == 1 and diff["ok"] is True and diff["changed"] is True, diff
    assert diff["summary"]["total"] == 2, diff
    check_increment(diff["changes"])


def swept(shown):
    report = json.loads(shown)
    sizes = [f"{width}x24" for width in range(40, 121, 10)]
    assert report["version"] == 1 and report["ok"] is True, report
    assert [run["viewport"] for run in report["runs"]] == sizes, report
    assert all(run["ok"] is True and run["issues"] == [] for run in report["runs"]), report
    assert report["summary"]["passing_viewports"] == sizes, report
    assert report["summary"]["failing_viewports"] == [], report


# What the output of each shell block in agent-checks.md has to show.
EXPECTED = {
    "Inspect without a terminal": captured,
    "Run the check": verified,
    "Step through the scenario": stepped,
    "Compare before and after": compared,
    "Sweep the widths": swept,
}


def failing(sh, app, step, sizes, shows):
    """Run the documented check. It has to fail at `step` in the first of `sizes`
    and pass in the others, and its commands have to fail there again."""
    report = json.loads(sh(blocks(CHECKS)["Run the check"], status=1))
    assert report["version"] == 1 and report["ok"] is False, report
    assert [(run["viewport"], run["ok"]) for run in report["runs"]] == [
        (size, not fails) for size, fails in sizes
    ], report
    for run in report["runs"]:
        if run["ok"]:
            assert "failure" not in run, run
            continue
        assert [entry["ok"] for entry in run["steps"]] == [True] * (step - 1) + [False], run
        failure = run["failure"]
        assert failure["kind"] == "assertion" and failure["operation"] == "expect", failure
        assert (failure["viewport"], failure["step"]) == (run["viewport"], step), failure
        width, height = map(int, run["viewport"].split("x"))
        assert failure["screen"] == {"w": width, "h": height}, failure
        target, = failure["targets"]
        assert target["selector"] == "#count" and target["matches"] == 1, failure
        assert target["nodes"][0]["automation_id"] == "count", failure
        assert failure["reproduce"]["omitted"] == [], failure

        shown = common.reproduce(sh.lipan, failure, app, sh.env)
        assert f"App running  ·  {run['viewport']}" in shown, shown
        assert re.findall(r"^  ✗ (\d+)", shown, re.MULTILINE) == [str(step)], shown
        assert len(re.findall(r"^  ✓ \d+", shown, re.MULTILINE)) == step - 1, shown
        assert failure["error"] in shown and shows in shown, shown


def break_things(sh, app):
    scenario, main = app / SCENARIO, app / "src/main.rs"
    check, source = scenario.read_text(), main.read_text()

    def edit(path, text, old, new):
        assert text.count(old) == 1, (old, text)
        common.save(path, text.replace(old, new))

    both = [(size, True) for size in SIZES]
    edit(scenario, check, "Count 1", "Count 2")
    failing(sh, app, 3, both, '#count "Count 1 ')
    print("ok: a wrong expectation fails, and its command shows the same step and size", flush=True)

    # The text is wider than the second size only.
    narrow = check.replace(", ".join(SIZES), "80x24, 16x24")
    assert narrow != check
    edit(scenario, narrow, 'id: count, text_contains: "Count 0"', "id: count, min_width: 20")
    failing(sh, app, 1, [("80x24", False), ("16x24", True)], "min_width expected at least 20")
    print("ok: a check that fails at one size names only that size", flush=True)

    common.save(scenario, check)
    edit(main, source, "ctx.state += 1;", "ctx.state += 2;")
    unit_test(sh, passes=False)
    failing(sh, app, 3, both, '#count "Count 2 ')
    print("ok: a bug in the app fails its test and the check", flush=True)

    common.save(main, source)
    verified(sh(blocks(CHECKS)["Run the check"]))
    print("ok: the restored app passes again", flush=True)


def check(lipan, root):
    env = common.private_env(root / "home")
    sh = Shell(lipan, root, env)
    options(sh)
    app = create(sh, root)
    try:
        unit_test(sh)
        print("ok: cargo test", flush=True)
        documented = blocks(CHECKS)
        assert set(documented) == set(EXPECTED), (
            f"{CHECKS.name} and EXPECTED differ: {set(documented) ^ set(EXPECTED)}"
        )
        for heading, commands in documented.items():
            expect = EXPECTED[heading]
            expect(sh(commands))
            print(f"ok: {heading}", flush=True)
        break_things(sh, app)

        assert '"name":"Input"' in sh("lipan widgets --json").replace(" ", "")
        assert "TextArea" in sh("lipan describe TextArea --json")
        mentioned = inline(CHECKS) | inline(GUIDE) | inline(DOCS / "agents.md")
        unknown = {
            command for command in mentioned - ELSEWHERE.keys()
            if not command.endswith("--help")
            and not any(f"{ran} ".startswith(f"{command} ") for ran in sh.ran)
        }
        assert not unknown, f"run these documented commands here or add them to ELSEWHERE: {unknown}"
        stale = ELSEWHERE.keys() - mentioned
        assert not stale, f"no longer documented: {stale}"
        print("ok: no other command in the starter pages goes untested", flush=True)
    finally:
        common.clean("counter", app, env)


if __name__ == "__main__":
    common.main(check)
