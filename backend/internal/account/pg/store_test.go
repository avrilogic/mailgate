package pg_test

import (
	"context"
	"testing"
	"time"
	"uuid"

	"mailgate/internal/account"
	"mailgate/internal/account/pg"
	"mailgate/internal/kernel"
	"mailgate/internal/platform/testdb"
)

func TestAccountsAndSessions(t *testing.T) {
	ctx, s := context.Background(), pg.NewStore(testdb.New(t))
	now := time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)
	a := account.Account{ID: uuid.NewV7(), Version: 1, Email: "a@example.test", Name: "A", PasswordHash: "h", CreatedAt: now}
	if err := s.Insert(ctx, a); err != nil {
		t.Fatal(err)
	}
	twin := a
	twin.ID = uuid.NewV7()
	if err := s.Insert(ctx, twin); !kernel.Is(err, kernel.Exists) {
		t.Errorf("same e-mail twice: %v", err)
	}
	if _, err := s.ByEmail(ctx, "b@example.test"); !kernel.Is(err, kernel.NotFound) {
		t.Errorf("unknown e-mail: %v", err)
	}

	start := func(token string, at time.Time) {
		t.Helper()
		if err := s.StartSession(ctx, account.Session{TokenHash: []byte(token), AccountID: a.ID, CreatedAt: at, ExpiresAt: at.Add(time.Hour)}, a.Version); err != nil {
			t.Fatal(err)
		}
	}
	signedIn := func(token string, at time.Time) bool {
		t.Helper()
		got, err := s.BySession(ctx, []byte(token), at)
		if err != nil && !kernel.Is(err, kernel.NotFound) {
			t.Fatal(err)
		}
		return err == nil && got.ID == a.ID
	}
	start("one", now)
	start("two", now)
	if !signedIn("one", now) || signedIn("one", now.Add(time.Hour)) || signedIn("other", now) {
		t.Error("a session counts until it expires")
	}
	a.PasswordHash = "new"
	if err := s.SavePassword(ctx, a, []byte("two")); err != nil {
		t.Fatal(err)
	}
	if signedIn("one", now) || !signedIn("two", now) {
		t.Error("a new password ends the other sessions and keeps this one")
	}
	if got, _ := s.ByEmail(ctx, a.Email); got.PasswordHash != "new" {
		t.Errorf("hash %q", got.PasswordHash)
	}
	// What was decided on the old state does not count any more.
	late := account.Session{TokenHash: []byte("late"), AccountID: a.ID, CreatedAt: now, ExpiresAt: now.Add(time.Hour)}
	if err := s.StartSession(ctx, late, a.Version); !kernel.Is(err, kernel.Conflict) || signedIn("late", now) {
		t.Errorf("a session for the old password: %v", err)
	}
	if err := s.SavePassword(ctx, a, []byte("two")); !kernel.Is(err, kernel.Conflict) {
		t.Errorf("a change of the old state: %v", err)
	}
	if err := s.EndSession(ctx, []byte("two")); err != nil || signedIn("two", now) {
		t.Errorf("sign-out: %v", err)
	}
}

// Two admins who disable themselves at the same moment both counted two.
func TestOneAdminStays(t *testing.T) {
	ctx, s := context.Background(), pg.NewStore(testdb.New(t))
	now := time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)
	var both [2]account.Account
	for i, email := range []string{"a@example.test", "b@example.test"} {
		both[i] = account.Account{ID: uuid.NewV7(), Version: 1, Email: email, Name: "A", Admin: true, CreatedAt: now}
		if err := s.Insert(ctx, both[i]); err != nil {
			t.Fatal(err)
		}
		if err := both[i].Disable(kernel.Actor{ID: both[i].ID, Admin: true}, 2, now); err != nil {
			t.Fatal(err)
		}
	}
	errs := make(chan error, 2)
	for _, a := range both {
		go func() { errs <- s.EndAccess(ctx, a, 2) }()
	}
	one, two := <-errs, <-errs
	if one != nil {
		one, two = two, one
	}
	if one != nil || !kernel.Is(two, kernel.Conflict) {
		t.Errorf("one must go through and one not: %v, %v", one, two)
	}
}
