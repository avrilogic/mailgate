package server_test

import (
	"strings"
	"testing"

	"github.com/emersion/go-imap/v2"
)

func TestOrganize(t *testing.T) {
	w := start(t)
	jean := w.person("jean@example.test")
	box := jean.mailbox("Work")
	uid := w.mail.Add(t, "INBOX", bankMail)
	s, _ := jean.agent(box)

	if _, msg := tool(t, s, "mark_message", map[string]any{"mailbox_id": box, "uid": uid, "set": []string{"seen", "flagged"}}); msg != "" {
		t.Fatal(msg)
	}
	out, _ := tool(t, s, "search_messages", map[string]any{"mailbox_id": box})
	m := out["messages"].([]any)[0].(map[string]any)
	if flags := m["flags"].([]any); len(flags) != 2 {
		t.Errorf("flags: %v", flags)
	}
	if _, msg := tool(t, s, "mark_message", map[string]any{"mailbox_id": box, "uid": uid, "set": []string{"deleted"}}); !strings.Contains(msg, "unknown flag") {
		t.Errorf("only known flags: %q", msg)
	}
	if _, msg := tool(t, s, "move_message", map[string]any{"mailbox_id": box, "uid": uid, "to_folder": "Archive"}); msg != "" {
		t.Fatal(msg)
	}
	if count(t, w, "INBOX") != 0 || count(t, w, "Archive") != 1 {
		t.Errorf("after move: inbox %d, archive %d", count(t, w, "INBOX"), count(t, w, "Archive"))
	}
	out, _ = tool(t, s, "search_messages", map[string]any{"mailbox_id": box, "folder": "Archive"})
	moved := uint32(out["messages"].([]any)[0].(map[string]any)["uid"].(float64))
	if _, msg := tool(t, s, "delete_message", map[string]any{"mailbox_id": box, "folder": "Archive", "uid": moved}); msg != "" {
		t.Fatal(msg)
	}
	if count(t, w, "Archive") != 0 || count(t, w, "Trash") != 1 {
		t.Errorf("after delete: archive %d, trash %d", count(t, w, "Archive"), count(t, w, "Trash"))
	}
	jean.level(box, "SEND_LEVEL_READ")
	if _, msg := tool(t, s, "delete_message", map[string]any{"mailbox_id": box, "folder": "Trash", "uid": 1}); !strings.Contains(msg, "reading only") {
		t.Errorf("read level: %q", msg)
	}
	_ = imap.FlagSeen
}
