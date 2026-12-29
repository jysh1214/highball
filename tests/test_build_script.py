"""third-party/build-qemu-esp32.sh, on a stand-in for the tree that it is in,
and what third-party/build-qemu.sh has in common with it.

They are the real scripts with the real `patch`, on a source of a few files
and with stand-ins for the compiler's side of it: a `ninja` whose program
says what it was made from. So a build takes a tenth of a second, and what is
looked at is the order of events: what is built again, what is taken away,
and what is said when it cannot be done.
"""

import os
import pathlib
import shutil
import subprocess

import pytest

THIRD_PARTY = pathlib.Path(__file__).resolve().parent.parent / "third-party"

# What the scripts themselves use; whatever else they need is a stand-in.
TOOLS = "sh cat chmod cksum cmp cp cut dirname env flock grep head ls mkdir mv patch rm sed sort tail tar tr".split()
needs_patch = pytest.mark.skipif(shutil.which("patch") is None, reason="no patch on this machine")

# (The program to make is the last thing that it is told.)
NINJA = """#!/bin/sh
[ -z "$NINJA_SAYS" ] || { echo "$NINJA_SAYS"; exit 1; }
for program; do :; done
{
    echo "#!/bin/sh"
    echo "# $(cat ../src/hw/*/esp32.c ../src/hw/*/highball.c)"
    echo 'case $* in *-device*) echo highball-bridge ;; *-machine*) echo "esp32  one" ;; *) echo "a stand-in" ;; esac'
} >$program
chmod +x $program
"""
CONFIGURE = "#!/bin/sh\necho configured >>../src/times\n: >build.ninja\n"
PATCH = """--- a/hw/xtensa/esp32.c
+++ b/hw/xtensa/esp32.c
@@ -1 +1 @@
-the machine
+the machine, {}
"""


class Tree:
    """As much of the repository as one of the two scripts uses."""

    def __init__(self, top: pathlib.Path, name: str = "qemu-esp32") -> None:
        self.top = top
        self.third = top / "third-party"
        self.script = self.third / f"build-{name}.sh"
        self.out = top / "target" / name
        self.work = top / "target" / f"{name}-build"
        self.source = self.third / name
        files = {"configure": CONFIGURE, "VERSION": "1\n", "meson.build": ""}
        if name == "qemu-esp32":
            self.ours = top / "crates" / "highball-cosim" / "qemu" / "esp32"
            self.program = "qemu-system-xtensa"
            files |= {"hw/xtensa/meson.build": "", "hw/xtensa/esp32.c": "the machine\n"}
            files |= {f"pc-bios/{rom}": rom for rom in ("esp32-v3-rom.bin", "esp32-v3-rom-app.bin")}
            for library in ("keycodemapdb", "berkeley-softfloat-3", "berkeley-testfloat-3"):
                files[f"subprojects/{library}.wrap"] = "[wrap-git]\nrevision = 1\npatch_directory = over\n"
                self.write(self.third / "qemu" / "subprojects" / f"{library}.wrap", "[wrap-git]\nrevision = 1\n")
                for file in ("README", "meson.build"):
                    self.write(self.third / "qemu" / "subprojects" / library / file, "")
            files["subprojects/packagefiles/over/COPYING"] = "laid over it"
            self.version = self.third / "QEMU_ESP32_VERSION"
            self.write(self.ours / "0001-a-change.patch", PATCH.format("changed"))
        else:
            self.ours = top / "crates" / "highball-cosim" / "qemu"
            self.program = "qemu-system-aarch64"
            files |= {"hw/arm/esp32.c": "the machine\n", "hw/misc/meson.build": ""}
            files |= {"subprojects/dtc.wrap": "", "python/wheels/one.whl": ""}
            self.write(self.third / "dtc" / "meson.build", "")
            self.write(self.third / "python-wheels" / "another.whl", "")
            self.version = self.third / "QEMU_VERSION"
        for file, text in files.items():
            self.write(self.source / file, text)
        (self.source / "configure").chmod(0o755)
        self.write(self.version, "qemu 1 a stand-in\n")
        self.write(self.ours / "bridge.c", "the bridge\n")
        shutil.copy(THIRD_PARTY / self.script.name, self.script)
        # A PATH with these and no others in it: what a machine has is not to
        # make a difference.
        self.bin = top / "bin"
        self.bin.mkdir()
        for tool in TOOLS:
            if found := shutil.which(tool):
                (self.bin / tool).symlink_to(found)
        stand_ins = {"ninja": NINJA} | dict.fromkeys(("cc", "pkg-config", "python3"), "#!/bin/sh\n")
        for tool, text in stand_ins.items():
            self.stand_in(tool, text)

    @staticmethod
    def write(path: pathlib.Path, text: str) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def stand_in(self, tool: str, text: str) -> None:
        # (Not into the machine's own, which may be what is there: a link.)
        (self.bin / tool).unlink(missing_ok=True)
        self.write(self.bin / tool, text)
        (self.bin / tool).chmod(0o755)

    def build(self, *args: str, cwd: pathlib.Path | None = None, **env: str) -> tuple[int, str]:
        run = subprocess.run(
            ["sh", str(self.script), *args],
            cwd=cwd or self.top,
            env={"PATH": str(self.bin), **env},
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            timeout=60,
        )
        return run.returncode, run.stdout

    def built(self, out: pathlib.Path | None = None) -> str | None:
        """What the program in OUT was made from, or None if there is none."""
        program = (out or self.out) / "bin" / self.program
        return program.read_text().splitlines()[1][2:] if program.exists() else None


