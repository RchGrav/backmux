"""Build both profiles in a temporary copy and verify the selected binaries and local shim."""
import argparse
import gzip
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

PROGRAMS = ("backmux", "backmux-dynamic", "backmux-test", "backmux-shim")


def copy_checkout(source, tree):
    for root in (Path("."), Path("crates/libth")):
        names = subprocess.check_output(
            ["git", "ls-files", "-co", "--exclude-standard", "-z"], cwd=source / root)
        for raw in names.strip(b"\0").split(b"\0"):
            name = root / os.fsdecode(raw)
            path = source / name
            if path.is_file() or path.is_symlink():
                (tree / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(path, tree / name, follow_symlinks=False)


def digest(blob):
    return hashlib.sha256(blob).hexdigest()


def verify(tree, size, other_shim):
    profile = Path("profiles/size") if size else Path(".")
    shim, = (tree / "gen" / profile / "shim").glob("*.gz")
    blob = shim.read_bytes()
    stripped = tree / "stripped"
    subprocess.run(["strip", "-o", stripped, tree / "backmux-shim"], check=True)
    assert gzip.decompress(blob) == stripped.read_bytes(), "The compressed shim differs from the selected shim."
    hashes = {"embedded": digest(blob)}
    for program in PROGRAMS:
        exe = (tree / program).read_bytes()
        cached = tree / "obj" / profile / "bin" / program
        assert exe == cached.read_bytes(), f"Wrong cached executable for {program}"
        if program != "backmux-shim":
            assert exe.count(blob) == 1, f"Expected one copy of the local shim in {program}"
            assert not other_shim or other_shim not in exe, f"Found the other profile's shim in {program}"
        hashes[program] = digest(exe)
    return blob, hashes


def check(tree, jobs):
    # Count compiler and linker invocations without counting target detection.
    compiler = tree / "compiler"
    compiler.write_text("""#!/bin/sh
if [ "$1" != -dumpmachine ]; then printf '%s\\n' "$*" >> "$(dirname "$0")/commands"; fi
exec cc "$@"
""")
    compiler.chmod(0o755)
    cargo = tree / "cargo-wrapper"
    cargo.write_text("""#!/bin/sh
printf 'cargo %s\\n' "$*" >> "$(dirname "$0")/commands"
exec cargo "$@"
""")
    cargo.chmod(0o755)
    results = {}
    other = None
    for size in (0, 1, 0, 1, 0):
        commands = tree / "commands"
        commands.write_text("")
        subprocess.run(["make", "-s", f"-j{jobs}", f"RELEASE_SIZE={size}", f"CC={compiler.resolve()}",
                        f"CARGO={cargo.resolve()}", *PROGRAMS], check=True, cwd=tree)
        other, hashes = verify(tree, size, other)
        print("compact" if size else "default", hashes, flush=True)
        if size in results:
            assert hashes == results[size], "A cached binary changed on selection."
            assert not commands.stat().st_size, commands.read_text()
        results[size] = hashes
    for name in results[0]:
        assert results[0][name] != results[1][name], f"Identical {name} across profiles"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("-j", type=int, default=2)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        target = Path(work)
        copy_checkout(Path(__file__).resolve().parents[1], target)
        check(target, args.j)
