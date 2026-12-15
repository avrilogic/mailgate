package seal

import (
	"bytes"
	"testing"
	"uuid"
)

func TestSealOpen(t *testing.T) {
	b, err := New(bytes.Repeat([]byte{7}, 32))
	if err != nil {
		t.Fatal(err)
	}
	a, other := uuid.NewV7(), uuid.NewV7()
	s1, _ := b.Seal(a, "app password")
	s2, _ := b.Seal(a, "app password")
	if bytes.Equal(s1, s2) {
		t.Error("two seals of the same value must differ")
	}
	if bytes.Contains(s1, []byte("app password")) {
		t.Error("the sealed value shows the secret")
	}
	if got, err := b.Open(a, s1); err != nil || got != "app password" {
		t.Errorf("open: %q %v", got, err)
	}
	if _, err := b.Open(other, s1); err == nil {
		t.Error("a value sealed for one owner must not open for another")
	}
	s1[len(s1)-1] ^= 1
	if _, err := b.Open(a, s1); err == nil {
		t.Error("a changed value must not open")
	}
	b2, _ := New(bytes.Repeat([]byte{8}, 32))
	if _, err := b2.Open(a, s2); err == nil {
		t.Error("another key must not open it")
	}
	if _, err := New([]byte("short")); err == nil {
		t.Error("a short key must be refused")
	}
}
