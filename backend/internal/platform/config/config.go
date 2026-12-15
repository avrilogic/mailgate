// Package config reads the settings from the environment.
package config

import (
	"errors"
	"fmt"
	"net/url"
	"os"
	"strconv"
	"strings"
)

// Config holds every setting; docu/configuration.md describes them.
type Config struct {
	DatabaseURL  string
	Addr         string
	CookieSecure bool
	TrustProxy   bool
	// PublicURL is where users and agents reach mailgate, without a slash at
	// the end. OAuth issuer and MCP resource are derived from it.
	PublicURL string
	// SecretKeyFile holds the 32 bytes that seal mailbox passwords.
	SecretKeyFile string
	// MailPorts are the ports mailbox servers may use.
	MailPorts []int
	// MailAllowPrivate lets mailboxes use servers in private networks.
	MailAllowPrivate bool
	// OpenSignUp lets anybody sign up without an invitation.
	OpenSignUp bool
	// GoogleClientID and GoogleSecretFile turn on Google sign-in.
	GoogleClientID   string
	GoogleSecretFile string
	// VAPIDKeyFile turns on Web Push; VAPIDSubject is the operator's
	// contact for the push services (mailto: or https:).
	VAPIDKeyFile string
	VAPIDSubject string
	// PagesDir holds the operator's Markdown pages (imprint, privacy).
	PagesDir string
	// PostgateURL and PostgateKeyFile turn on the report button.
	PostgateURL     string
	PostgateKeyFile string
}

// Load reads MAILGATE_* variables through get, usually os.Getenv.
func Load(get func(string) string) (Config, error) {
	c := Config{
		DatabaseURL:      get("MAILGATE_DATABASE_URL"),
		Addr:             get("MAILGATE_ADDR"),
		PublicURL:        strings.TrimRight(get("MAILGATE_PUBLIC_URL"), "/"),
		SecretKeyFile:    get("MAILGATE_SECRET_KEY_FILE"),
		MailPorts:        []int{143, 465, 587, 993},
		GoogleClientID:   strings.TrimSpace(get("MAILGATE_GOOGLE_CLIENT_ID")),
		GoogleSecretFile: get("MAILGATE_GOOGLE_CLIENT_SECRET_FILE"),
		VAPIDKeyFile:     get("MAILGATE_VAPID_KEY_FILE"),
		VAPIDSubject:     get("MAILGATE_VAPID_SUBJECT"),
		PagesDir:         get("MAILGATE_PAGES_DIR"),
		PostgateURL:      strings.TrimSpace(get("MAILGATE_POSTGATE_URL")),
		PostgateKeyFile:  get("MAILGATE_POSTGATE_KEY_FILE"),
	}
	if c.DatabaseURL == "" {
		return c, errors.New("MAILGATE_DATABASE_URL is missing")
	}
	if c.SecretKeyFile == "" {
		return c, errors.New("MAILGATE_SECRET_KEY_FILE is missing; it names a file with 32 random bytes")
	}
	if c.Addr == "" {
		c.Addr = ":8840"
	}
	if c.PublicURL == "" {
		return c, errors.New("MAILGATE_PUBLIC_URL is missing, e.g. https://mailgate.example.com")
	}
	if u, err := url.Parse(c.PublicURL); err != nil || (u.Scheme != "https" && u.Scheme != "http") || u.Host == "" || u.Path != "" {
		return c, fmt.Errorf("MAILGATE_PUBLIC_URL must be an http or https address without a path, not %q", c.PublicURL)
	}
	var err error
	if c.CookieSecure, err = boolean(get, "MAILGATE_COOKIE_SECURE", true); err != nil {
		return c, err
	}
	if c.TrustProxy, err = boolean(get, "MAILGATE_TRUST_PROXY", false); err != nil {
		return c, err
	}
	if c.MailAllowPrivate, err = boolean(get, "MAILGATE_MAIL_ALLOW_PRIVATE", false); err != nil {
		return c, err
	}
	if c.OpenSignUp, err = boolean(get, "MAILGATE_OPEN_SIGNUP", false); err != nil {
		return c, err
	}
	if (c.GoogleClientID == "") != (c.GoogleSecretFile == "") {
		return c, errors.New("set both MAILGATE_GOOGLE_CLIENT_ID and MAILGATE_GOOGLE_CLIENT_SECRET_FILE, or neither")
	}
	if (c.PostgateURL == "") != (c.PostgateKeyFile == "") {
		return c, errors.New("set both MAILGATE_POSTGATE_URL and MAILGATE_POSTGATE_KEY_FILE, or neither")
	}
	if c.VAPIDSubject == "" {
		c.VAPIDSubject = c.PublicURL
	}
	if v := get("MAILGATE_MAIL_PORTS"); v != "" {
		c.MailPorts = nil
		for p := range strings.SplitSeq(v, ",") {
			n, err := strconv.Atoi(strings.TrimSpace(p))
			if err != nil || n < 1 || n > 65535 {
				return c, fmt.Errorf("MAILGATE_MAIL_PORTS must be port numbers separated by commas, not %q", v)
			}
			c.MailPorts = append(c.MailPorts, n)
		}
	}
	return c, nil
}

// FromEnv reads the process environment.
func FromEnv() (Config, error) { return Load(os.Getenv) }

func boolean(get func(string) string, name string, def bool) (bool, error) {
	v := get(name)
	if v == "" {
		return def, nil
	}
	b, err := strconv.ParseBool(v)
	if err != nil {
		return false, fmt.Errorf("%s must be true or false, not %q", name, v)
	}
	return b, nil
}