@pytest.fixture
def tree(tmp_path) -> Tree:
    return Tree(tmp_path / "tree")


@pytest.fixture(params=["qemu-esp32", "qemu"])
def either(request, tmp_path) -> Tree:
    """The tree for the one script, and then for the other."""
    if request.param == "qemu-esp32" and shutil.which("patch") is None:
        pytest.skip("no patch on this machine")
    return Tree(tmp_path / "tree", request.param)


@needs_patch
def test_it_is_built_once_and_again_when_something_that_it_is_made_from_changes(tree):
    code, said = tree.build()
    assert code == 0 and said.splitlines()[-1] == f"built {tree.out}/bin/qemu-system-xtensa (a stand-in)"
    assert tree.built() == "the machine, changed"
    assert (tree.out / "share" / "qemu" / "esp32-v3-rom.bin").read_text() == "esp32-v3-rom.bin"
    assert (tree.work / "src" / "subprojects" / "keycodemapdb" / "COPYING").read_text() == "laid over it"
    code, said = tree.build()
    assert code == 0 and said.startswith("there is nothing to do: ")

    # A patch that changes, one that goes, and the bridge. The copy that it is
    # built in goes along, and is configured only once.
    (tree.ours / "0001-a-change.patch").write_text(PATCH.format("changed again"))
    assert tree.build()[0] == 0
    assert tree.built() == "the machine, changed again"
    (tree.ours / "0001-a-change.patch").unlink()
    assert tree.build()[0] == 0
    assert tree.built() == "the machine"
    (tree.ours / "bridge.c").write_text("another bridge\n")
    assert tree.build()[0] == 0
    assert "another bridge" in (tree.out / "bin" / "qemu-system-xtensa").read_text()
    assert (tree.work / "src" / "times").read_text() == "configured\n"
    # The vendored source has nothing of all this in it.
    assert (tree.third / "qemu-esp32" / "hw" / "xtensa" / "esp32.c").read_text() == "the machine\n"

    # Another program in its place is not taken for it. Deleting what it was
    # built in does no harm.
    (tree.out / "bin" / "qemu-system-xtensa").write_text("#!/bin/sh\n# highball-bridge of somebody else\n")
    shutil.rmtree(tree.work)
    code, said = tree.build()
    assert code == 0 and "== took away" in said and "== copying the source" in said
    assert tree.built() == "the machine"
    assert tree.build()[1].startswith("there is nothing to do: ")


