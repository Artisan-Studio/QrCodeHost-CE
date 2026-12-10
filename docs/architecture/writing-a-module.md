# Writing a module

A module is a crate that implements `qr_web::Module`. The smallest complete
example, tested and compiled with the workspace, is
[`modules/hello`](https://github.com/Artisan-Studio/QrCodeHost-CE/blob/master/modules/hello/src/lib.rs). Copy it.

## Steps

1. **Create the crate** `modules/<name>` depending on `qr-core` and
   `qr-web` (copy `modules/hello/Cargo.toml`), and add it to the workspace
   `members` and `[workspace.dependencies]`.
2. **Implement `Module`.** Only `name` and `routes` are required.

   | Need | Hook |
   |---|---|
   | Pages for logged-in users (CSRF-protected on POST) | `routes()` |
   | Pages anyone can reach (login, resolvers, webhooks) | `public_routes()` |
   | A sidebar link, optionally in a tree, optionally role-gated | `nav()` with `NavEntry::new(..).group(..).required_role(..)` |
   | Your own tables | `migrations()`: one SQL set per backend (`sqlite`, `postgres`), versions like `0001_init` |
   | Another module must exist first | `depends_on()` |
   | A service only some editions provide | `startup_check()` + `Ext<T>` in handlers |

3. **Write handlers** with extractors:
   - `PageContext`: the logged-in user, CSRF token and layout. `page.render(title, markup)` wraps your maud markup in the AdminLTE shell.
   - `AuthContext`: just the user and `TenantContext` (`auth.ctx`) for non-page handlers.
   - `State<AppState>`: core repositories (`state.qrcodes`, `state.users`, ...). **Always pass the `TenantContext`** to repository calls; that is what scopes data to the tenant and role.
   - `Ext<T>`: a service the binary registered.
   - Return `WebResult<T>`; `?` works on any `qr_core::Result`. Redirect with a message using `redirect_with_flash(path, FlashMessage::success(..))`.
4. **Compose it**: add `Box::new(MyModule::default())` to `modules()` in the binary (`qr-ce/src/lib.rs`, or the hosted binary). If it needs a service, register it in `AppState::ext` there.
5. **Test it** like `modules/hello/tests/compose.rs`: build with `qr_web::testing::app_state` (in-memory fakes), log in, hit the routes. Add a case for `validate` if you declared dependencies.

## Rules that keep modules cheap

- A module owns its routes, templates, migrations and nav, and nothing else. Changing core wiring to add a feature is a smell.
- Do not add a field to `AppState` for a feature; use `ext`.
- Never apply auth, CSRF or session logic yourself: put routes in the right group and the composer does it. In `public_routes()`, do not trust cookies.
- Names are forever: the module `name` prefixes migration ids (`hello:0001_init`), so renaming a shipped module is a data migration.
- Hosted-only modules live in the private repo and depend on the public crates, never the reverse.
