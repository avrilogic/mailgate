# Implementation Plan: Disable an account, and end what has ended

**Branch**: `claude/disable-accounts-c54515` | **Date**: 2026-12-24 | **Spec**: [spec.md](spec.md)

## Summary

`Account` becomes an aggregate with one state (active, disabled) and a
version. Ending means two things that do not depend on each other: the rows
are deleted in the transaction that disables, and every check of a session or
token asks for the account's state too. Calls that already run are checked
again every two seconds (`platform/recheck`) instead of being told: one
mechanism for every way to end, expiry included, without a register of
running calls.

## Technical Context

Go 1.27, PostgreSQL 19, SvelteKit 3; no new dependency. Migration
`0011_disabled.sql`: `accounts.version`, `accounts.disabled_at`.

## Design

| What | Where |
|---|---|
| Rules: only an admin, not the last active one, not twice | `account.Account.Disable`, `Enable` |
| One transaction: save the account, delete sessions, codes, tokens | `account.Store.EndAccess` |
| Decided on stale data → `aborted` | account version; number of active admins, counted again under a lock |
| A session starts only for the version of the account that was checked | `account.Store.StartSession` |
| Is the account active? Asked by `oauth` and `push` through their own port `Accounts` | `account.Service.Active` |
| Cut running calls | `recheck.Run`, used by `account/rpc` (sessions) and `platform/mcpx` (agents) |
| End connections of apps: `Connection.Revoke` for each, all in one transaction | `oauth.Service.RevokeConnections`, behind account's port `Connections` |

Contract: `AccountService.DisableAccount(id)`, `EnableAccount(id)`,
`Account.disabled_at`, `ChangePasswordRequest.end_connections`.

Enabling deletes sessions, codes and tokens once more. A code that was being
exchanged while the account was disabled may have left tokens; they were
refused so far and must not wake up.

With "end connections of apps" the connections go first, then the password:
if the second step fails, the person tries again with the password they know.

## Constitution Check

| Principle | How the plan keeps it |
|---|---|
| I. Simple | No broker, no register of streams. Cost: one query per open tab every two seconds. |
| II. Core | Rules in the aggregate; SQL stores results and compares versions. `account` now has a rule, so it has an aggregate: principle II.8 named it as the example without one, the wording is corrected (1.0.2). |
| III. Contract | Changes start in `account.proto` and are additions. |
| IV. Nothing trusted | Row gone *and* state checked. |
| V. Real things | API tests with a real database, IMAP server, MCP client and stream. |

## Complexity Tracking

| Deviation | Why | Simpler alternative |
|---|---|---|
| `account/pg` deletes from the tables `oauth_tokens` and `oauth_codes`, which belong to `oauth` | Disabling has to end everything in one transaction, and one port method is one transaction | Two transactions: a crash in between would leave tokens behind that come back with enabling |