TROUBLES = ["the build fails", "the build ends", "a patch does not apply", "a tool is missing", "no place to build it"]


@needs_patch
@pytest.mark.parametrize("trouble", TROUBLES)
def test_a_program_that_is_out_of_date_is_gone_also_when_there_is_no_other(tree, trouble):
    assert tree.build()[0] == 0
    (tree.ours / "bridge.c").write_text("another bridge\n")
    (tree.ours / "0001-a-change.patch").write_text(PATCH.format("changed again"))
    args, env = [], {}
    if trouble == "the build fails":
        expected = "hw/xtensa/esp32.c:1: error: as asked"
        env = {"NINJA_SAYS": expected}
    elif trouble == "the build ends":
        expected = "Killed"
        env = {"NINJA_SAYS": expected}
    elif trouble == "a patch does not apply":
        (tree.ours / "0002-another.patch").write_text(PATCH.format("changed by another"))
        expected = "0002-another.patch does not apply to the QEMU in"
    elif trouble == "a tool is missing":
        (tree.bin / "ninja").unlink()
        expected = "for want of: ninja\n"
    else:
        (tree.top / "file").write_text("")
        args, expected = [str(tree.top / "file"), str(tree.out)], "file"
    code, said = tree.build(*args, **env)
    assert code != 0 and expected in said, said
    assert tree.built() is None and not (tree.out / "bin" / "qemu-system-xtensa.made-from").exists()
    # And nothing has to be cleared away before it can be built.
    (tree.ours / "0002-another.patch").unlink(missing_ok=True)
    tree.stand_in("ninja", NINJA)
    assert tree.build()[0] == 0
    assert tree.built() == "the machine, changed again"


def test_all_that_is_missing_is_said_at_once_and_before_anything_is_begun(tree):
    for tool in ("ninja", "cc"):
        (tree.bin / tool).unlink()
    # A Python that is too old says so when it is asked; no pkg-config finds
    # a library that is not there.
    for tool in ("python3", "pkg-config"):
        tree.stand_in(tool, "#!/bin/sh\nexit 1\n")
    code, said = tree.build()
    assert code == 1 and said.count("\n") == 1
    wanted = said.partition("for want of: ")[2]
    assert wanted.startswith("cc ninja")
    for missing in ("python3(3.8 or newer, which PYTHON may name)", "glib-2.0(headers)", "libgcrypt(headers)"):
        assert missing in wanted
    assert not tree.out.exists() and not (tree.work / "src").exists()
    # The one that PYTHON names will do.
    tree.stand_in("another-python", "#!/bin/sh\n")
    assert "python3" not in tree.build(PYTHON="another-python")[1]


@needs_patch
def test_it_is_built_where_it_is_told_and_not_where_qemu_cannot_be(tree):
    here = tree.top / "some where"
    here.mkdir()
    # QEMU's own build takes no directory with a space or a colon in it...
    for work in ("work", str(tree.top / "a:b")):
        code, said = tree.build(work, "out", cwd=here)
        assert code == 1 and "its own build takes no directory with a space or a colon in its path" in said
        assert tree.built(here / "out") is None
    # ...and what counts is where a link leads to...
    (tree.top / "to-there").symlink_to(here)
    assert "takes no directory with a space" in tree.build("to-there/new", cwd=tree.top)[1]
    (here / "a link").symlink_to(tree.top)
    assert tree.build("a link/work", "out", cwd=here)[0] == 0
    assert tree.built(here / "out") == "the machine, changed"
    # ...and what comes of it can be put into any. Both are relative to where
    # the script is started.
    code, said = tree.build("work", str(here / "another"), cwd=tree.top)
    assert code == 0 and (tree.top / "work" / "src" / "configure").is_file()
    assert tree.built(here / "another") == "the machine, changed"
    assert tree.built() is None


