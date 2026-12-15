package live

import (
	"testing"
	"uuid"
)

func TestHub(t *testing.T) {
	h := New()
	a, b := uuid.NewV7(), uuid.NewV7()
	ch, stop := h.Watch(a)
	h.Changed(b, Draft, "x")
	h.Changed(a, Draft, "1")
	if c := <-ch; c.Topic != Draft || c.ID != "1" {
		t.Errorf("got %+v", c)
	}
	select {
	case c := <-ch:
		t.Errorf("another account's change arrived: %+v", c)
	default:
	}
	for range buffer + 5 {
		h.Changed(a, Audit, "") // must not block when nobody reads
	}
	stop()
	stop()
	if h.Watchers(a) != 0 {
		t.Error("stop must forget the watcher")
	}
}
