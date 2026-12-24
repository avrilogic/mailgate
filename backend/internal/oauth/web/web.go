// Package web serves the authorization server over plain HTTP, as OAuth
// requires: metadata, registration, authorization, token and revocation. It
// also verifies bearer tokens for the MCP endpoint. The consent page itself
// is part of the web app and talks to ConnectionService.
package web

import (
	"context"
	"encoding/json"
	"errors"
	"html/template"
	"log/slog"
	"net/http"
	"strings"
	"time"

	"github.com/modelcontextprotocol/go-sdk/auth"

	"mailgate/internal/kernel"
	"mailgate/internal/oauth"
	"mailgate/internal/platform/mcpx"
)

// Handler serves the endpoints of contracts/oauth.md.
type Handler struct {
	Service *oauth.Service
	// Issuer is mailgate's public address, Resource its MCP endpoint.
	Issuer   string
	Resource string
}

// Mount adds the endpoints to mux.
func (h Handler) Mount(mux *http.ServeMux) {
	mux.HandleFunc("GET /.well-known/oauth-protected-resource", h.resourceMeta)
	mux.HandleFunc("GET /.well-known/oauth-protected-resource/mcp", h.resourceMeta)
	mux.HandleFunc("GET /.well-known/oauth-authorization-server", h.serverMeta)
	mux.HandleFunc("POST /oauth/register", h.register)
	mux.HandleFunc("GET /oauth/authorize", h.authorize)
	mux.HandleFunc("POST /oauth/token", h.token)
	mux.HandleFunc("POST /oauth/revoke", h.revoke)
	for _, p := range []string{"/.well-known/oauth-protected-resource", "/.well-known/oauth-protected-resource/mcp", "/.well-known/oauth-authorization-server", "/oauth/register", "/oauth/token", "/oauth/revoke"} {
		mux.HandleFunc("OPTIONS "+p, preflight)
	}
}

// ResourceMetadataURL is what a 401 of /mcp points to.
func (h Handler) ResourceMetadataURL() string {
	return h.Issuer + "/.well-known/oauth-protected-resource/mcp"
}

// Unprotected are the paths that use no session cookie, so the cross-origin
// check of the web app does not apply to them.
func Unprotected() []string {
	return []string{"/oauth/register", "/oauth/token", "/oauth/revoke"}
}

func cors(w http.ResponseWriter) {
	w.Header().Set("Access-Control-Allow-Origin", "*")
	w.Header().Set("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
	w.Header().Set("Access-Control-Allow-Headers", "Authorization, Content-Type, MCP-Protocol-Version")
}

func preflight(w http.ResponseWriter, _ *http.Request) {
	cors(w)
	w.WriteHeader(http.StatusNoContent)
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	cors(w)
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func (h Handler) resourceMeta(w http.ResponseWriter, _ *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"resource":                 h.Resource,
		"authorization_servers":    []string{h.Issuer},
		"scopes_supported":         []string{oauth.Scope},
		"bearer_methods_supported": []string{"header"},
		"resource_name":            "mailgate",
	})
}

func (h Handler) serverMeta(w http.ResponseWriter, _ *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"issuer":                                         h.Issuer,
		"authorization_endpoint":                         h.Issuer + "/oauth/authorize",
		"token_endpoint":                                 h.Issuer + "/oauth/token",
		"registration_endpoint":                          h.Issuer + "/oauth/register",
		"revocation_endpoint":                            h.Issuer + "/oauth/revoke",
		"scopes_supported":                               []string{oauth.Scope},
		"response_types_supported":                       []string{"code"},
		"response_modes_supported":                       []string{"query"},
		"grant_types_supported":                          []string{"authorization_code", "refresh_token"},
		"code_challenge_methods_supported":               []string{"S256"},
		"token_endpoint_auth_methods_supported":          []string{oauth.AuthNone, oauth.AuthSecretPost, oauth.AuthSecretBasic},
		"revocation_endpoint_auth_methods_supported":     []string{oauth.AuthNone, oauth.AuthSecretPost, oauth.AuthSecretBasic},
		"authorization_response_iss_parameter_supported": true,
		"client_id_metadata_document_supported":          false,
		"service_documentation":                          h.Issuer + "/",
	})
}

// fail answers an OAuth error; anything that is not one is a fault.
func fail(w http.ResponseWriter, err error) {
	var oe *oauth.Error
	switch {
	case errors.As(err, &oe):
		status := http.StatusBadRequest
		if oe.Code == "invalid_client" {
			status = http.StatusUnauthorized
			w.Header().Set("WWW-Authenticate", `Basic realm="mailgate"`)
		}
		writeJSON(w, status, map[string]string{"error": oe.Code, "error_description": oe.Description})
	case kernel.Is(err, kernel.Invalid):
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_request", "error_description": err.Error()})
	default:
		slog.Error("oauth request failed", "err", err)
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "server_error"})
	}
}

type registration struct {
	ClientName              string   `json:"client_name"`
	RedirectURIs            []string `json:"redirect_uris"`
	TokenEndpointAuthMethod string   `json:"token_endpoint_auth_method"`
	GrantTypes              []string `json:"grant_types"`
	ResponseTypes           []string `json:"response_types"`
}

