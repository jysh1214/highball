"""The examples in docs/ are run, so they cannot quietly go stale."""

import json
import pathlib
import re

import highball as hb
import machines

ROOT = pathlib.Path(__file__).resolve().parent.parent
PAGES = sorted((ROOT / "docs").glob("*.md"))
# An example is a directory with a script of its own name in it.
EXAMPLES = sorted(path for path in (ROOT / "examples").iterdir() if (path / f"{path.name}.py").exists())
# The pages that are not in docs/: links in them are checked all the same.
READMES = [
    ROOT / "README.md",
    ROOT / "examples" / "README.md",
    ROOT / "examples" / "firmware" / "README.md",
    ROOT / "third-party" / "README.md",
    *(example / "README.md" for example in EXAMPLES),
]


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
        if '"esp32"' in code and machines.esp32_missing():
            continue  # runs an ESP32, which takes Espressif's QEMU with highball's bridge
        if "micropython" in code and machines.esp32_micropython_missing():
            continue  # starts MicroPython, which has to be fetched first
        if "flash(" in code and "raspberry_pi" not in code and '"esp32"' not in code and machines.missing():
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
    for page in [*READMES, *PAGES]:
        where = page.relative_to(ROOT)
        for link in re.findall(r"\]\(([^)]+)\)", page.read_text()):
            if "://" in link:
                continue
            path, _, anchor = link.partition("#")
            target = page.parent / path if path else page  # "#here" is on the same page
            assert target.exists(), f"{where} links to {link}"
            if anchor:
                assert anchor in anchors(target), f"{where} links to {link}"


def test_every_example_says_what_it_is_and_how_to_run_it():
    index = (ROOT / "examples" / "README.md").read_text()
    assert len(EXAMPLES) >= 14
    for example in EXAMPLES:
        name = example.name
        assert (example / f"{name}.json").exists(), f"{name} has no saved project"
        page = (example / "README.md").read_text()
        # How to run it, both ways, by the paths the two files have; and
        # the script's own words for it are the same.
        script = (example / f"{name}.py").read_text()
        for command in (f"uv run python examples/{name}/{name}.py ", f"highball serve examples/{name}/{name}.json "):
            assert command in page, f"examples/{name}/README.md does not say: {command}"
            assert command in script, f"examples/{name}/{name}.py does not say: {command}"
        assert "## What it takes" in page and "## Running it" in page and "## What is here" in page
        # The index has it, with what is to be done first if anything is:
        # which the example's own page then says as well.
        row = next((line for line in index.splitlines() if line.startswith(f"| [`{name}`]({name}/)")), None)
        assert row, f"examples/README.md does not list {name}"
        first = re.search(r"`(\w+/[\w/.]+)` \|$", row)
        if first:
            assert (ROOT / "examples" / first[1]).is_file(), f"examples/README.md names {first[1]}"
            assert f"examples/{first[1]}" in page, f"examples/{name}/README.md does not say to run {first[1]} first"
        # Every file that a command in the page names is there.
        for block in re.findall(r"^ *```sh\n(.*?)^ *```", page, re.MULTILINE | re.DOTALL):
            for path in re.findall(r"examples/[\w./-]+", block):
                assert (ROOT / path).exists(), f"examples/{name}/README.md names {path}"
    # And nothing is listed that is not there.
    listed = re.findall(r"^\| \[`(\w+)`\]\(\1/\)", index, re.MULTILINE)
    assert listed == [example.name for example in EXAMPLES] or sorted(listed) == [example.name for example in EXAMPLES]
