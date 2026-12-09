# Releasing the CE crates

The CE crates are published to our own static Cargo registry, not
crates.io. It is a plain sparse index served by GitHub Pages from the
`registry` branch:

    https://qrcrate.artisanstudio.net/index/

Anyone can read it (the code is AGPL and public anyway); only this repo's
release workflow writes to it.

## Cutting a release

1. Bump `version` in `[workspace.package]` **and** the `version = "..."` of
   every internal entry in `[workspace.dependencies]` (root `Cargo.toml`).
   All crates share one version.
2. Commit and merge that, then tag **the commit that has the bump** and push
   the tag: `git tag v0.2.0 && git push origin v0.2.0`. The workflow refuses a
   tag whose name differs from the workspace version, or any internal
   dependency still on an older version. Tags must be plain `vX.Y.Z`.
3. `.github/workflows/release.yml` tests, runs `cargo package --workspace`,
   adds the crates with `scripts/registry.py`, and pushes the `registry`
   branch. Pages serves it a minute or so later.

A published version never changes: re-tagging with different contents
fails the workflow. Ship a new version instead.

What is published: everything with `publish.workspace = true`. Not
published: `qr-mod-hello` (reference module) and `qr-import` (one-off
PHP importer), which have `publish = false`.

## One-time setup

- **Pages:** Settings -> Pages -> Build and deployment -> Source: *Deploy
  from a branch*, branch `registry`, folder `/ (root)`. The branch appears
  after the first release.
- **Custom domain:** `qrcrate.artisanstudio.net`, set on the same page
  (Pages commits a `CNAME` file to the `registry` branch; the publish
  script leaves it alone). The github.io address redirects to it. To move
  it, change `REGISTRY_URL` in the workflow and the index URL in
  `.cargo/config.toml` here and in every consumer; `index/config.json`
  (which embeds the download URL) is rewritten on the next release.

## Consuming (e.g. the hosted edition)

`.cargo/config.toml`:

```toml
[registries.artisan]
index = "sparse+https://qrcrate.artisanstudio.net/index/"
```

`Cargo.toml`:

```toml
qr-core = { version = "0.1", registry = "artisan" }
qr-web  = { version = "0.1", registry = "artisan" }
```

## Checking a release locally

```sh
cargo package --workspace
python3 scripts/registry.py /tmp/site http://127.0.0.1:8765 target/package/*.crate
(cd /tmp/site && python3 -m http.server 8765)
# then point a scratch crate at sparse+http://127.0.0.1:8765/index/
```