func (h Handler) register(w http.ResponseWriter, r *http.Request) {
	var req registration
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 64<<10)).Decode(&req); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_client_metadata", "error_description": "the body must be JSON client metadata"})
		return
	}
	c, secret, err := h.Service.Register(r.Context(), oauth.Registration{
		Name: req.ClientName, RedirectURIs: req.RedirectURIs, AuthMethod: req.TokenEndpointAuthMethod,
		GrantTypes: req.GrantTypes, ResponseTypes: req.ResponseTypes,
	})
	if err != nil {
		fail(w, err)
		return
	}
	out := map[string]any{
		"client_id":                  c.ID,
		"client_id_issued_at":        c.CreatedAt.Unix(),
		"client_name":                c.Name,
		"redirect_uris":              c.RedirectURIs,
		"token_endpoint_auth_method": c.AuthMethod,
		"grant_types":                []string{"authorization_code", "refresh_token"},
		"response_types":             []string{"code"},
	}
	if secret != "" {
		out["client_secret"] = secret
		out["client_secret_expires_at"] = 0
	}
	writeJSON(w, http.StatusCreated, out)
}

var problem = template.Must(template.New("p").Parse(`<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>mailgate</title>
<body style="font-family:system-ui,sans-serif;max-width:32rem;margin:4rem auto;padding:0 1rem;line-height:1.5">
<h1 style="font-size:1.25rem">The application cannot connect</h1><p>{{.}}</p>
<p><a href="/">Open mailgate</a></p></body></html>`))

func (h Handler) authorize(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	p := oauth.AuthorizeParams{
		ResponseType: q.Get("response_type"), ClientID: q.Get("client_id"), RedirectURI: q.Get("redirect_uri"),
		CodeChallenge: q.Get("code_challenge"), CodeChallengeMethod: q.Get("code_challenge_method"),
		State: q.Get("state"), Resource: q.Get("resource"), Scope: q.Get("scope"),
	}
	req, redirect, err := h.Service.Authorize(r.Context(), p)
	if err != nil {
		var oe *oauth.Error
		if redirect != "" && errors.As(err, &oe) {
			http.Redirect(w, r, h.Service.ErrorRedirect(redirect, p.State, oe), http.StatusFound)
			return
		}
		msg := "Something went wrong. Try again later."
		var ke *kernel.Error
		if errors.As(err, &ke) {
			msg = ke.Msg
		} else {
			slog.Error("authorization failed", "err", err)
		}
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.WriteHeader(http.StatusBadRequest)
		_ = problem.Execute(w, msg)
		return
	}
	http.Redirect(w, r, "/oauth/consent?request="+req.ID.String(), http.StatusFound)
}

// client reads the client's authentication: HTTP Basic or form fields.
func client(r *http.Request) oauth.ClientAuth {
	if id, secret, ok := r.BasicAuth(); ok {
		return oauth.ClientAuth{ID: id, Secret: secret, Method: oauth.AuthSecretBasic}
	}
	a := oauth.ClientAuth{ID: r.PostFormValue("client_id"), Secret: r.PostFormValue("client_secret"), Method: oauth.AuthNone}
	if a.Secret != "" {
		a.Method = oauth.AuthSecretPost
	}
	return a
}

func (h Handler) token(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, 64<<10)
	if err := r.ParseForm(); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_request", "error_description": "the body must be a form"})
		return
	}
	a := client(r)
	var p oauth.Pair
	var err error
	switch r.PostFormValue("grant_type") {
	case "authorization_code":
		p, err = h.Service.Exchange(r.Context(), a, r.PostFormValue("code"), r.PostFormValue("redirect_uri"), r.PostFormValue("code_verifier"))
	case "refresh_token":
		p, err = h.Service.Refresh(r.Context(), a, r.PostFormValue("refresh_token"))
	default:
		err = &oauth.Error{Code: "unsupported_grant_type", Description: "grant_type must be authorization_code or refresh_token"}
	}
	if err != nil {
		fail(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"access_token": p.Access, "token_type": "Bearer", "expires_in": int(p.ExpiresIn / time.Second),
		"refresh_token": p.Refresh, "scope": oauth.Scope,
	})
}

func (h Handler) revoke(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, 64<<10)
	if err := r.ParseForm(); err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid_request"})
		return
	}
	if err := h.Service.Revoke(r.Context(), client(r), r.PostFormValue("token")); err != nil {
		fail(w, err)
		return
	}
	cors(w)
	w.WriteHeader(http.StatusOK)
}

// Verifier checks bearer tokens for the MCP endpoint.
func (h Handler) Verifier() auth.TokenVerifier {
	return func(ctx context.Context, token string, _ *http.Request) (*auth.TokenInfo, error) {
		token = strings.TrimSpace(token)
		actor, expires, err := h.Service.Verify(ctx, token)
		if kernel.Is(err, kernel.Unauthenticated) {
			return nil, auth.ErrInvalidToken
		}
		if err != nil {
			return nil, err
		}
		return &auth.TokenInfo{
			Scopes: []string{oauth.Scope}, Expiration: expires, UserID: actor.ID.String(),
			Extra: map[string]any{
				mcpx.ActorKey: actor,
				mcpx.StillKey: func(ctx context.Context) error { return h.Service.Still(ctx, actor, token, expires) },
			},
		}, nil
	}
}
