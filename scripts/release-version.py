#!/usr/bin/env python3
"""Keep every place that carries the release version in step.

  scripts/release-version.py set 0.1.3       # or v0.1.3
  scripts/release-version.py check v0.1.3    # what the release workflow runs

`set` rewrites [workspace.package] version and the version of every internal
crate in [workspace.dependencies] (the entries with registry = "artisan"),
refreshes Cargo.lock for the workspace crates only, then runs `check`.
`check` fails unless the workspace version, every internal dependency
requirement, and Cargo.lock all equal the given version. Needs cargo, python3.
"""
import json, re, subprocess, sys

ROOT_TOML = "Cargo.toml"
SEMVER = re.compile(r"^\d+\.\d+\.\d+$")


def parse(arg):
    v = arg[1:] if arg.startswith("v") else arg
    if not SEMVER.match(v):
        sys.exit(f"'{arg}' is not X.Y.Z (a tag like v0.1.1+new is not a release)")
    return v


def cmd_set(v):
    s = open(ROOT_TOML).read()
    s, n = re.subn(r'(\[workspace\.package\][^\[]*?\nversion\s*=\s*")[^"]+(")', rf"\g<1>{v}\2", s, count=1)
    if n != 1:
        sys.exit("could not find version in [workspace.package]")
    # internal deps: `name = { path = "...", version = "X", registry = "artisan" }`
    s, n = re.subn(
        r'(\{\s*path\s*=\s*"[^"]+",\s*version\s*=\s*")[^"]+(",\s*registry\s*=\s*"artisan")',
        rf"\g<1>{v}\2", s)
    print(f"updated workspace version and {n} internal dependencies to {v}")
    open(ROOT_TOML, "w").write(s)
    # Refresh Cargo.lock for our own crates only (no third-party upgrades).
    subprocess.run(["cargo", "update", "--workspace", "--offline"], check=True)
    cmd_check(v)


def cmd_check(v):
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        check=True, capture_output=True, text=True).stdout)
    ours = {p["name"] for p in meta["packages"]}
    bad = []
    for p in meta["packages"]:
        if p["name"] == "qr-core" and p["version"] != v:
            bad.append(f"workspace version is {p['version']}")
        if p.get("publish") == []:
            continue  # publish = false crates (hello, import) are never released
        if p["version"] != v:
            bad.append(f"{p['name']} is {p['version']}")
        for d in p["dependencies"]:
            if d["name"] in ours and d["req"] != f"^{v}":
                bad.append(f"{p['name']} requires {d['name']} {d['req']}")
    if bad:
        print(f"not at {v}:\n  " + "\n  ".join(sorted(set(bad))), file=sys.stderr)
        sys.exit(f"fix with: scripts/release-version.py set {v}, commit, then tag that commit")
    print(f"ok: everything is at {v}")


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in ("set", "check"):
        sys.exit(__doc__)
    {"set": cmd_set, "check": cmd_check}[sys.argv[1]](parse(sys.argv[2]))
