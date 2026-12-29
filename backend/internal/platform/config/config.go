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
	// SecretKey is the 32 bytes that seal mailbox passwords: raw in a file,
	// or base64 in the variable.
	SecretKey Secret
	// MailPorts are the ports mailbox servers may use.
	MailPorts []int
	// MailAllowPrivate lets mailboxes use servers in private networks.
	MailAllowPrivate bool
	// MaxAttachmentMB is the largest file on a draft, unless an admin sets
	// another one in the web app.
	MaxAttachmentMB int
	// FilesDir is a folder for files that go out as a download link; empty
	// if there are none.
	FilesDir string
	// OpenSignUp lets anybody sign up without an invitation.
	OpenSignUp bool
	// GoogleClientID and GoogleSecret turn on Google sign-in.
	GoogleClientID string
	GoogleSecret   Secret
	// VAPIDKeys turn on Web Push; VAPIDSubject is the operator's contact
	// for the push services (mailto: or https:).
	VAPIDKeys    Secret
	VAPIDSubject string
	// PagesDir holds the operator's Markdown pages (imprint, privacy).
	PagesDir string
	// PostgateURL and PostgateKey turn on the report button.
	PostgateURL string
	PostgateKey Secret
	// Upstream: reports to the author of mailgate (an outpost), off unless
	// the operator turns them on.
	UpstreamReports   bool
	UpstreamReporters string
	UpstreamInfo      string
	UpstreamContact   string
	UpstreamURL       string
	UpstreamAppKey    string
}

// DefaultUpstreamURL and DefaultUpstreamAppKey are the author's outpost.
// The app key is not a secret: it names mailgate there.
const (
	DefaultUpstreamURL    = "https://postgate.jeanavril.com"
	DefaultUpstreamAppKey = "pgo_mailgate_9a91ba013a259cd5545b5a05"
)

// defaultAttachmentMB: many mail servers take 20 to 25 MB per message, and a
// file grows by a third in it.
const defaultAttachmentMB = 15

// Load reads MAILGATE_* variables through get, usually os.Getenv.
func Load(get func(string) string) (Config, error) {
	c := Config{
		DatabaseURL:    get("MAILGATE_DATABASE_URL"),
		Addr:           get("MAILGATE_ADDR"),
		PublicURL:      strings.TrimRight(get("MAILGATE_PUBLIC_URL"), "/"),
		SecretKey:      secret(get, "MAILGATE_SECRET_KEY"),
		MailPorts:      []int{143, 465, 587, 993},
		GoogleClientID: strings.TrimSpace(get("MAILGATE_GOOGLE_CLIENT_ID")),
		GoogleSecret:   secret(get, "MAILGATE_GOOGLE_CLIENT_SECRET"),
		VAPIDKeys:      secret(get, "MAILGATE_VAPID_KEYS"),
		VAPIDSubject:   get("MAILGATE_VAPID_SUBJECT"),
		PagesDir:       get("MAILGATE_PAGES_DIR"),
		FilesDir:       get("MAILGATE_FILES_DIR"),
		PostgateURL:    strings.TrimSpace(get("MAILGATE_POSTGATE_URL")),
		PostgateKey:    secret(get, "MAILGATE_POSTGATE_KEY"),
	}
	if c.DatabaseURL == "" {
		return c, errors.New("MAILGATE_DATABASE_URL is missing")
	}
	if !c.SecretKey.Set() {
		return c, errors.New("MAILGATE_SECRET_KEY_FILE (a file with 32 random bytes) or MAILGATE_SECRET_KEY (them in base64) is missing")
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
	if (c.GoogleClientID == "") != !c.GoogleSecret.Set() {
		return c, errors.New("set both MAILGATE_GOOGLE_CLIENT_ID and MAILGATE_GOOGLE_CLIENT_SECRET(_FILE), or neither")
	}
	if (c.PostgateURL == "") != !c.PostgateKey.Set() {
		return c, errors.New("set both MAILGATE_POSTGATE_URL and MAILGATE_POSTGATE_KEY(_FILE), or neither")
	}
	if c.UpstreamReports, err = boolean(get, "MAILGATE_UPSTREAM_REPORTS", false); err != nil {
		return c, err
	}
	switch c.UpstreamReporters {
	case "":
		c.UpstreamReporters = "admins"
	case "guests", "users", "admins":
	default:
		return c, fmt.Errorf("MAILGATE_UPSTREAM_REPORTERS must be guests, users or admins, not %q", c.UpstreamReporters)
	}
	c.MaxAttachmentMB = defaultAttachmentMB
	if v := strings.TrimSpace(get("MAILGATE_MAX_ATTACHMENT_MB")); v != "" {
		if c.MaxAttachmentMB, err = strconv.Atoi(v); err != nil {
			return c, fmt.Errorf("MAILGATE_MAX_ATTACHMENT_MB must be a whole number, not %q", v)
		}
	}
	if c.UpstreamInfo == "" {
		c.UpstreamInfo = "version"
	}
	if c.UpstreamURL == "" {
		c.UpstreamURL = DefaultUpstreamURL
	}
	if c.UpstreamAppKey == "" {
		c.UpstreamAppKey = DefaultUpstreamAppKey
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

// Secret comes from a variable or from a file it names (NAME_FILE): files
// suit Docker secrets, variables suit env files.
type Secret struct {
	Name  string
	Value string
	File  string
}

func secret(get func(string) string, name string) Secret {
	return Secret{Name: name, Value: get(name), File: get(name + "_FILE")}
}

// Set reports whether it was given.
func (s Secret) Set() bool { return s.Value != "" || s.File != "" }

// Read returns the value, the file's content if a file is named.
func (s Secret) Read() ([]byte, error) {
	if s.File != "" {
		b, err := os.ReadFile(s.File)
		if err != nil {
			return nil, fmt.Errorf("read %s_FILE: %w", s.Name, err)
		}
		return b, nil
	}
	return []byte(s.Value), nil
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
