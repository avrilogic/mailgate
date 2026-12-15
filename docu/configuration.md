# Configuration

Everything comes from the environment; secrets come from files. A wrong
value stops the start instead of being ignored.

| Variable | Default | Meaning |
|---|---|---|
| `MAILGATE_DATABASE_URL` | required | `postgres://user:password@host:5432/mailgate` |
| `MAILGATE_PUBLIC_URL` | required | where people and agents reach mailgate, e.g. `https://mailgate.example.com`; OAuth issuer and MCP resource (`…/mcp`) follow from it |
| `MAILGATE_SECRET_KEY_FILE` | required | file with 32 random bytes that seal the mailboxes' app passwords: `head -c 32 /dev/urandom > key`. Losing it means entering every app password again |
| `MAILGATE_ADDR` | `:8840` | address and port to listen on |
| `MAILGATE_COOKIE_SECURE` | `true` | session cookie over HTTPS only; `false` for plain HTTP in development |
| `MAILGATE_TRUST_PROXY` | `false` | take the client's address from the last `X-Forwarded-For` entry; only behind a proxy that sets it (edgegate) |
| `MAILGATE_MAIL_PORTS` | `143,465,587,993` | ports mail servers may use |
| `MAILGATE_MAIL_ALLOW_PRIVATE` | `false` | allow mail servers in private networks (also loopback); `true` only if all users are trusted |
| `MAILGATE_OPEN_SIGNUP` | `false` | anybody may sign up; otherwise only with an invitation |
| `MAILGATE_GOOGLE_CLIENT_ID` | empty | turns on Google sign-in, with the next one |
| `MAILGATE_GOOGLE_CLIENT_SECRET_FILE` | empty | file with the OAuth client secret. Redirect URI in the Google console: `<public url>/auth/google/callback` |
| `MAILGATE_VAPID_KEY_FILE` | empty | turns on push notifications; make the file with `mailgate vapid-keys > vapid` |
| `MAILGATE_VAPID_SUBJECT` | the public URL | contact for the push services, `mailto:` or `https:` |
| `MAILGATE_POSTGATE_URL` | empty | a postgate that takes reports (bugs, ideas, questions) from the web app's "Report a problem", with the next one |
| `MAILGATE_POSTGATE_KEY_FILE` | empty | file with the tool's API key (`pgk_…`) of that postgate |
| `MAILGATE_PAGES_DIR` | empty | folder with Markdown pages (imprint, privacy policy) shown under `/legal/<name>` and linked in the footer; see [self-hosting](self-hosting.md) |

Certificates of an internal CA: set `SSL_CERT_FILE` to a PEM file that holds
them.

## Commands

| Command | Does |
|---|---|
| `mailgate serve` | brings the database up to date and serves |
| `mailgate migrate` | only brings the database up to date |
| `mailgate create-admin --email E --name N` | adds an admin and prints the first password, once |
| `mailgate vapid-keys` | prints a new key pair for push notifications |
| `mailgate healthcheck` | asks `/readyz`; for the container |

`/healthz` answers as long as the process runs, `/readyz` only with a working
database.

## Paths

| Path | Who | What |
|---|---|---|
| `/mailgate.v1.*` | web app | Connect API, session cookie |
| `/mcp` | agents | MCP over Streamable HTTP, bearer token |
| `/.well-known/oauth-protected-resource[/mcp]`, `/.well-known/oauth-authorization-server` | agents | OAuth metadata |
| `/oauth/register`, `/oauth/authorize`, `/oauth/token`, `/oauth/revoke` | agents | OAuth |
| `/auth/google/start`, `/auth/google/callback` | browsers | Google sign-in |
| everything else | browsers | the web app |
