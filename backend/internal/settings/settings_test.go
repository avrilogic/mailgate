package settings

import (
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

func TestChange(t *testing.T) {
	admin := kernel.Actor{ID: uuid.NewV7(), Admin: true}
	s := Restore(Data{}, Values{MaxAttachmentMB: 15})
	if got := s.Effective().MaxAttachmentMB; got != 15 {
		t.Errorf("nothing chosen: %d", got)
	}
	for _, bad := range []int{-1, 101} {
		if err := s.Change(admin, Values{MaxAttachmentMB: bad}, time.Time{}); !kernel.Is(err, kernel.Invalid) {
			t.Errorf("%d MB: %v", bad, err)
		}
	}
	for name, actor := range map[string]kernel.Actor{
		"no admin": {ID: uuid.NewV7()}, "an admin's agent": {ID: uuid.NewV7(), Admin: true, Connection: uuid.NewV7()},
	} {
		if err := s.Change(actor, Values{MaxAttachmentMB: 20}, time.Time{}); !kernel.Is(err, kernel.Forbidden) {
			t.Errorf("%s: %v", name, err)
		}
	}
	if err := s.Change(admin, Values{MaxAttachmentMB: 40}, time.Time{}); err != nil || s.Effective().MaxAttachmentMB != 40 {
		t.Errorf("chosen: %d %v", s.Effective().MaxAttachmentMB, err)
	}
	if err := s.Change(admin, Values{}, time.Time{}); err != nil || s.Effective().MaxAttachmentMB != 15 {
		t.Errorf("back to the default: %d %v", s.Effective().MaxAttachmentMB, err)
	}
	for _, bad := range []int{0, -1, 101} {
		if _, err := New(nil, nil, nil, Values{MaxAttachmentMB: bad}); err == nil {
			t.Errorf("a default of %d MB is allowed", bad)
		}
	}
}
