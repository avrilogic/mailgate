# OAuth endpoints

`<base>` is the public URL, e.g. `https://mailgate.jeanavril.com`
(`MAILGATE_PUBLIC_URL`). Issuer = `<base>`; resource = `<base>/mcp`.

| Endpoint | |
|---|---|
| `GET /.well-known/oauth-protected-resource` and `…/oauth-protected-resource/mcp` | RFC 9728: `resource`, `authorization_servers: [<base>]`, `scopes_supported: ["mail"]`, `bearer_methods_supported: ["header"]` |
| `GET /.well-known/oauth-authorization-server` | RFC 8414: endpoints below, `response_types_supported: ["code"]`, `grant_types_supported: ["authorization_code","refresh_token"]`, `code_challenge_methods_supported: ["S256"]`, `token_endpoint_auth_methods_supported: ["none","client_secret_post","client_secret_basic"]` |
| `POST /oauth/register` | RFC 7591. Redirect URIs must be HTTPS or loopback. Limited per source address. |
| `GET /oauth/authorize` | `response_type=code`, `client_id`, `redirect_uri` (exact match), `code_challenge` (S256), `state`, `resource` (must be `<base>/mcp` if given), `scope`. Without a session it sends the browser to the sign-in page and back. Then shows the consent page of the web app. |
| `POST /oauth/authorize` | from the consent page, with session cookie and same-origin check: chosen mailboxes, allow or deny. Redirects with `code` or `error=access_denied`. |
| `POST /oauth/token` | `authorization_code` (with `code_verifier`) or `refresh_token`. Answers `access_token`, `token_type=Bearer`, `expires_in=3600`, `refresh_token`, `scope`. |
| `POST /oauth/revoke` | RFC 7009. |

`/mcp` without or with a bad token: `401` with
`WWW-Authenticate: Bearer resource_metadata="<base>/.well-known/oauth-protected-resource/mcp"`.

These paths are plain HTTP (principle III allows plain HTTP only for probes
and the web app; OAuth and MCP are fixed external protocols — see the plan's
Complexity Tracking). They are outside the cross-origin check that protects
the cookie API, except `POST /oauth/authorize`, which uses the cookie.
