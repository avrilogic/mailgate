# Configuration

Everything comes from the environment. A secret `X` can also come from a
file named in `X_FILE` (Docker secrets); the file wins. A wrong value stops
the start instead of being ignored.

| Variable | Default | Meaning |
|---|---|---|
| `MAILGATE_DATABASE_URL` | required | `postgres://user:password@host:5432/mailgate` |
| `MAILGATE_PUBLIC_URL` | required | where people and agents reach mailgate, e.g. `https://mailgate.example.com`; OAuth issuer and MCP resource (`…/mcp`) follow from it |
| `MAILGATE_SECRET_KEY` / `_FILE` | required | 32 random bytes that seal the mailboxes' app passwords: raw in the file (`head -c 32 /dev/urandom > key`), base64 in the variable (`head -c 32 /dev/urandom \| base64`). Losing it means entering every app password again |
| `MAILGATE_ADDR` | `:8840` | address and port to listen on |
| `MAILGATE_COOKIE_SECURE` | `true` | session cookie over HTTPS only; `false` for plain HTTP in development |
| `MAILGATE_TRUST_PROXY` | `false` | take the client's address from the last `X-Forwarded-For` entry; only behind a proxy that sets it (edgegate) |
| `MAILGATE_MAIL_PORTS` | `143,465,587,993` | ports mail servers may use |
| `MAILGATE_MAIL_ALLOW_PRIVATE` | `false` | allow mail servers in private networks (also loopback); `true` only if all users are trusted |
| `MAILGATE_MAX_ATTACHMENT_MB` | `15` | the largest file on a draft, 1 to 100. Only the default: an admin may set another value under Administration → Attachments. A file grows by a third in a mail, and many mail servers take only 20 to 25 MB per mail |
| `MAILGATE_FILES_DIR` | empty | a folder for larger files that go out as a download link. It must survive an update (a volume) and be writable for user 65532. With it, an admin can switch links on under Administration → Attachments and set the sizes and times there; without it, larger files are refused |
| `MAILGATE_OPEN_SIGNUP` | `false` | anybody may sign up; otherwise only with an invitation |
| `MAILGATE_GOOGLE_CLIENT_ID` | empty | turns on Google sign-in, with the next one |
| `MAILGATE_GOOGLE_CLIENT_SECRET` / `_FILE` | empty | the OAuth client secret. Redirect URI in the Google console: `<public url>/auth/google/callback` |
| `MAILGATE_VAPID_KEYS` / `_FILE` | empty | turns on push notifications: private and public key separated by white space or a comma, as `mailgate vapid-keys` prints them |
| `MAILGATE_VAPID_SUBJECT` | the public URL | contact for the push services, `mailto:` or `https:` |
| `MAILGATE_POSTGATE_URL` | empty | a postgate that takes reports from the web app's "Report a problem" and from agents (tool `report_issue`), with the next one |
| `MAILGATE_POSTGATE_KEY` / `_FILE` | empty | the tool's API key (`pgk_…`) of that postgate |
| `MAILGATE_UPSTREAM_REPORTS` | `false` | `true`: "Report a problem" may also go to the author of mailgate (Jean's outpost). Nothing about the reporter goes along |
| `MAILGATE_UPSTREAM_REPORTERS` | `admins` | who may send to the author: `guests`, `users` or `admins` (mailgate has no guests: `guests` = `users`) |
| `MAILGATE_UPSTREAM_INFO` | `version` | what the installation tells the author, comma separated: `version`, `platform`, `instance` (the public URL), `contact` |
| `MAILGATE_UPSTREAM_CONTACT` | empty | the operator's contact, sent only with `contact` in the info |
| `MAILGATE_UPSTREAM_URL` | `https://postgate.jeanavril.com` | the outpost, for forks |
| `MAILGATE_UPSTREAM_APP_KEY` | built in | mailgate's app key there (not secret), for forks |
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
| `/upload` | agents, browsers | takes one file for a draft (`PUT`, one-time token in `X-Upload-Token`); `GET` is the page to pick one |
| `/f/<token>`, `/f/<token>/download` | everybody with the link | a file sent as a link: its page, and the file |
| `/.well-known/oauth-protected-resource[/mcp]`, `/.well-known/oauth-authorization-server` | agents | OAuth metadata |
| `/oauth/register`, `/oauth/authorize`, `/oauth/token`, `/oauth/revoke` | agents | OAuth |
| `/auth/google/start`, `/auth/google/callback` | browsers | Google sign-in |
| everything else | browsers | the web app |
