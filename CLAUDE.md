# mailgate — notes for agents

What it is: README.md. Principles: `.specify/memory/constitution.md`; read it
before changing behaviour, above all principle II (the core knows no
technology). How the parts fit: `docu/architecture.md`.

## Rules

- Documentation, UI text and comments in English; Mermaid where a diagram
  helps.
- Commit and push only when Jean says so. Creating the repo, CI secrets and
  deployments follow the playbooks in `E:\code\context` and need Jean's word
  each.
- Features go through Spec Kit: `/speckit-specify`, `/speckit-plan`,
  `/speckit-tasks`, `/speckit-implement`.
- No secrets in the repo.
- Every input field gets the no-fill attributes (`webui/src/lib/no-fill.ts`).
- SvelteKit 3 or newer, never 2. Look up the newest major version before
  adding a dependency; exceptions go into `docu/versions.md`.
- If the architecture test fails, move the code. Do not widen the test.
- A rule belongs into the aggregate, not into a handler and not into SQL. A
  port method is named after what the module needs, not one per screen.
- Generated code (`webui/src/lib/gen`, `backend/crates/api/mailgate.binpb`)
  is never edited; `npm run gen` writes it.
- SQL stays in the `pg` files, with bound parameters only.
- After `npx shadcn-svelte add`, compare `git diff webui/package.json`: the
  tool writes older versions.
- Vulnerabilities and updates: skill `deps-update`, `docu/updates.md`.

## Checks before a commit

```sh
cd webui && npm run gen                       # changes nothing that is checked in
npm run check && npm test && npm run build
cd ../backend && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings
MAILGATE_TEST_REQUIRE_DB=1 cargo test --workspace && cargo build
cd ../webui && MAILGATE_BIN=../backend/target/debug/mailgate npm run test:api
node scripts/deps.mjs audit                   # from the root
```

They need `docker compose up -d db` (PostgreSQL on localhost:5438).
