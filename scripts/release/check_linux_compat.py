#!/usr/bin/env python3
"""Reject Linux GNU binaries that would not start on supported systems.

The build runner decides both limits. A binary linked on a newer Ubuntu can
require that release's glibc, and its startup objects can mark the binary as
needing a newer CPU, although nothing in Fulgur asks for either.

This reads what the binary declares, which is what the loader enforces. It
does not look for newer CPU instructions that the binary does not declare.
"""

import os
import re
import subprocess
import sys

# glibc of ubuntu-22.04, which builds the GNU binaries in release.yml.
MAX_GLIBC = (2, 35)


def problems(version_info: str, notes: str) -> list[str]:
    """Check the output of `readelf --version-info` and `readelf --notes`."""
    found = {
        tuple(int(part) for part in version.split("."))
        for version in re.findall(r"\bGLIBC_(\d+(?:\.\d+)+)", version_info)
    }
    if not found:
        return ["no glibc version requirements found; is this a GNU binary?"]

    result = []
    newest = max(found)
    if newest > MAX_GLIBC:
        result.append(
            f"requires glibc {'.'.join(map(str, newest))}, "
            f"but the limit is {'.'.join(map(str, MAX_GLIBC))}"
        )
    # Only "needed" stops the loader. "used" is informational.
    for line in re.findall(r"x86 ISA needed:(.*)", notes):
        levels = {level.strip() for level in line.split(",")}
        extra = sorted(levels - {"x86-64-baseline"})
        if extra:
            result.append(f"requires a CPU with {', '.join(extra)}")
    return result


def readelf(option: str, binary: str) -> str:
    return subprocess.run(
        ["readelf", "--wide", option, binary],
        check=True,
        stdout=subprocess.PIPE,
        text=True,
        env={**os.environ, "LC_ALL": "C"},
    ).stdout


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} BINARY", file=sys.stderr)
        return 2
    binary = sys.argv[1]
    found = problems(readelf("--version-info", binary), readelf("--notes", binary))
    for problem in found:
        print(f"::error::{binary} {problem}")
    if not found:
        print(f"{binary} runs on glibc {'.'.join(map(str, MAX_GLIBC))} and later")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
