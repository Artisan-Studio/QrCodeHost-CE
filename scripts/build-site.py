#!/usr/bin/env python3
"""Build the documentation half of https://qrcrate.artisanstudio.net/.

    python3 scripts/build-site.py OUT_DIR

Writes, into OUT_DIR (emptied first):

    index.html, assets/   the user guide, from documentation/
    docs/                 the developer docs, from docs/ (mdBook)
    api/                  rustdoc for every workspace crate except qr-import

The same Pages site also serves the crate registry (index/ and crates/ on
the `registry` branch, written by scripts/registry.py). This script never
writes those paths; .github/workflows/docs.yml copies OUT_DIR over the
registry branch and checks that too. Needs `mdbook` on PATH (or MDBOOK=path)
and cargo. See docs/releasing.md.
"""

import datetime
import html
import json
import os
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# Paths on the site owned by the registry. The docs must never touch them.
REGISTRY_PATHS = {"index", "crates", "CNAME", ".nojekyll"}
# Documented crates: everything except the one-off PHP importer.
EXCLUDE = ["qr-import"]


def run(*cmd: str) -> None:
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, cwd=ROOT, check=True)


def workspace_version() -> str:
    cargo = tomllib.loads((ROOT / "Cargo.toml").read_text())
    return cargo["workspace"]["package"]["version"]


def guide(out: Path, version: str) -> None:
    src = ROOT / "documentation"
    for item in src.iterdir():
        dest = out / item.name
        if item.is_dir():
            shutil.copytree(item, dest)
        else:
            shutil.copyfile(item, dest)
    page = out / "index.html"
    today = datetime.date.today().strftime("%d/%m/%Y")
    page.write_text(
        page.read_text().replace("{{VERSION}}", version).replace("{{DATE}}", today)
    )


def book(out: Path) -> None:
    mdbook = os.environ.get("MDBOOK", "mdbook")
    run(mdbook, "build", "docs", "--dest-dir", str(out / "docs"))
    # The book's src is docs/ itself, so mdBook copies its config along.
    (out / "docs" / "book.toml").unlink(missing_ok=True)
    # Folders whose pages are not in SUMMARY.md come out empty; drop them.
    for d in sorted((out / "docs").rglob("*"), reverse=True):
        if d.is_dir() and not any(d.iterdir()):
            d.rmdir()


def api(out: Path, version: str) -> None:
    # Start clean so crates documented by an earlier local run do not leak in.
    shutil.rmtree(ROOT / "target" / "doc", ignore_errors=True)
    run(
        "cargo", "doc", "--workspace", "--no-deps", "--locked",
        *[a for c in EXCLUDE for a in ("--exclude", c)],
    )
    shutil.copytree(ROOT / "target" / "doc", out / "api")
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
            cwd=ROOT, check=True, capture_output=True, text=True,
        ).stdout
    )
    rows = []
    for pkg in sorted(meta["packages"], key=lambda p: p["name"]):
        if pkg["name"] in EXCLUDE:
            continue
        lib = next(
            (t for t in pkg["targets"] if "lib" in t["kind"]), pkg["targets"][0]
        )
        crate_dir = lib["name"].replace("-", "_")
        if not (out / "api" / crate_dir / "index.html").exists():
            raise SystemExit(f"rustdoc wrote nothing for {pkg['name']}")
        published = pkg.get("publish") != []
        rows.append(
            f'<tr><td><a href="{crate_dir}/index.html">{html.escape(pkg["name"])}</a></td>'
            f'<td>{html.escape(pkg.get("description") or "")}</td>'
            f'<td>{"registry" if published else "not published"}</td></tr>'
        )
    (out / "api" / "index.html").write_text(API_INDEX.format(
        version=version, rows="\n".join(rows)))


API_INDEX = """<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>API reference: QrCodeHost CE {version}</title>
<link rel="stylesheet" href="../assets/style.css">
</head>
<body class="plain">
<main class="plain-main">
<p><a href="../">&larr; User guide</a> &middot; <a href="../docs/">Developer docs</a></p>
<h1>API reference</h1>
<p>Rustdoc for the QrCodeHost CE crates, built from <code>master</code>
(workspace version {version}). Crates marked <em>registry</em> are published
to the <a href="../#registry">artisan crate registry</a>; the documentation
of an exact release may differ slightly from <code>master</code>.</p>
<table>
<thead><tr><th>Crate</th><th>Description</th><th>Published</th></tr></thead>
<tbody>
{rows}
</tbody>
</table>
</main>
</body>
</html>
"""


def main() -> None:
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    out = Path(sys.argv[1]).resolve()
    if out == ROOT or ROOT.is_relative_to(out):
        raise SystemExit("refusing to empty the repository")
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    version = workspace_version()
    guide(out, version)
    book(out)
    api(out, version)
    clash = REGISTRY_PATHS & {p.name for p in out.iterdir()}
    if clash:
        raise SystemExit(f"site build wrote registry paths: {sorted(clash)}")
    print(f"site written to {out}")


if __name__ == "__main__":
    main()
