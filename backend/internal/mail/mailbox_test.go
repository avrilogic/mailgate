package mail

import (
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

var now = time.Date(2026, 12, 15, 12, 0, 0, 0, time.UTC)

func settings() Settings {
	return Settings{
		Name: "Work", Address: "Jean <JEAN@example.com>",
		IMAP: Server{Host: "MX.example.com", Port: 993, Security: TLS},
		SMTP: Server{Host: "mx.example.com", Port: 587, Security: StartTLS},
	}
}

func TestNewMailboxDefaults(t *testing.T) {
	m, err := NewMailbox(uuid.NewV7(), uuid.NewV7(), settings(), []byte("x"), Folders{Sent: "Gesendet"}, now)
	if err != nil {
		t.Fatal(err)
	}
	d := m.Data()
	if d.Address != "jean@example.com" || d.Username != "jean@example.com" || d.IMAP.Host != "mx.example.com" {
		t.Errorf("cleaned: %+v", d)
	}
	if d.Level != LevelApprove || d.SentCopy != SentAppend || d.DraftsFolder != "Drafts" || d.SentFolder != "Gesendet" {
		t.Errorf("defaults: %+v", d)
	}
}

func TestSettingsRefused(t *testing.T) {
	for name, change := range map[string]func(*Settings){
		"no name":        func(s *Settings) { s.Name = " " },
		"bad address":    func(s *Settings) { s.Address = "nobody" },
		"no host":        func(s *Settings) { s.IMAP.Host = "" },
		"host with path": func(s *Settings) { s.SMTP.Host = "mx/x" },
		"bad port":       func(s *Settings) { s.SMTP.Port = 0 },
		"bad security":   func(s *Settings) { s.IMAP.Security = "plain" },
		"bad level":      func(s *Settings) { s.Level = "everything" },
		"bad limit":      func(s *Settings) { s.DailyLimit = -1 },
		"bad domain":     func(s *Settings) { s.Allowlist = []string{"@x"} },
		"bad entry":      func(s *Settings) { s.Allowlist = []string{"not an address"} },
	} {
		s := settings()
		change(&s)
		if _, err := NewMailbox(uuid.NewV7(), uuid.NewV7(), s, nil, Folders{}, now); !kernel.Is(err, kernel.Invalid) {
			t.Errorf("%s: %v", name, err)
		}
	}
}

func TestSendDecision(t *testing.T) {
	s := settings()
	s.Allowlist = []string{"Anna@Friends.test", "@family.test", "anna@friends.test"}
	m, _ := NewMailbox(uuid.NewV7(), uuid.NewV7(), s, nil, Folders{}, now)
	if got := m.Data().Allowlist; len(got) != 2 || got[0] != "anna@friends.test" {
		t.Errorf("allowlist cleaned: %v", got)
	}
	for level, want := range map[Level]map[string]Decision{
		LevelRead:      {"anna@friends.test": 0},
		LevelDrafts:    {"anna@friends.test": 0},
		LevelApprove:   {"anna@friends.test": NeedsApproval},
		LevelAllowlist: {"anna@friends.test": SendNow, "MOM@family.test": SendNow, "boss@work.test": NeedsApproval, "": NeedsApproval},
		LevelDirect:    {"anna@friends.test": SendNow, "boss@work.test": SendNow, "": NeedsApproval},
	} {
		s.Level = level
		if err := m.Change(s, nil, now); err != nil {
			t.Fatal(err)
		}
		for to, w := range want {
			var rcpts []string
			if to != "" {
				rcpts = []string{to}
			}
			got, err := m.SendDecision(rcpts, 0)
			if w == 0 && !kernel.Is(err, kernel.Forbidden) || w != 0 && (err != nil || got != w) {
				t.Errorf("%s to %q: %v %v, want %v", level, to, got, err, w)
			}
		}
		if err := m.MayDraft(); (level == LevelRead) != kernel.Is(err, kernel.Forbidden) {
			t.Errorf("%s drafts: %v", level, err)
		}
	}
	// Several recipients: all must be allowed.
	s.Level = LevelAllowlist
	if err := m.Change(s, nil, now); err != nil {
		t.Fatal(err)
	}
	if got, _ := m.SendDecision([]string{"anna@friends.test", "boss@work.test"}, 0); got != NeedsApproval {
		t.Errorf("mixed recipients: %v", got)
	}
}

func TestNeedsCheck(t *testing.T) {
	m, _ := NewMailbox(uuid.NewV7(), uuid.NewV7(), settings(), nil, Folders{}, now)
	s := settings()
	s.Name = "Renamed"
	s.Level = LevelDrafts
	if m.NeedsCheck(s, false) {
		t.Error("a new name or level needs no login test")
	}
	if !m.NeedsCheck(s, true) {
		t.Error("a new password does")
	}
	s.SMTP.Port = 465
	if !m.NeedsCheck(s, false) {
		t.Error("a new server does")
	}
}
