"""Check that git-only bindings can discover the last shared release."""

import tomllib
from pathlib import Path

import pytest


@pytest.mark.parametrize("name", ["fulgur-ruby", "fulgur-wasm", "pyfulgur"])
def test_binding_reads_shared_tag_without_creating_it(name):
    config = Path(__file__).resolve().parents[2] / "release-plz.toml"
    with config.open("rb") as source:
        settings = tomllib.load(source)
    packages = {p["name"]: settings["workspace"] | p for p in settings["package"]}
    binding = packages[name]
    assert binding["git_only"]
    assert binding["version_group"] == packages["fulgur"]["version_group"]
    assert binding["git_tag_name"] == packages["fulgur"]["git_tag_name"]
    assert not binding["git_tag_enable"]
    assert not binding["git_release_enable"]
    assert not binding["publish"]
