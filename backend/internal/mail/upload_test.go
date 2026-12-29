package mail

import (
	"encoding/hex"
	"strings"
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

var (
	uploadStart = time.Date(2026, 12, 29, 12, 0, 0, 0, time.UTC)
	someSum     = hex.EncodeToString(make([]byte, 32))
)

func upload(t *testing.T, size int64, sum string) *Upload {
	t.Helper()
	u, err := NewUpload(uuid.NewV7(), kernel.Actor{ID: uuid.NewV7()}, []byte("hash"), "a.pdf", "", size, sum, limits, uploadStart)
	if err != nil {
		t.Fatal(err)
	}
	return u
}

// Every action in every state.
func TestUploadStates(t *testing.T) {
	now := uploadStart.Add(time.Minute)
	actions := map[string]func(*Upload) error{
		"receive":  func(u *Upload) error { return u.Receive(-1, uuid.NewV7(), limits, now) },
		"received": func(u *Upload) error { return u.Received(Incoming{}, 5, someSum, limits, now) },
		"failed":   func(u *Upload) error { u.Failed(); return nil },
		"use":      func(u *Upload) error { _, _, err := u.Use(uuid.NewV7(), "", now); return err },
	}
	for _, c := range []struct {
		state  UploadState
		action string
		want   UploadState
		refuse bool
	}{
		{UploadOpen, "receive", UploadReceiving, false},
		{UploadOpen, "received", UploadOpen, true},
		{UploadOpen, "failed", UploadOpen, false},
		{UploadOpen, "use", UploadOpen, true},
		{UploadReceiving, "receive", UploadReceiving, true},
		{UploadReceiving, "received", UploadStored, false},
		{UploadReceiving, "failed", UploadOpen, false},
		{UploadReceiving, "use", UploadReceiving, true},
		{UploadStored, "receive", UploadStored, true},
		{UploadStored, "received", UploadStored, true},
		{UploadStored, "failed", UploadStored, false},
		{UploadStored, "use", UploadUsed, false},
		{UploadUsed, "receive", UploadUsed, true},
		{UploadUsed, "received", UploadUsed, true},
		{UploadUsed, "failed", UploadUsed, false},
		{UploadUsed, "use", UploadUsed, true},
	} {
		u := upload(t, 0, "")
		u.d.State, u.d.ReceivingSince = c.state, now
		err := actions[c.action](u)
		if (err != nil) != c.refuse || (c.refuse && !kernel.Is(err, kernel.Precondition)) || u.d.State != c.want {
			t.Errorf("%s in %s: %s, %v", c.action, c.state, u.d.State, err)
		}
	}
}

func TestUploadTimes(t *testing.T) {
	u := upload(t, 0, "")
	if err := u.Receive(-1, uuid.NewV7(), limits, uploadStart.Add(uploadOpenFor)); !kernel.Is(err, kernel.NotFound) {
		t.Errorf("expired ticket: %v", err)
	}
	if err := u.Receive(-1, uuid.NewV7(), limits, uploadStart); err != nil {
		t.Fatal(err)
	}
	// A transfer nobody ended counts as dead after a while.
	late := uploadStart.Add(ReceiveLimit)
	if err := u.Receive(-1, uuid.NewV7(), limits, late); err != nil || u.d.Attempt != 2 {
		t.Fatalf("take over: %v, attempt %d", err, u.d.Attempt)
	}
	if err := u.Received(Incoming{}, 5, someSum, limits, late); err != nil || !u.d.ExpiresAt.Equal(late.Add(uploadStoredFor)) {
		t.Errorf("stored until %v: %v", u.d.ExpiresAt, err)
	}
	if _, _, err := u.Use(uuid.NewV7(), "", late.Add(uploadStoredFor)); !kernel.Is(err, kernel.NotFound) {
		t.Errorf("expired file: %v", err)
	}
}

func TestUploadChecksTheFile(t *testing.T) {
	for name, c := range map[string]struct {
		size int64
		sum  string
	}{"size": {6, someSum}, "sum": {5, strings.Repeat("ab", 32)}, "empty": {0, someSum}} {
		u := upload(t, 5, someSum)
		_ = u.Receive(-1, uuid.NewV7(), limits, uploadStart)
		if err := u.Received(Incoming{}, c.size, c.sum, limits, uploadStart); !kernel.Is(err, kernel.Invalid) || u.d.State != UploadReceiving {
			t.Errorf("%s: %v, %s", name, err, u.d.State)
		}
	}
	// What a person picks brings its own name; add_attachment may change it.
	u := upload(t, 0, "")
	_ = u.Receive(-1, uuid.NewV7(), limits, uploadStart)
	if err := u.Received(Incoming{Name: "IMG_1.jpg", Type: "image/jpeg"}, 5, someSum, limits, uploadStart); err != nil {
		t.Fatal(err)
	}
	if _, _, err := u.Use(uuid.NewV7(), "../x", uploadStart); !kernel.Is(err, kernel.Invalid) || u.d.State != UploadStored {
		t.Errorf("a refused name must not use the upload up: %v, %s", err, u.d.State)
	}
	if f, _, err := u.Use(uuid.NewV7(), "Foto.jpg", uploadStart); err != nil || f.Name != "Foto.jpg" || f.Type != "image/jpeg" || f.Size != 5 || f.SHA256 != someSum {
		t.Errorf("use: %+v %v", f, err)
	}
}

func TestNewUploadAndNames(t *testing.T) {
	actor := kernel.Actor{ID: uuid.NewV7()}
	try := func(name, typ string, size int64, sum string) (*Upload, error) {
		return NewUpload(uuid.NewV7(), actor, nil, name, typ, size, sum, limits, uploadStart)
	}
	for _, n := range []string{"", ".", "..", "../x", `a\b`, "a\r\nBcc: x", "gnp\u202efdp.exe", "a\xff", strings.Repeat("a", 201)} {
		if _, err := try(n, "", 0, ""); !kernel.Is(err, kernel.Invalid) {
			t.Errorf("name %q is allowed: %v", n, err)
		}
	}
	for _, sum := range []string{"abc", strings.Repeat("z", 64)} {
		if _, err := try("a", "", 0, sum); !kernel.Is(err, kernel.Invalid) {
			t.Errorf("sum %q is allowed: %v", sum, err)
		}
	}
	if _, err := try("a", "", limits.File+1, ""); !kernel.Is(err, kernel.Invalid) || !strings.Contains(err.Error(), "15 MB (15728640 bytes)") {
		t.Errorf("too large: %v", err)
	}
	if _, err := try("a", "", -1, ""); !kernel.Is(err, kernel.Invalid) {
		t.Errorf("negative size: %v", err)
	}
	for _, c := range [][3]string{
		{"Übersicht (2026).pdf", "", "application/pdf"}, {"a.pdf", "nonsense", "application/pdf"},
		{"a.unknownext", "", "application/octet-stream"}, {"a.zip", "application/zip", "application/zip"},
		{"a.zip", "application/zip\r\nBcc: x", "application/octet-stream"},
	} {
		if u, err := try(c[0], c[1], limits.File, strings.ToUpper(strings.Repeat("ab", 32))); err != nil || u.d.Type != c[2] {
			// Windows knows more endings than the container.
			if err != nil || c[0] != "a.zip" || strings.ContainsAny(u.d.Type, "\r\n") {
				t.Errorf("%v: %+v %v", c, u, err)
			}
		}
	}
}

// Received mail may bring disguised names; they are cleaned, not refused.
func TestNewAttachmentCleansNames(t *testing.T) {
	f, err := NewAttachment(uuid.NewV7(), "C:\\x\\gnp\u202e\".exe", "", []byte("abc"), limits.File)
	if err != nil || f.Name != "gnp.exe" || f.SHA256 != "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" {
		t.Errorf("%+v %v", f.AttachmentInfo, err)
	}
}
