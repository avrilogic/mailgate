# Implementation Plan: Agents report trouble with mailgate

**Branch**: `master` | **Date**: 2026-12-29 | **Spec**: [spec.md](spec.md)

## Summary

The module `report` gets a second way in, `SubmitFromAgent`, and an adapter
`report/mcp` with the tool `report_issue`. The way out stays the one of the
web app: postgate's report API with the tool's key.

## Technical Context

Go 1.27; no new dependency, no migration, no new setting:
`MAILGATE_POSTGATE_URL` and `MAILGATE_POSTGATE_KEY` turn on both ways.

## Design

| What | Where |
|---|---|
| Kinds, limit per connection, masking, request id | `report.Service.SubmitFromAgent` |
| Tool and its description | `report/mcp` |
| Source *agent*, client `mailgate/mcp`, the tool's name as context | `report/postgate` |
| Offered only with a postgate; the instructions mention it then | `internal/server` |

The request id is hashed together with the account, so two people who both
choose "1" do not share a ticket.

## Constitution Check

| Principle | How the plan keeps it |
|---|---|
| I. Simple | One tool; answers are read in the web app. |
| II. Core | `report` knows an inbox, not postgate. |
| III. Contract | The web app's contract does not change. |
| IV. Nothing trusted | Limit, lengths, masking; the author's outpost is out of reach. |
| V. Real things | Test through MCP with a real database; postgate is a local HTTP server, as in the client's own test. |
