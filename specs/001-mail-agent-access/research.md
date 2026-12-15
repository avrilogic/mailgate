# Research: Mail access for agents

Versions looked up on 2026-12-15 with `go list -m -versions`.

## MCP server

- **Decision**: `github.com/modelcontextprotocol/go-sdk` v1.9.1:
  `mcp.NewStreamableHTTPHandler` for `/mcp`, `auth.RequireBearerToken` with
  our own `TokenVerifier`, `auth.ProtectedResourceMetadataHandler` and the
  `oauthex` types for the metadata documents.
- **Rationale**: the official SDK, already used by postgate and edgegate. It
  brings the resource-server half of MCP authorization; its client half
  (`auth.AuthorizationCodeHandler`) lets our tests run the whole OAuth dance
  the way a real MCP client does.
- **Alternatives**: `mark3labs/mcp-go` (second SDK in the same code base, no
  gain).

## Authorization server

- **Decision**: written in-house, module `oauth`: authorization server
  metadata (RFC 8414), dynamic client registration (RFC 7591, public clients
  with `token_endpoint_auth_method=none` and confidential ones with
  `client_secret_post`/`client_secret_basic`), authorization code with PKCE
  S256 only, refresh tokens with rotation, revocation (RFC 7009), resource
  indicators (RFC 8707: the token is bound to `<base>/mcp`). Tokens are
  opaque random strings; the database keeps only their SHA-256.
- **Rationale**: the surface is small (four endpoints), we own the users and
  the consent screen, and opaque tokens need no JWT library or key rotation.
  Revoking a connection is one row.
- **Alternatives**: `ory/fosite` (large, its own storage model), an external
  IdP (authentik: Jean is moving away from it), Zitadel/Keycloak (a second
  service, against principle I).
- **Client ID Metadata Documents** (newer clients identify themselves by a
  URL instead of DCR): Later. claude.ai and Claude Code both still register
  with DCR.

## IMAP

- **Decision**: `github.com/emersion/go-imap/v2` v2.0.0-beta.10 (client),
  one connection per tool call, `LOGIN` with the app password, TLS on 993 or
  STARTTLS on 143. Search with `UID SEARCH`, fetch envelope/body structure
  first, the body only in `get_message`.
- **Rationale**: the only maintained Go IMAP library; v2 is still tagged beta
  but released steadily (last 2026-12-11) and used widely. Recorded in
  `docu/versions.md`.
- Short connections instead of a pool: simpler, no idle state, a tool call is
  rare compared to the login cost.
- **Tests**: `go-imap/v2/imapserver` with `imapmemserver` on localhost, a
  real IMAP server in the same process, no mocks (principle V).

## SMTP and MIME

- **Decision**: `github.com/emersion/go-smtp` v0.26.0 client with
  `go-sasl` PLAIN; `github.com/emersion/go-message` v0.18.2 to read and write
  MIME. Messages are built once per draft version and the same bytes go to
  SMTP and to the Sent folder.
- **Tests**: `go-smtp` server on localhost that records what it received.

## HTML to text

- **Decision**: own converter of about 100 lines on `golang.org/x/net/html`
  (tokenizer): drop `script`/`style`, line breaks for block elements, links
  as `text <url>`.
- **Alternatives**: `k3a/html2text` v1.5.3 (fine, but x/net/html is enough
  and is the Go team's).

## Mail server settings from the address (FR-014)

- **Decision**: in this order, each with a 5 s limit: `https://autoconfig.<domain>/mail/config-v1.1.xml`,
  `https://<domain>/.well-known/autoconfig/mail/config-v1.1.xml`,
  `https://autoconfig.thunderbird.net/v1.1/<domain>`, then MX lookup and the
  ISPDB entry of the MX's registered domain. Parse the Thunderbird XML with
  `encoding/xml`. Only HTTPS, no redirects to other hosts.
- **Rationale**: exactly what Thunderbird does; covers Gmail, Outlook, GMX,
  web.de, mailcow (`autoconfig.jeanavril.com` if set up).

## Credentials at rest

- **Decision**: AES-256-GCM (standard library) with a 32-byte key from
  `MAILGATE_SECRET_KEY_FILE`; each value with a fresh nonce and the mailbox id
  as additional data, so a ciphertext cannot be moved to another row. A key
  id prefix allows rotation later.
- It is a port of the mailbox module (`Vault`), implemented in
  `platform/seal`.

## Google sign-in

- **Decision**: `github.com/coreos/go-oidc/v3` v3.22.0 with
  `golang.org/x/oauth2` v0.38.0, authorization code with PKCE, scopes
  `openid email profile`. Linked by Google's `sub`, not by e-mail.
- Client id and secret from files, like KataLab.

## Web Push

- **Decision**: `github.com/SherClockHolmes/webpush-go` v1.4.0 (VAPID,
  aes128gcm). Last release 2025-01; small and stable. If it causes trouble,
  the standard library has everything (ECDH, HKDF, ECDSA) for an own
  implementation.
- Notification actions (Approve, Open) in the service worker of the web app;
  "Approve" posts with the session cookie, a missing session opens the app.

## Where mailgate runs

- One container on `public` through edgegate (playbook
  `edgegate-deployment.md`), PostgreSQL as a container next to it.
- Public name under `jeanavril.com` through the horus relay, because claude.ai
  calls the connector from Anthropic's servers. The LAN reaches it by split
  DNS.
