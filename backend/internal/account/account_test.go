package account_test

import (
	"testing"
	"time"
	"uuid"

	"mailgate/internal/account"
	"mailgate/internal/kernel"
)

// Every action in every state, by everybody.
func TestDisableAndEnable(t *testing.T) {
	now := time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)
	admin := kernel.Actor{ID: uuid.NewV7(), Admin: true}
	person := kernel.Actor{ID: uuid.NewV7()}
	const ok = kernel.Kind(0)
	for _, c := range []struct {
		name     string
		isAdmin  bool
		disabled bool
		by       kernel.Actor
		admins   int
		disable  kernel.Kind
		enable   kernel.Kind
	}{
		{"active", false, false, admin, 1, ok, kernel.Precondition},
		{"disabled", false, true, admin, 1, kernel.Precondition, ok},
		{"one of two admins", true, false, admin, 2, ok, kernel.Precondition},
		{"the last admin", true, false, admin, 1, kernel.Precondition, kernel.Precondition},
		{"a disabled admin", true, true, admin, 1, kernel.Precondition, ok},
		{"active, by a person", false, false, person, 1, kernel.Forbidden, kernel.Forbidden},
		{"disabled, by a person", false, true, person, 1, kernel.Forbidden, kernel.Forbidden},
	} {
		before := account.Account{ID: uuid.NewV7(), Admin: c.isAdmin}
		if c.disabled {
			before.DisabledAt = now.Add(-time.Hour)
		}
		check := func(action string, a account.Account, err error, want kernel.Kind, active bool) {
			t.Helper()
			switch {
			case want == ok && (err != nil || a.Active() != active):
				t.Errorf("%s: %s: active %v, %v", c.name, action, a.Active(), err)
			case want != ok && (!kernel.Is(err, want) || a != before):
				t.Errorf("%s: %s must be refused and change nothing: %+v, %v", c.name, action, a, err)
			}
		}
		a := before
		check("disable", a, a.Disable(c.by, c.admins, now), c.disable, false)
		a = before
		check("enable", a, a.Enable(c.by), c.enable, true)
	}
}

func TestThrottle(t *testing.T) {
	var th account.Throttle
	now := time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)
	for i := range 10 {
		if th.Blocked("a", now) {
			t.Fatalf("blocked after %d failures", i)
		}
		th.Failed("a", now.Add(time.Duration(i)*time.Second))
	}
	if !th.Blocked("a", now.Add(time.Minute)) || th.Blocked("b", now) {
		t.Error("ten failures block this key and no other")
	}
	if th.Blocked("a", now.Add(15*time.Minute)) {
		t.Error("the block must end with the window")
	}
	th.Succeeded("a")
	if th.Blocked("a", now.Add(time.Minute)) {
		t.Error("a success forgets the failures")
	}
}

// Keys are dropped when their window has passed, not while it runs.
func TestThrottleForgets(t *testing.T) {
	var th account.Throttle
	now := time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)
	for range 10 {
		th.Failed("a", now)
	}
	th.Failed("b", now.Add(2*time.Minute))
	if !th.Blocked("a", now.Add(2*time.Minute)) {
		t.Error("cleaning up must not free a blocked key")
	}
	th.Failed("b", now.Add(time.Hour))
	if th.Blocked("a", now) {
		t.Error("a key whose window has passed must be gone")
	}
}
