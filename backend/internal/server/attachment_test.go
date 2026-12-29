package server_test

import (
	"encoding/base64"
	"fmt"
	"strings"
	"testing"

	"github.com/modelcontextprotocol/go-sdk/mcp"
)

const withPDF = "From: Bank <info@bank.test>\r\nTo: jean@example.test\r\nSubject: Invoice\r\n" +
	"Date: Mon, 14 Dec 2026 10:00:00 +0000\r\nMessage-ID: <9@bank.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n" +
	"--B\r\nContent-Type: text/plain\r\n\r\nYour invoice.\r\n" +
	"--B\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"invoice.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjcgaW52b2ljZQ==\r\n" +
	"--B--\r\n"

func TestAttachmentsThroughAgent(t *testing.T) {
	w := start(t)
	jean := w.person("jean@example.test")
	box := jean.mailbox("Work")
	uid := w.mail.Add(t, "INBOX", withPDF)
	s, _ := jean.agent(box)

	out, msg := tool(t, s, "get_message", map[string]any{"mailbox_id": box, "uid": uid})
	files, _ := out["attachments"].([]any)
	if msg != "" || len(files) != 1 {
		t.Fatalf("get_message: %v %s", out, msg)
	}
	id := fmt.Sprint(files[0].(map[string]any)["id"])

	res, err := s.CallTool(ctx, &mcp.CallToolParams{Name: "get_attachment", Arguments: map[string]any{"mailbox_id": box, "uid": uid, "attachment_id": id}})
	if err != nil || res.IsError || len(res.Content) != 2 {
		t.Fatalf("get_attachment: %+v %v", res, err)
	}
	r, ok := res.Content[1].(*mcp.EmbeddedResource)
	if !ok || r.Resource.MIMEType != "application/pdf" || string(r.Resource.Blob) != "%PDF-1.7 invoice" {
		t.Errorf("pdf as resource: %#v", res.Content[1])
	}

	jean.levelLimit(box, "SEND_LEVEL_DIRECT", 0)
	d, _ := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"tax@advisor.test"}, "subject": "Invoice", "text": "Attached."})
	d, msg = draftOf(t, s, "forward_attachment", map[string]any{"draft_id": d.ID, "version": d.Version, "mailbox_id": box, "uid": uid, "attachment_id": id})
	if msg != "" {
		t.Fatal(msg)
	}
	d, msg = draftOf(t, s, "add_attachment", map[string]any{"draft_id": d.ID, "version": d.Version, "name": "note.txt", "data": base64.StdEncoding.EncodeToString([]byte("hello"))})
	if msg != "" {
		t.Fatal(msg)
	}
	d, _ = draftOf(t, s, "send_draft", map[string]any{"draft_id": d.ID, "version": d.Version})
	if d.State != "sent" {
		t.Fatalf("send: %+v", d)
	}
	sent := w.mail.Sent()
	data := string(sent[len(sent)-1].Data)
	for _, want := range []string{"invoice.pdf", "JVBERi0xLjcgaW52b2ljZQ==", "note.txt", "aGVsbG8=", "Content-Type: text/plain; charset=utf-8; name=note.txt"} {
		if !strings.Contains(data, want) {
			t.Errorf("sent message lacks %q", want)
		}
	}
}
