// Package push tells people on their devices that a draft waits for them
// (Web Push). A subscription belongs to one person; the push service of
// their browser delivers the notification.
package push

import (
	"context"
	"log/slog"
	"net/url"
	"strings"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

// Hosts of the browsers' push services. Endpoints elsewhere are refused,
// so nobody makes mailgate post to an address of their choice.
var services = []string{
	"fcm.googleapis.com", "updates.push.services.mozilla.com", "push.services.mozilla.com",
	".push.apple.com", ".notify.windows.com", "web.push.apple.com",
}

const maxPerAccount = 20

// Subscription is one device.
type Subscription struct {
	ID        uuid.UUID
	AccountID uuid.UUID
	Endpoint  string
	P256dh    string
	Auth      string
	UserAgent string
	CreatedAt time.Time
}

// NewSubscription checks what a browser handed over.
func NewSubscription(id uuid.UUID, actor kernel.Actor, endpoint, p256dh, auth, agent string, now time.Time) (Subscription, error) {
	if actor.Agent() {
		return Subscription{}, kernel.Fail(kernel.Forbidden, "only a person can subscribe a device")
	}
	u, err := url.Parse(endpoint)
	if err != nil || u.Scheme != "https" || len(endpoint) > 1000 || !known(u.Hostname()) {
		return Subscription{}, kernel.Fail(kernel.Invalid, "this browser's push service is not supported")
	}
	if p256dh == "" || auth == "" || len(p256dh) > 200 || len(auth) > 100 {
		return Subscription{}, kernel.Fail(kernel.Invalid, "the subscription keys are missing")
	}
	if len(agent) > 200 {
		agent = agent[:200]
	}
	return Subscription{ID: id, AccountID: actor.ID, Endpoint: endpoint, P256dh: p256dh, Auth: auth, UserAgent: agent, CreatedAt: now}, nil
}

func known(host string) bool {
	host = strings.ToLower(host)
	for _, s := range services {
		if host == s || strings.HasPrefix(s, ".") && strings.HasSuffix(host, s) {
			return true
		}
	}
	return false
}

// Message is what a notification shows; the service worker of the web app
// reads it.
type Message struct {
	Title   string `json:"title"`
	Body    string `json:"body"`
	URL     string `json:"url"`
	Tag     string `json:"tag,omitempty"`
	DraftID string `json:"draft_id,omitempty"`
	Version int64  `json:"version,omitempty"`
}

// Store keeps subscriptions; methods see only the actor's own.
type Store interface {
	// Save adds or replaces the subscription of an endpoint.
	Save(ctx context.Context, s Subscription, max int) error
	Delete(ctx context.Context, actor kernel.Actor, endpoint string) error
	ForAccount(ctx context.Context, account uuid.UUID) ([]Subscription, error)
	// Gone deletes a subscription the push service no longer knows.
	Gone(ctx context.Context, id uuid.UUID) error
}

// Accounts knows whether an account is active; another module keeps them.
type Accounts interface {
	Active(ctx context.Context, account uuid.UUID) (bool, error)
}

// Sender delivers to a push service. Gone reports an endpoint that no
// longer exists.
type Sender interface {
	Send(ctx context.Context, s Subscription, m Message) (gone bool, err error)
	PublicKey() string
}

// Service holds the use cases. A nil Sender means push is not set up.
type Service struct {
	Store    Store
	Accounts Accounts
	Sender   Sender
	Now      kernel.Clock
	NewID    kernel.IDs
}

// Enabled reports whether push is set up.
func (s *Service) Enabled() bool { return s.Sender != nil }

// Key is the VAPID public key the browser subscribes with.
func (s *Service) Key() string {
	if s.Sender == nil {
		return ""
	}
	return s.Sender.PublicKey()
}

// Subscribe stores a device.
func (s *Service) Subscribe(ctx context.Context, actor kernel.Actor, endpoint, p256dh, auth, agent string) error {
	if s.Sender == nil {
		return kernel.Fail(kernel.Precondition, "push is not set up on this server")
	}
	sub, err := NewSubscription(s.NewID(), actor, endpoint, p256dh, auth, agent, s.Now())
	if err != nil {
		return err
	}
	return s.Store.Save(ctx, sub, maxPerAccount)
}

// Unsubscribe forgets a device.
func (s *Service) Unsubscribe(ctx context.Context, actor kernel.Actor, endpoint string) error {
	return s.Store.Delete(ctx, actor, endpoint)
}

// Notify sends to every device of an account, unless it is disabled: its
// devices stay subscribed and hear from us again once it is enabled.
// Failures are logged; a notification is a courtesy, the outbox is the
// record.
func (s *Service) Notify(ctx context.Context, account uuid.UUID, m Message) int {
	if s.Sender == nil {
		return 0
	}
	if active, err := s.Accounts.Active(ctx, account); err != nil || !active {
		if err != nil {
			slog.Error("push: account not read", "err", err)
		}
		return 0
	}
	subs, err := s.Store.ForAccount(ctx, account)
	if err != nil {
		slog.Error("push: subscriptions not read", "err", err)
		return 0
	}
	sent := 0
	for _, sub := range subs {
		gone, err := s.Sender.Send(ctx, sub, m)
		switch {
		case gone:
			_ = s.Store.Gone(ctx, sub.ID)
		case err != nil:
			slog.Warn("push not delivered", "err", err)
		default:
			sent++
		}
	}
	return sent
}
