#!/usr/bin/env python3
"""Add packaged crates to the static Cargo registry (sparse index).

    python3 scripts/registry.py SITE_DIR BASE_URL target/package/*.crate

SITE_DIR is a checkout of the `registry` branch, served as-is by GitHub
Pages. BASE_URL is where SITE_DIR is served from (no trailing slash).
Crates whose manifest says `publish = false` are skipped. Publishing is
append-only: re-adding an existing version is a no-op when the bytes match
and an error when they don't (a released version never changes).

Layout (https://doc.rust-lang.org/cargo/reference/registry-index.html):
    index/config.json          {"dl": ".../crates/{crate}/{crate}-{version}.crate"}
    index/<prefix>/<name>      one JSON line per version
    crates/<name>/<name>-<version>.crate
"""

import hashlib
import json
import shutil
import sys
import tarfile
import tomllib
from pathlib import Path

CRATES_IO = "https://github.com/rust-lang/crates.io-index"


def index_path(name: str) -> str:
    n = name.lower()
    if len(n) <= 2:
        return f"{len(n)}/{n}"
    if len(n) == 3:
        return f"3/{n[0]}/{n}"
    return f"{n[:2]}/{n[2:4]}/{n}"


def read_manifest(crate: Path) -> dict:
    """The normalized Cargo.toml that `cargo package` wrote into the .crate."""
    with tarfile.open(crate, "r:gz") as tar:
        for m in tar.getmembers():
            parts = m.name.split("/")
            if len(parts) == 2 and parts[1] == "Cargo.toml":
                return tomllib.loads(tar.extractfile(m).read().decode())
    raise SystemExit(f"{crate}: no Cargo.toml inside")


def deps_of(manifest: dict) -> list:
    out = []

    def add(table: dict, kind: str, target):
        for key, spec in (table or {}).items():
            if isinstance(spec, str):
                spec = {"version": spec}
            if "version" not in spec:
                raise SystemExit(f"dependency {key} has no version (path-only?)")
            out.append(
                {
                    "name": key,
                    "req": spec["version"],
                    "features": spec.get("features", []),
                    "optional": spec.get("optional", False),
                    "default_features": spec.get(
                        "default-features", spec.get("default_features", True)
                    ),
                    "target": target,
                    "kind": kind,
                    # Same registry => null; anything else came from crates.io.
                    "registry": None if "registry-index" in spec else CRATES_IO,
                    **({"package": spec["package"]} if "package" in spec else {}),
                }
            )

    def section(tbl: dict, target):
        add(tbl.get("dependencies"), "normal", target)
        add(tbl.get("build-dependencies"), "build", target)
        # dev-dependencies are irrelevant to dependents; cargo ignores them.

    section(manifest, None)
    for target, tbl in (manifest.get("target") or {}).items():
        section(tbl, target)
    return out


def main() -> None:
    if len(sys.argv) < 4:
        raise SystemExit(__doc__)
    site, base = Path(sys.argv[1]), sys.argv[2].rstrip("/")
    (site / "index").mkdir(parents=True, exist_ok=True)
    (site / ".nojekyll").touch()
    cfg = {"dl": f"{base}/crates/{{crate}}/{{crate}}-{{version}}.crate"}
    (site / "index" / "config.json").write_text(json.dumps(cfg) + "\n")

    for crate in map(Path, sys.argv[3:]):
        m = read_manifest(crate)
        pkg = m["package"]
        name, vers = pkg["name"], pkg["version"]
        if pkg.get("publish") is False:
            print(f"skip   {name} {vers} (publish = false)")
            continue
        data = crate.read_bytes()
        cksum = hashlib.sha256(data).hexdigest()

        idx = site / "index" / index_path(name)
        lines = idx.read_text().splitlines() if idx.exists() else []
        existing = [json.loads(l) for l in lines if l.strip()]
        same = [e for e in existing if e["vers"] == vers]
        if same:
            if same[0]["cksum"] != cksum:
                raise SystemExit(
                    f"{name} {vers} is already published with different contents; "
                    "bump the version instead"
                )
            print(f"exists {name} {vers}")
            continue

        features = m.get("features", {})
        entry = {
            "name": name,
            "vers": vers,
            "deps": deps_of(m),
            "cksum": cksum,
            "features": {},
            "features2": features,
            "yanked": False,
            "links": pkg.get("links"),
            "v": 2,
        }
        if "rust-version" in pkg:
            entry["rust_version"] = pkg["rust-version"]
        idx.parent.mkdir(parents=True, exist_ok=True)
        lines.append(json.dumps(entry, separators=(",", ":")))
        idx.write_text("\n".join(lines) + "\n")
        dest = site / "crates" / name / f"{name}-{vers}.crate"
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(crate, dest)
        print(f"added  {name} {vers}")


if __name__ == "__main__":
    main()
