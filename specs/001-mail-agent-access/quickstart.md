# Quickstart: validate mail access for agents

## Automated

```sh
docker compose up -d db
cd backend && MAILGATE_TEST_REQUIRE_DB=1 go test ./...
```

The tests start an IMAP server (`imapmemserver`) and an SMTP server
(`go-smtp`) on localhost. `internal/mcp` has an end-to-end test that uses the
go-sdk's own OAuth client: discovery → registration → authorize with PKCE
(consent given by the test user) → token → tools → refresh → revoke.

Each acceptance scenario of `spec.md` has a test; story 3 checks that no
SMTP message arrives before approval, exactly one after it, and none after a
change of the approved draft.

## By hand, local

```sh
mkdir -p .secrets && head -c 32 /dev/urandom > .secrets/key   # once
export MAILGATE_DATABASE_URL=postgres://mailgate:mailgate@localhost:5438/mailgate?sslmode=disable
export MAILGATE_SECRET_KEY_FILE=$PWD/.secrets/key
export MAILGATE_PUBLIC_URL=http://localhost:8840 MAILGATE_COOKIE_SECURE=false
export MAILGATE_MAIL_ALLOW_PRIVATE=true
cd backend && go run ./cmd/mailgate create-admin --email me@example.com --name Me
go run ./cmd/mailgate serve
```

1. Sign in at `http://localhost:8840`, add a mailbox (address only → settings
   suggested), test, save with level `approve`.
2. `claude mcp add --transport http mailgate-dev http://localhost:8840/mcp`,
   then `/mcp` in Claude Code → authenticate → consent page → choose the
   mailbox.
3. Ask Claude to list the newest five messages, then to draft a reply and
   send it. Expect: the draft is in the Drafts folder, the send waits, the
   web app shows it under Waiting; approve → it arrives once and is in Sent.
4. Audit page shows the calls.

## claude.ai

After deployment: Settings → Connectors → Add custom connector →
`https://mailgate.jeanavril.com/mcp`, no client id (DCR). Same steps 2–4.
