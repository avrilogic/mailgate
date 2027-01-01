# Versions

Rule: every dependency is on its newest major version. This page lists the
exceptions and choices that look odd, with the reason. Last checked on
2027-01-01 with `node scripts/deps.mjs outdated` and `audit`.

## Not the newest

| What | Here | Newest | Why | Until |
|---|---|---|---|---|
| TypeScript | 6 | 7.0 | SvelteKit 3.5.2 declares `typescript: ^6.0.0 \|\| ^7.1.0`; 7.0 is left out (`npm view @sveltejs/kit peerDependencies`) | TypeScript 7.1 |

## Looks odd

| What | Why |
|---|---|
| `overrides.runed` in `webui/package.json` | `bits-ui` 2.24 brings `runed` 0.35, whose optional peer is SvelteKit 2. npm would install SvelteKit 2 next to 3, with its known vulnerabilities. The override gives it ours |
| `connectrpc` 0.10 and `buffa` 0.9 | They go together: `connectrpc` needs exactly this `buffa` |
| `time`, not `chrono` | `chrono` is unmaintained (RUSTSEC-2026-0543, September 2026) |
| TLS on `aws-lc-rs`, not `ring` | rustls deprecated its `ring` provider in 0.23.48 because it has no post-quantum key exchange. Building `aws-lc` needs a C compiler, but no cmake or nasm any more |
| `mailgate.binpb` is checked in | The Rust build then needs neither buf nor protoc, in the image as little as on a PC |
