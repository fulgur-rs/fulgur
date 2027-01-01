"""Exercise the workspace Ruby and Python extensions with one Japanese document."""

import importlib.machinery
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
FONT = ROOT / "examples/.fonts/NotoSansJP-Regular.otf"
LINES = ("春の朝に花が咲く。", "小鳥が空を飛んだ。")
RUBY = """
require "fulgur"
assets = Fulgur::AssetBundle.new
assets.add_font_file(ARGV[0])
engine = Fulgur::Engine.new(assets: assets)
html = File.read("input.html", encoding: "UTF-8")
File.binwrite("ruby.pdf", engine.render_html(html).to_s)
engine.render_html_to_file(html, "ruby-file.pdf")
"""
PYTHON = """
from pathlib import Path
from pyfulgur import AssetBundle, Engine
import sys
assets = AssetBundle()
assets.add_font_file(sys.argv[1])
engine = Engine(assets=assets)
html = Path("input.html").read_text(encoding="utf-8")
Path("python.pdf").write_bytes(engine.render_html(html))
engine.render_html_to_file(html, "python-file.pdf")
"""


def extensions():
    # Read Cargo's paths so custom target directories and profiles work.
    found = {}
    for line in sys.stdin:
        event = json.loads(line)
        if event["reason"] != "compiler-artifact":
            continue
        target = event["target"]
        if "cdylib" not in target["crate_types"]:
            continue
        for name in event["filenames"]:
            if Path(name).suffix in (".so", ".dylib", ".dll"):
                found[target["name"]] = name
    return found


def check(directory):
    libs = extensions()
    ruby_ext = subprocess.check_output(
        ["ruby", "-rrbconfig", "-e", 'print RbConfig::CONFIG["DLEXT"]'], text=True
    )
    # A local rake or maturin build can leave versioned modules next
    # to the sources. Never load those instead of the Cargo artifacts.
    skip_binaries = shutil.ignore_patterns("*.bundle", "*.so", "*.pyd", "*.dll", "__pycache__")
    shutil.copytree(ROOT / "crates/fulgur-ruby/lib", directory / "lib", ignore=skip_binaries)
    shutil.copyfile(libs["fulgur"], directory / f"lib/fulgur/fulgur.{ruby_ext}")
    shutil.copytree(
        ROOT / "crates/pyfulgur/python/pyfulgur", directory / "pyfulgur", ignore=skip_binaries
    )
    suffix = importlib.machinery.EXTENSION_SUFFIXES[0]
    shutil.copyfile(libs["pyfulgur"], directory / f"pyfulgur/pyfulgur{suffix}")
    html = """<!doctype html><meta charset="utf-8">
        <style>body { font-family: "Noto Sans JP" } p+p { break-before:page }</style>"""
    html += "".join(f"<p>{line}</p>" for line in LINES)
    (directory / "input.html").write_text(html, encoding="utf-8")
    subprocess.run(["ruby", "-Ilib", "-e", RUBY, FONT], cwd=directory, check=True)
    subprocess.run([sys.executable, "-E", "-c", PYTHON, FONT], cwd=directory, check=True)

    reference = directory / "ruby.pdf"
    expected = reference.read_bytes()
    for name in ("ruby-file.pdf", "python.pdf", "python-file.pdf"):
        if (directory / name).read_bytes() != expected:
            raise ValueError(f"{name} differs from Ruby in-memory output")
    subprocess.run(["qpdf", "--suppress-recovery", "--check", reference], check=True)
    text = subprocess.check_output(["pdftotext", "-enc", "UTF-8", reference, "-"])
    pages = text.decode().removesuffix("\f").split("\f")
    if [page.strip() for page in pages] != list(LINES):
        raise ValueError(f"unexpected Japanese page text: {pages!r}")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp))