def test_nothing_is_deleted_in_a_directory_that_is_not_the_scripts_own(either):
    for name in ("src/mine.c", "build/mine.o", "mine"):
        mine = either.top / "home" / name
        either.write(mine, "mine")
        before = sorted(either.top.rglob("home/**/*"))
        code, said = either.build("home", str(either.out))
        assert code == 1 and "there is something there that this script does not know for its own" in said
        assert sorted(either.top.rglob("home/**/*")) == before and mine.read_text() == "mine"
        assert either.built() is None
        shutil.rmtree(either.top / "home")
    # One that is empty will do, and one that it has built in before, also if
    # it got no further than to begin.
    (either.top / "home").mkdir()
    code, said = either.build("home", str(either.out))
    assert code == 0 and either.built() is not None
    assert f"{either.top}/home/src and {either.top}/home/build, which it was built in, can be deleted\n" in said
    for gone in ("home/src", "home/build", "target"):
        shutil.rmtree(either.top / gone)
    either.write(either.top / "home" / "src" / "configure", "half a copy")
    assert either.build("home", str(either.out))[0] == 0
    assert either.built() is not None
    # So will one from before there was a file to know it by. What is in it
    # serves on.
    (either.top / "home" / ".highball-work").unlink()
    (either.ours / "bridge.c").write_text("another bridge\n")
    code, said = either.build("home", str(either.out))
    assert code == 0 and "== copying the source" not in said
    assert "another bridge" in (either.out / "bin" / either.program).read_text()


def test_what_has_been_built_is_not_built_again_wherever_that_was(either):
    # Which is how cargo hears of what was built by hand.
    assert either.build("elsewhere", str(either.out))[0] == 0
    shutil.rmtree(either.top / "elsewhere")
    (either.bin / "ninja").unlink()
    code, said = either.build(str(either.work), str(either.out))
    assert code == 0 and said.startswith("there is nothing to do: ")
    assert not (either.work / "src").exists()
    # But it is, for each of the things that it was made from, and if it is
    # not what was made of them.
    shutil.copytree(either.out, either.top / "built")
    for file in (either.ours / "bridge.c", either.version, either.script, either.out / "bin" / either.program):
        text = file.read_text()
        file.write_text(text.replace("--enable-tcg", "--enable-tcg --enable-more").replace("a stand-in", "another"))
        if file.read_text() == text:
            file.write_text("another bridge\n")
        code, said = either.build(str(either.work), str(either.out))
        assert code == 1 and "for want of: ninja\n" in said, file
        file.write_text(text)
        shutil.rmtree(either.out)
        shutil.copytree(either.top / "built", either.out)
        assert either.build(str(either.work), str(either.out))[0] == 0


def test_what_changes_while_it_is_built_is_built_the_next_time(either):
    changes = [either.ours / "bridge.c", either.version]
    if either.program == "qemu-system-aarch64":
        changes.append(either.script)  # (of the other script only the options count)
    for file in changes:
        either.stand_in("ninja", NINJA + f"grep -q meanwhile '{file}' || echo '# meanwhile' >>'{file}'\n")
        shutil.rmtree(either.out, ignore_errors=True)
        assert either.build()[0] == 0
        assert "meanwhile" in file.read_text()
        code, said = either.build()
        assert code == 0 and "== building" in said, file
        assert either.build()[1].startswith("there is nothing to do: "), file
    assert "# meanwhile" in (either.out / "bin" / either.program).read_text()


