# Implementation Plan: Agents attach files from disk

**Branch**: `master` | **Date**: 2026-12-29 | **Spec**: [spec.md](spec.md)

## Summary

`Upload` is a new aggregate in `mail`. A plain HTTP address, `/upload`, takes
the bytes; the one-time token from `create_upload` is the right to send them.
The bytes go into PostgreSQL in pieces of 1 MB and move onto the draft inside
the database.

## Technical Context

Go 1.27, PostgreSQL 19; no new dependency. Migrations `0012_uploads.sql`:
`uploads`, `upload_chunks`; `0013_settings.sql`: `platform_settings`.

## Design

| What | Where |
|---|---|
| Rules: states, times, announced size and SHA-256, one file | `mail.Upload` |
| Count, hash and store while reading; never a whole file in memory | `mail.Service.ReceiveUpload` |
| One transaction: save draft and upload, join the pieces into the file | `mail.Uploads.SaveDraftUpload` |
| Two at the same moment → one wins | version of the upload |
| Status codes, the page, its Content-Security-Policy | `mail/web` |
| Tools `create_upload`, `add_attachment` | `mail/mcp` |
| Delete what expired, every five minutes | `server.Housekeeping` |
| The limit: default from the configuration, an admin's choice over it | `settings.Settings`; mail asks through its port `Operator` |
| Is the message too large for the mail server? | `mail.FitsServer`, with the server's `SIZE` |

`PUT /upload`, token in `X-Upload-Token`: 201 stored, 400 broken off, 404
unknown or expired token, 409 used or another transfer runs, 413 too large,
422 not the announced file. Never a redirect: curl would not send the token
along, or would send it elsewhere.

The page's link carries the token after `#`, which browsers keep to
themselves.

## Decisions

- **PostgreSQL, not temporary files.** The container has no volume and is
  replaced with every deployment; a file on its disk would be gone while its
  row still says "stored".
- **A transfer has 10 minutes**, then the next one may take over; the pieces
  of the old one never mix in, because each attempt has its number. Resetting
  at the start of the service would hit transfers of the old container, which
  still runs during a deployment.
- **`--fail-with-body` in the command**, not `-f`: the agent has to read why
  a file was refused.

- **The limit is read for every call**, not kept in memory: during a
  deployment two containers run, and both have to follow it. The MCP server is
  built again when it changes, because its tool descriptions name it. Clients
  that keep the old list still read `max_bytes` in the answer.
- **100 MB is the most an admin can set.** The whole message is in memory
  while it is sent, and it has to be through before a draft counts as stalled.

## Constitution Check

| Principle | How the plan keeps it |
|---|---|
| I. Simple | No object storage, no resumable protocol, no new setting. |
| II. Core | The core knows bytes and a token; HTTP is in `mail/web`, SQL in `mail/pg`. |
| III. Contract | See below. |
| IV. Nothing trusted | Token hashed, one use, 30 minutes; size counted, not believed; names and types checked. |
| V. Real things | Tests with a real database, the real curl command, broken connections and parallel transfers. |

## Complexity Tracking

| Deviation | Why | Simpler alternative |
|---|---|---|
| `/upload` is plain HTTP, not a Connect service | A shell has curl, not a Connect client, and the body has to be a stream | A bytes field in a message: the whole file in memory, and base64 in JSON |
| The page is a hand-written file, not a route of the web app | It works without a session, and its Content-Security-Policy allows nothing but itself | A route of the app: loads the whole app next to a token |
