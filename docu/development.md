# Development

Needs Node from 24 on and Docker for PostgreSQL.
Rust: 1.99 or newer (`rustup update`) and a C compiler for `aws-lc`. On
Windows that means the MSVC toolchain, once per checkout, in `backend/`:
`rustup override set stable-x86_64-pc-windows-msvc`.

## Run it

```sh
docker compose up -d db          # PostgreSQL on localhost:5438
cd webui && npm ci && cd ..
```

Settings for development, as a file `.env` (ignored by git) or in the shell:

```sh
MAILGATE_DATABASE_URL=postgres://mailgate:mailgate@localhost:5438/mailgate?sslmode=disable
MAILGATE_COOKIE_SECURE=false
MAILGATE_PUBLIC_URL=http://localhost:8840
MAILGATE_SECRET_KEY_FILE=../.secrets/key     # head -c 32 /dev/urandom > .secrets/key
```

Claude Code can use the local instance: `claude mcp add --transport http
mailgate-dev http://localhost:8840/mcp`. On Jean's PC the firewall (rwfc)
blocks outgoing connections of new programs: a mail server or the
Thunderbird lookup needs a rule for `mailgate.exe` (15.12.2026).

```sh
cd backend
cargo run -- create-admin --email me@example.test --name Me
cargo run -- serve                # API on :8840
```

```sh
cd webui
npm run dev                      # web app on :5173, forwards the API to :8840
```

For the whole thing in one binary build the web app first and copy
`webui/build/` into the folder the backend embeds:
`backend/crates/server/dist/`.
The `Dockerfile` does the same.

## Tests

| What | Command | Needs |
|---|---|---|
| rules, stores, adapters, architecture | `cargo test --workspace` in `backend/` | the database; without it the store tests are skipped, with `MAILGATE_TEST_REQUIRE_DB=1` they fail |
| web app: view logic, themes, no-fill | `npm test` in `webui/` | nothing |
| user stories through the contract | `npm run test:api` in `webui/` | the database and `MAILGATE_BIN`, the built backend |

Tests use the database `mailgate_test`. Each store test gets a schema of its
own. The API tests start the backend themselves on free ports, where a test
needs its own settings in a schema of its own, and add a new admin for every
run. `tests/api/mailserver.ts` is a mail server on this machine for them, with
IMAP, SMTP and a certificate of its own, so no test reaches a real one:

```sh
cd webui
MAILGATE_BIN=../backend/target/debug/mailgate npm run test:api
```

## Generated code

`npm run gen` in `webui/` writes all of it (`scripts/gen.mjs`). Check in what
it changes; CI compares.

- **The contract:** `proto/` is the source; buf comes with the web app's
  packages.
  The Rust build makes its types from `backend/crates/api/mailgate.binpb` and
  needs neither buf nor protoc.

## Themes

`webui/src/themes.css` holds six themes, each light and dark: zinc, petrol,
violet, forest, tabletop, blue. `data-theme` on `<html>` picks one, the class
`dark` its dark side; the palette button in the header sets both and the
browser remembers it. `/themes` shows every component and all themes next to
each other.

- **Another default:** `defaultTheme` in `webui/src/lib/themes.ts` and
  `data-theme` in `webui/src/app.html`. A test checks that they agree.
- **A new theme:** two blocks in `themes.css` with what differs from zinc, one
  line in `themes.ts`. The test demands a contrast of 4.5 for every text.
- **Only one theme:** remove `ThemePicker` from the layout.

## shadcn-svelte components

`npx shadcn-svelte add <name>` in `webui/`. Afterwards compare
`git diff package.json`: the tool writes the versions it knows and has put
`tailwind-variants` back to 3 before. A component with a field of its own
needs the no-fill attributes; the test says so.
