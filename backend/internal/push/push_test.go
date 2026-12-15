package push

import (
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

func TestNewSubscription(t *testing.T) {
	me := kernel.Actor{ID: uuid.NewV7()}
	now := time.Now()
	ok := []string{"https://fcm.googleapis.com/fcm/send/x", "https://web.push.apple.com/abc", "https://wns2-db5p.notify.windows.com/w/?token=x", "https://updates.push.services.mozilla.com/wpush/v2/x"}
	for _, e := range ok {
		if _, err := NewSubscription(uuid.NewV7(), me, e, "k", "a", "", now); err != nil {
			t.Errorf("%s: %v", e, err)
		}
	}
	for _, e := range []string{"http://fcm.googleapis.com/x", "https://evil.test/x", "https://127.0.0.1/x", "https://fcm.googleapis.com.evil.test/x"} {
		if _, err := NewSubscription(uuid.NewV7(), me, e, "k", "a", "", now); !kernel.Is(err, kernel.Invalid) {
			t.Errorf("%s must be refused: %v", e, err)
		}
	}
	agent := kernel.Actor{ID: me.ID, Connection: uuid.NewV7()}
	if _, err := NewSubscription(uuid.NewV7(), agent, ok[0], "k", "a", "", now); !kernel.Is(err, kernel.Forbidden) {
		t.Errorf("agents do not subscribe: %v", err)
	}
}
