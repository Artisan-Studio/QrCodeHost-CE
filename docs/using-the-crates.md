# Using the crates

The crates are published to our own Cargo registry, not crates.io. It is a
static sparse index served from the same site as these docs. Anyone can
read it; only this repository's release workflow writes to it.

## Add the registry

In your project's `.cargo/config.toml`:

```toml
[registries.artisan]
index = "sparse+https://qrcrate.artisanstudio.net/index/"
```

Then depend on what you need, with `registry = "artisan"`:

```toml
[dependencies]
qr-core = { version = "0.1", registry = "artisan" }
qr-web  = { version = "0.1", registry = "artisan" }
qr-mod-qrcodes = { version = "0.1", registry = "artisan" }
```

All crates share one version number and are released together, so use the
same version for all of them. While the version is `0.x`, Cargo treats
`"0.1"` as "any 0.1.z": a minor bump (0.1 to 0.2) may break your build, a
patch bump should not.

## What is published

Everything except `qr-mod-hello` (the reference module) and `qr-import`
(the PHP importer). The [API reference](https://qrcrate.artisanstudio.net/api/)
lists the crates and documents each one. It is built from `master`, so it
can be slightly ahead of the latest release.

| To | Depend on |
|---|---|
| Implement a backend (repositories) | `qr-core`; dev-depend on it with `features = ["test-support"]` and run `qr_core::test_support::run_all` against your backend |
| Write a module | `qr-core` and `qr-web`; dev-depend on `qr-web` with `features = ["testing"]` for in-memory fakes of every repository ([Writing a module](architecture/writing-a-module.md)) |
| Build your own binary from the CE modules | the modules you want, `qr-web`, and a backend such as `qr-db-sqlite`. `qr-ce`'s library (`modules()`, `app_state()`, `migrate()`, `bootstrap()`) shows the whole wiring |

## Versions and releases

A published version never changes. New versions appear when a `vX.Y.Z`
tag is pushed; see [Releasing](releasing.md). To check what is available,
look at the index entry of a crate, for example
<https://qrcrate.artisanstudio.net/index/qr/-c/qr-core>.
