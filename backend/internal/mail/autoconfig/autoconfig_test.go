package autoconfig

import (
	"context"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"mailgate/internal/mail"
)

const ispdb = `<?xml version="1.0"?>
<clientConfig version="1.1"><emailProvider id="example.net">
<domain>example.net</domain><displayName>Example Mail</displayName>
<incomingServer type="pop3"><hostname>pop.example.net</hostname><port>995</port><socketType>SSL</socketType></incomingServer>
<incomingServer type="imap"><hostname>imap.example.net</hostname><port>143</port><socketType>plain</socketType></incomingServer>
<incomingServer type="imap"><hostname>imap.example.net</hostname><port>993</port><socketType>SSL</socketType><username>%EMAILADDRESS%</username><authentication>password-cleartext</authentication></incomingServer>
<outgoingServer type="smtp"><hostname>smtp.example.net</hostname><port>587</port><socketType>STARTTLS</socketType><username>%EMAILLOCALPART%</username></outgoingServer>
</emailProvider></clientConfig>`

func TestSuggest(t *testing.T) {
	db := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.HasSuffix(r.URL.Path, "/example.net") {
			_, _ = w.Write([]byte(ispdb))
			return
		}
		http.NotFound(w, r)
	}))
	defer db.Close()
	f := Finder{
		HTTP: db.Client(), ISPDB: db.URL + "/v1.1/", Ports: []int{465, 587, 993},
		LookupMX: func(_ context.Context, domain string) ([]*net.MX, error) {
			if domain == "custom.test" {
				return []*net.MX{{Host: "mx01.example.net.", Pref: 10}}, nil
			}
			return nil, &net.DNSError{IsNotFound: true}
		},
	}
	ctx := context.Background()

	s, err := f.Suggest(ctx, "jean@example.net")
	want := mail.Suggestion{
		Found: true, Source: "ispdb", Provider: "Example Mail", Username: "jean@example.net",
		IMAP: mail.Server{Host: "imap.example.net", Port: 993, Security: mail.TLS},
		SMTP: mail.Server{Host: "smtp.example.net", Port: 587, Security: mail.StartTLS},
	}
	if err != nil || s != want {
		t.Errorf("ispdb:\n got %+v %v\nwant %+v", s, err, want)
	}
	s, err = f.Suggest(ctx, "jean@custom.test")
	want.Source = "mx"
	want.Username = "jean@custom.test"
	if err != nil || s != want {
		t.Errorf("mx:\n got %+v %v\nwant %+v", s, err, want)
	}
	if s, err := f.Suggest(ctx, "jean@nothing.test"); err != nil || s.Found {
		t.Errorf("nothing found must be no error: %+v %v", s, err)
	}
}
