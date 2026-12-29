# Implementation Plan: Large files go out as a link

**Branch**: `master` | **Date**: 2026-12-29 | **Spec**: [spec.md](spec.md)

## Summary

`SharedFile` is a new aggregate in `mail`. An upload larger than the largest
attachment goes into a folder (`MAILGATE_FILES_DIR`) instead of the database;
`add_attachment` makes a shared file of it. Composing a mail leaves its bytes
out and writes the link. `/f/<token>` serves the page and the file.

## Technical Context

Go 1.27, PostgreSQL 19, SvelteKit 3; no new dependency. Migration
`0014_shared_files.sql`: `shared_files`, `uploads.file`, columns of
`platform_settings`.

## Design

| What | Where |
|---|---|
| Rules: until when, first complete download, ending | `mail.SharedFile` |
| In the mail or behind a link? | `mail.Limits`, by the size the sender names |
| Link and date in text and HTML | `mail.Draft.Compose` |
| Room for all files, reserved before the transfer | `mail.Uploads.ReserveUpload`, under a lock |
| Bytes | port `mail.Files`, adapter `mail/files` (a folder) |
| Page and download, with ranges | `mail/web` |
| Delete what is over, and files nothing refers to | `mail.Service.SweepUploads` |
| Settings | `settings.Values`, `AdminService` |
| Owner's view, *Stop sharing* | `DraftService`, Outbox |

The database is the truth. A row is there before its file is written, and a
file no row refers to is deleted by the sweep, however it came to be: a crash,
a deleted draft or account, a second try. So deleting anywhere is deleting a
row.

A download counts as complete when the file's last byte left. The answer turns
off the proxy's buffer (`X-Accel-Buffering`), otherwise nginx would take the
file at once and the count would mean nothing.

## Decisions

- **A folder, not PostgreSQL.** Pieces in the database work for 15 MB. For
  1 GB they mean twice the writing, a database that does not shrink and a
  backup full of files that are gone next month.
- **The largest attachment is the threshold.** A second number would only
  allow a gap in which a file fits neither way.
- **The link works from the moment the file is on the draft**, not from
  sending: owners send copies from their own mail program, and mailgate does
  not learn of it.
- **At least one day after the first complete download.** Mail scanners
  download too.
- **The token is stored as it is.** Every copy of the draft needs the same
  link, and the mail with it lies in the same database.

## Constitution Check

| Principle | How the plan keeps it |
|---|---|
| I. Simple | One folder; without it mailgate is what it was. |
| II. Core | The core knows names of files, not paths. |
| III. Contract | Additions only. |
| IV. Nothing trusted | 128 random bits; served as a download only, never rendered; space limited before a transfer. |
| V. Real things | Tests with a real database, folder and HTTP, broken and resumed downloads included. |

## Complexity Tracking

| Deviation | Why | Simpler alternative |
|---|---|---|
| A folder next to "one PostgreSQL database" | See *Decisions* | Pieces in the database |
| `/f/` is plain HTTP | Recipients have a browser and no account | None |
