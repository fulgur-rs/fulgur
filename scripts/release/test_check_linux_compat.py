import pytest

from scripts.release.check_linux_compat import problems

BASELINE = "      Properties: x86 ISA needed: x86-64-baseline\n"


def versions(*names):
    return "".join(f"  0x0010:   Name: {n}  Flags: none  Version: 2\n" for n in names)


@pytest.mark.parametrize("notes", ["", BASELINE])
def test_accepts_supported_systems(notes):
    assert problems(versions("GLIBC_2.2.5", "GLIBC_2.4", "GLIBC_2.35"), notes) == []


@pytest.mark.parametrize("version", ["2.36", "2.43", "2.100", "3.0"])
def test_rejects_newer_glibc(version):
    # "2.4" and "2.9" sort after "2.36" as text, but are older versions.
    result = problems(versions("GLIBC_2.4", "GLIBC_2.9", f"GLIBC_{version}"), "")
    assert result == [f"requires glibc {version}, but the limit is 2.35"]


def test_rejects_newer_cpu():
    notes = "  Properties: x86 ISA needed: x86-64-baseline, x86-64-v2, x86-64-v3\n"
    assert problems(versions("GLIBC_2.17"), notes) == [
        "requires a CPU with x86-64-v2, x86-64-v3"
    ]


def test_ignores_isa_that_is_only_used():
    notes = "  Properties: x86 ISA used: x86-64-baseline, x86-64-v3\n"
    assert problems(versions("GLIBC_2.17"), notes) == []


def test_rejects_output_without_glibc():
    # A changed readelf format must not turn the check into a no-op.
    assert problems("", BASELINE)
