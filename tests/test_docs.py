"""The examples in docs/ are run, so they cannot quietly go stale."""

import json
import pathlib
import re

import highball as hb
import machines

ROOT = pathlib.Path(__file__).resolve().parent.parent
PAGES = sorted((ROOT / "docs").glob("*.md"))


def blocks(language: str) -> list[tuple[str, str]]:
    """Every fenced code block of one language in docs/, as (page, text)."""
    fence = re.compile(rf"^```{language}\n(.*?)^```", re.MULTILINE | re.DOTALL)
    return [(page.name, found.group(1)) for page in PAGES for found in fence.finditer(page.read_text())]


def test_python_examples_run(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)  # an example may save a file
    # ...and firmware is named from the top of the repository.
    monkeypatch.setenv("HIGHBALL_FIRMWARE", str(ROOT))
    ran = 0
    for page, code in blocks("python"):
        if "attach(" in code:
            continue  # needs a running server; tests/test_server.py covers that
        if "linux" in code and machines.linux_missing():
            continue  # boots Linux, which has to be built first
        if "raspberry_pi" in code and "step(" in code and machines.pi_missing():
            continue  # runs a Raspberry Pi, which takes QEMU with highball's bridge
        if "flash(" in code and "raspberry_pi" not in code and machines.missing():
            continue  # runs a computer, which takes Spike
        exec(compile(code, page, "exec"), {})
        ran += 1
    assert ran >= 1


def test_chip_specs_pass_their_own_tests():
    specs = blocks("toml")
    assert specs
    for page, text in specs:
        imported = hb.Session().define_chip(text)
        assert imported["tests_passed"] > 0, page


def test_project_files_load_without_errors():
    projects = [(page, text) for page, text in blocks("json") if '"schema_version"' in text]
    assert projects
    for page, text in projects:
        session = hb.Session()
        session.load(json.loads(text))
        session.settle()
        assert not [d for d in session.diagnostics() if d["severity"] == "error"], page


def test_command_examples_are_accepted():
    examples = [(page, text) for page, text in blocks("json") if '"cmd"' in text]
    assert examples
    for page, text in examples:
        session = hb.Session()  # each block is a sequence on a fresh board
        for line in text.strip().splitlines():
            request = json.loads(line)
            session.command(request.pop("cmd"), **request)


def anchors(page: pathlib.Path) -> set[str]:
    """Heading anchors, the way GitHub derives them."""
    headings = re.findall(r"^#+ +(.*)$", page.read_text(), re.MULTILINE)
    return {re.sub(r"[^\w\- ]", "", heading.lower()).replace(" ", "-") for heading in headings}


def test_links_resolve():
    for page in [ROOT / "README.md", *PAGES]:
        for link in re.findall(r"\]\(([^)]+)\)", page.read_text()):
            if "://" in link:
                continue
            path, _, anchor = link.partition("#")
            target = page.parent / path if path else page  # "#here" is on the same page
            assert target.exists(), f"{page.name} links to {link}"
            if anchor:
                assert anchor in anchors(target), f"{page.name} links to {link}"
