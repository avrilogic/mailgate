# Versions

Rule: every dependency is on its newest major version. This page lists the
exceptions and choices that look odd, with the reason. Last checked on
2026-12-12 with `node scripts/deps.mjs outdated` and `audit`.

## Not the newest

| What | Here | Newest | Why | Until |
|---|---|---|---|---|
| `github.com/emersion/go-imap/v2` | v2.0.0-beta.10 | (same) | The only maintained IMAP library for Go; v2 is still tagged beta but released steadily (beta.10 on 2026-12-11). v1 is unmaintained | v2.0.0 |
| `github.com/SherClockHolmes/webpush-go` | v1.4.0 | (same) | Last release 2025-01; small and complete for VAPID and aes128gcm. If it breaks, the standard library has what an own implementation needs | — |
| TypeScript | 6 | 7.0 | SvelteKit 3.5.2 declares `typescript: ^6.0.0 \|\| ^7.1.0`; 7.0 is left out (`npm view @sveltejs/kit peerDependencies`) | TypeScript 7.1 |

## Looks odd

| What | Why |
|---|---|
| `overrides.runed` in `webui/package.json` | `bits-ui` 2.24 brings `runed` 0.35, whose optional peer is SvelteKit 2. npm would install SvelteKit 2 next to 3, with its known vulnerabilities. The override gives it ours |
| `connectrpc.com/connect/v2` | Version 2 (October 2026) has its own module path. `go list -m -u` never mentions it for someone on version 1; `scripts/deps.mjs outdated` asks for it |
| `uuid` without a package | Part of Go's standard library since 1.27 |
