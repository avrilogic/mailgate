# Updates and vulnerabilities

```mermaid
flowchart LR
    N[audit.yml<br/>every night] -- finds something --> I[Issue in this repo]
    R[Renovate] -- security at once,<br/>the rest on Mondays --> P[Pull request]
    I & P --> A[Agent with the skill<br/>deps-update]
    A -- checks, short report --> J[Jean merges]
    J --> D[Image, rollout]
```

| | Finds | Where |
|---|---|---|
| `node scripts/deps.mjs audit` | known vulnerabilities, indirect packages too, and the standard library | `audit.yml` every night and on every change of a lock file; by hand |
| `node scripts/deps.mjs outdated` | direct dependencies that are not the newest, also new major versions | by hand |
| Renovate | new versions, as pull requests | `renovate.json`; meant to run in a repo of its own, `jean/renovate`. Not set up yet (2026-12-12); until then `outdated` by hand |

The nightly run keeps one issue, "Known vulnerabilities in dependencies". It
opens it, updates it and closes it once everything is clean.

Renovate compares with the OSV database only for direct packages. That is why
the nightly check exists as well.

A merge to `master` is rolled out at once. So Jean merges, not a machine.

## When something is found

Tell Claude Code: "fix the vulnerabilities". The skill
`.claude/skills/deps-update` knows the way from the finding to a tested
change. What cannot be updated yet is written down in
[versions.md](versions.md).

## From the first version

Until the end of 2026 the backend was written in Go. Its tables are the same,
and so are the calls, the sessions, the tokens of agents, the sealed passwords
and the keys. The change is a new image and nothing else:

- **The first start takes over** what the other one had done to the database
  (`take_over` in `server/src/db.rs`) and then applies what is new. The old
  list, `schema_migrations`, stays.
- **The way back is the old image.** It finds its list and its tables; what
  came since, it does not look at. Tried with a copy of a real database in
  both directions.
- `take_over` and the old table can go once nobody wants to go back.
