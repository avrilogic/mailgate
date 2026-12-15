// Package autoconfig finds the server settings for an e-mail address the way
// Thunderbird does: the domain's own configuration file, then Mozilla's
// database of providers (ISPDB), then the provider behind the domain's MX
// record.
package autoconfig

import (
	"context"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"slices"
	"strings"
	"time"

	"golang.org/x/net/publicsuffix"

	"mailgate/internal/mail"
)

// Finder implements mail.Discovery.
type Finder struct {
	// HTTP is the client for the lookups; a redirect to another host is not
	// followed.
	HTTP *http.Client
	// ISPDB is the database's base address, normally
	// https://autoconfig.thunderbird.net/v1.1/.
	ISPDB string
	// LookupMX finds the mail exchangers of a domain; net.DefaultResolver's
	// when nil.
	LookupMX func(ctx context.Context, domain string) ([]*net.MX, error)
	// Ports are the ports mailgate may use; settings with others are skipped.
	Ports []int
}

var _ mail.Discovery = Finder{}

// New returns a finder with the public ISPDB. transport keeps the lookups
// away from private addresses.
func New(ports []int, transport http.RoundTripper) Finder {
	return Finder{
		HTTP: &http.Client{
			Transport: transport,
			Timeout:   5 * time.Second,
			CheckRedirect: func(r *http.Request, via []*http.Request) error {
				if len(via) > 3 || r.URL.Host != via[0].URL.Host || r.URL.Scheme != "https" {
					return http.ErrUseLastResponse
				}
				return nil
			},
		},
		ISPDB: "https://autoconfig.thunderbird.net/v1.1/",
		Ports: ports,
	}
}

// Suggest finds settings; no result is no error.
func (f Finder) Suggest(ctx context.Context, address string) (mail.Suggestion, error) {
	local, domain, ok := strings.Cut(address, "@")
	if !ok || domain == "" {
		return mail.Suggestion{}, nil
	}
	tries := []struct{ source, url string }{
		{"autoconfig", "https://autoconfig." + domain + "/mail/config-v1.1.xml?emailaddress=" + address},
		{"autoconfig", "https://" + domain + "/.well-known/autoconfig/mail/config-v1.1.xml"},
		{"ispdb", f.ISPDB + domain},
	}
	for _, t := range tries {
		if s, ok := f.fetch(ctx, t.url, address, local, domain); ok {
			s.Source = t.source
			return s, nil
		}
	}
	lookup := f.LookupMX
	if lookup == nil {
		lookup = net.DefaultResolver.LookupMX
	}
	mxs, err := lookup(ctx, domain)
	if err != nil || len(mxs) == 0 {
		return mail.Suggestion{}, nil
	}
	host := strings.TrimSuffix(strings.ToLower(mxs[0].Host), ".")
	if base, err := publicsuffix.EffectiveTLDPlusOne(host); err == nil && base != domain {
		if s, ok := f.fetch(ctx, f.ISPDB+base, address, local, domain); ok {
			s.Source = "mx"
			return s, nil
		}
	}
	return mail.Suggestion{}, nil
}

func (f Finder) fetch(ctx context.Context, url, address, local, domain string) (mail.Suggestion, bool) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
	if err != nil {
		return mail.Suggestion{}, false
	}
	resp, err := f.HTTP.Do(req)
	if err != nil {
		return mail.Suggestion{}, false
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return mail.Suggestion{}, false
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if err != nil {
		return mail.Suggestion{}, false
	}
	s, err := f.parse(body, address, local, domain)
	return s, err == nil
}

type config struct {
	Provider struct {
		Domains     []string `xml:"domain"`
		DisplayName string   `xml:"displayName"`
		Incoming    []server `xml:"incomingServer"`
		Outgoing    []server `xml:"outgoingServer"`
	} `xml:"emailProvider"`
}

type server struct {
	Type     string   `xml:"type,attr"`
	Hostname string   `xml:"hostname"`
	Port     int      `xml:"port"`
	Socket   string   `xml:"socketType"`
	Username string   `xml:"username"`
	Auth     []string `xml:"authentication"`
}

func (f Finder) parse(body []byte, address, local, domain string) (mail.Suggestion, error) {
	var c config
	if err := xml.Unmarshal(body, &c); err != nil {
		return mail.Suggestion{}, err
	}
	fill := func(s string) string {
		s = strings.ReplaceAll(s, "%EMAILADDRESS%", address)
		s = strings.ReplaceAll(s, "%EMAILLOCALPART%", local)
		return strings.ReplaceAll(s, "%EMAILDOMAIN%", domain)
	}
	pick := func(list []server, kind string) (mail.Server, string, bool) {
		for _, s := range list {
			if s.Type != kind || !f.usable(s) {
				continue
			}
			sec := mail.TLS
			if strings.EqualFold(s.Socket, "STARTTLS") {
				sec = mail.StartTLS
			}
			return mail.Server{Host: strings.ToLower(fill(s.Hostname)), Port: s.Port, Security: sec}, fill(s.Username), true
		}
		return mail.Server{}, "", false
	}
	in, user, ok1 := pick(c.Provider.Incoming, "imap")
	out, _, ok2 := pick(c.Provider.Outgoing, "smtp")
	if !ok1 || !ok2 {
		return mail.Suggestion{}, errors.New("no usable IMAP and SMTP servers")
	}
	return mail.Suggestion{Found: true, Provider: c.Provider.DisplayName, Username: user, IMAP: in, SMTP: out}, nil
}

// usable keeps encrypted servers with a password login on allowed ports.
func (f Finder) usable(s server) bool {
	if !strings.EqualFold(s.Socket, "SSL") && !strings.EqualFold(s.Socket, "STARTTLS") {
		return false
	}
	if s.Hostname == "" || (len(f.Ports) > 0 && !slices.Contains(f.Ports, s.Port)) {
		return false
	}
	if len(s.Auth) == 0 {
		return true
	}
	for _, a := range s.Auth {
		if a == "password-cleartext" || a == "password-encrypted" || a == "plain" {
			return true
		}
	}
	return false
}

// String is for logs.
func (f Finder) String() string { return fmt.Sprintf("autoconfig via %s", f.ISPDB) }
