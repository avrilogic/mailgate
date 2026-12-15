// Package webpush delivers notifications with VAPID through the browsers'
// push services.
package webpush

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"

	wp "github.com/SherClockHolmes/webpush-go"

	"mailgate/internal/push"
)

// Sender implements push.Sender.
type Sender struct {
	public, private string
	// Subject is who the push services can contact: a mailto: or https:
	// address of the operator.
	Subject string
	HTTP    *http.Client
}

var _ push.Sender = (*Sender)(nil)

// FromKeys reads what Generate wrote: the private key, then the public key,
// separated by white space or a comma (env files).
func FromKeys(b []byte, subject string, transport http.RoundTripper) (*Sender, error) {
	lines := strings.FieldsFunc(strings.Trim(strings.TrimSpace(string(b)), `"'`), func(r rune) bool {
		return r == ',' || r == ' ' || r == '\n' || r == '\r' || r == '\t'
	})
	if len(lines) != 2 {
		return nil, errors.New("the VAPID key file must hold the private and the public key, separated by white space or a comma; make it with `mailgate vapid-keys`")
	}
	return &Sender{private: lines[0], public: lines[1], Subject: subject, HTTP: &http.Client{Transport: transport, Timeout: 10 * time.Second}}, nil
}

// Generate makes a new key pair in the file format of FromFile.
func Generate() (string, error) {
	private, public, err := wp.GenerateVAPIDKeys()
	if err != nil {
		return "", err
	}
	return private + "\n" + public + "\n", nil
}

// PublicKey is what browsers subscribe with.
func (s *Sender) PublicKey() string { return s.public }

// Send delivers one message.
func (s *Sender) Send(ctx context.Context, sub push.Subscription, m push.Message) (bool, error) {
	body, _ := json.Marshal(m)
	resp, err := wp.SendNotificationWithContext(ctx, body, &wp.Subscription{
		Endpoint: sub.Endpoint, Keys: wp.Keys{P256dh: sub.P256dh, Auth: sub.Auth},
	}, &wp.Options{
		HTTPClient: s.HTTP, Subscriber: s.Subject, VAPIDPublicKey: s.public, VAPIDPrivateKey: s.private,
		TTL: 24 * 3600, Urgency: wp.UrgencyHigh, Topic: topic(m.Tag),
	})
	if err != nil {
		return false, err
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
	switch {
	case resp.StatusCode == http.StatusNotFound || resp.StatusCode == http.StatusGone:
		return true, nil
	case resp.StatusCode >= 300:
		return false, fmt.Errorf("push service answered %d", resp.StatusCode)
	}
	return false, nil
}

// topic replaces an older notification about the same thing; at most 32
// URL-safe characters.
func topic(tag string) string {
	tag = strings.Map(func(r rune) rune {
		if r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '-' || r == '_' {
			return r
		}
		return -1
	}, tag)
	if len(tag) > 32 {
		tag = tag[:32]
	}
	return tag
}