def test_what_a_link_leads_to_is_left_as_it_is(either):
    # One that stands where the copy of the source is to go.
    mine = either.top / "home" / "mine"
    either.write(mine, "mine")
    mine.chmod(0o444)
    either.write(either.work / ".highball-work", "")
    (either.work / "src").symlink_to(mine.parent)
    assert either.build()[0] == 0
    assert mine.read_text() == "mine" and mine.stat().st_mode & 0o777 == 0o444
    assert not (either.work / "src").is_symlink() and [*mine.parent.iterdir()] == [mine]


@needs_patch
@pytest.mark.skipif(shutil.which("flock") is None, reason="no flock on this machine")
def test_a_build_waits_for_another_that_begins_at_the_same_moment(tree):
    # It begins between two looks at the place that both are to build in: it
    # has its file there by the time that this one lists what is there. (The
    # stand-in for it holds the lock until it is told to go, or for some 20 s.)
    tree.work.mkdir(parents=True)
    mark, go = tree.work / ".highball-work", tree.top / "go"
    tree.stand_in(
        "ls",
        f"""#!/bin/sh
if [ ! -e "{mark}" ]; then
    exec 9>"{mark}"
    flock 9
    (n=0; until [ -e "{go}" ] || [ $n = 400 ]; do {shutil.which("sleep")} 0.05; n=$((n + 1)); done) >/dev/null 2>&1 &
    exec 9>&-
fi
exec {shutil.which("ls")} "$@"
""",
    )
    with subprocess.Popen(
        ["sh", str(tree.script)], cwd=tree.top, env={"PATH": str(tree.bin)}, stdout=subprocess.PIPE, text=True
    ) as run:
        try:
            assert run.stdout.readline() == f"== another build is at work in {tree.work}: waiting for it to end\n"
            assert not (tree.work / "src").exists()
        finally:
            go.touch()
        assert run.stdout.read().splitlines()[-1].startswith("built ")
    assert run.returncode == 0 and tree.built() == "the machine, changed"


def test_neither_a_compiler_of_two_words_nor_a_cdpath_is_in_the_way(either):
    # (With a CDPATH, cd says where it goes: also where only the answer to
    # another question is wanted.)
    (either.bin / "cc").unlink()
    either.stand_in("cache", "#!/bin/sh\n")
    code, said = either.build(CC="a-compiler -m64")
    assert code == 1 and "for want of: a-compiler\n" in said
    env = {"CC": "cache a-compiler", "CDPATH": str(either.top)}
    either.script = either.script.relative_to(either.top)
    code, said = either.build("target/work", "target/out", **env)
    assert code == 0, said
    assert either.built(either.top / "target" / "out") is not None


def test_a_source_that_nobody_may_write_to_is_enough(either):
    files = [path for top in (either.third, either.top / "crates") for path in (top, *top.rglob("*"))]
    try:
        for path in files:
            path.chmod(path.stat().st_mode & 0o555)
        # (Also after a copy that was cut short, as by a disk that is full.)
        tar = (either.bin / "tar").readlink()
        either.stand_in("tar", f'#!/bin/sh\n{tar} "$@"\n[ "$1" = -cf ]\n')
        assert either.build()[0] != 0 and (either.work / "src" / "configure").is_file()
        (either.bin / "tar").unlink()
        (either.bin / "tar").symlink_to(tar)
        code, said = either.build()
        assert code == 0, said
        copy = [path for path in (either.work / "src").rglob("*") if path.is_dir()]
        assert copy and all(os.access(path, os.W_OK) for path in copy)
    finally:
        for path in files:
            path.chmod(path.stat().st_mode | 0o200)
    # And another bridge goes into the same copy.
    (either.ours / "bridge.c").write_text("another bridge\n")
    (either.ours / "bridge.c").chmod(0o444)
    assert either.build()[0] == 0
    assert "another bridge" in (either.out / "bin" / either.program).read_text()
    # And when there is another source, the copy of this one can go.
    either.version.write_text("qemu 2 another stand-in\n")
    code, said = either.build()
    assert code == 0 and "== copying the source (qemu 2)" in said
