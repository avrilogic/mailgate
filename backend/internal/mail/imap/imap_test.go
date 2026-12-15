package imap_test

import (
	"context"
	"strings"
	"testing"
	"time"

	goimap "github.com/emersion/go-imap/v2"

	"mailgate/internal/kernel"
	"mailgate/internal/mail"
	"mailgate/internal/mail/imap"
	"mailgate/internal/mail/smtp"
	"mailgate/internal/platform/mailtest"
	"mailgate/internal/platform/netguard"
)

var ctx = context.Background()

func setup(t *testing.T) (*mailtest.Servers, imap.Client, mail.Login) {
	s := mailtest.Start(t)
	c := imap.Client{Guard: netguard.Guard{Ports: s.Ports(), AllowPrivate: true}, TLS: s.Client}
	l := mail.Login{
		Address: mailtest.User, Username: mailtest.User, Password: mailtest.Password,
		IMAP: mail.Server{Host: "127.0.0.1", Port: s.IMAPPort, Security: mail.TLS},
		SMTP: mail.Server{Host: "127.0.0.1", Port: s.SMTPPort, Security: mail.StartTLS},
	}
	return s, c, l
}

const plain = "From: Bank <info@bank.test>\r\nTo: jean@example.test\r\nSubject: Your statement\r\n" +
	"Date: Mon, 14 Dec 2026 10:00:00 +0000\r\nMessage-ID: <1@bank.test>\r\n" +
	"Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n" +
	"Your statement is ready. Gr=C3=BC=C3=9Fe\r\n"

const multipart = "From: Anna <anna@friends.test>\r\nTo: jean@example.test\r\nSubject: Photos\r\n" +
	"Date: Tue, 15 Dec 2026 09:00:00 +0000\r\nMessage-ID: <2@friends.test>\r\nReferences: <0@friends.test> <1@friends.test>\r\n" +
	"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=XX\r\n\r\n" +
	"--XX\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><head><style>p{}</style></head><body><p>Here are <b>the photos</b>.</p><p><a href=\"https://pics.test/1\">Album</a></p><script>x()</script></body></html>\r\n" +
	"--XX\r\nContent-Type: image/jpeg\r\nContent-Disposition: attachment; filename=\"beach.jpg\"\r\nContent-Transfer-Encoding: base64\r\n\r\nAAAAAAAAAAAA\r\n" +
	"--XX--\r\n"

func TestRead(t *testing.T) {
	s, c, l := setup(t)
	u1 := s.Add(t, "INBOX", plain, goimap.FlagSeen)
	u2 := s.Add(t, "INBOX", multipart)

	found, err := c.Check(ctx, l)
	if err != nil || found.Drafts != "Drafts" || found.Sent != "Sent" {
		t.Fatalf("check: %+v %v", found, err)
	}
	folders, err := c.Folders(ctx, l)
	if err != nil || len(folders) != 5 {
		t.Fatalf("folders: %+v %v", folders, err)
	}
	for _, f := range folders {
		if f.Name == "INBOX" && (f.Special != "inbox" || f.Messages != 2 || f.Unseen != 1) {
			t.Errorf("inbox: %+v", f)
		}
	}

	list, err := c.Search(ctx, l, mail.Query{Folder: "INBOX", Limit: 10})
	if err != nil || len(list) != 2 || list[0].UID != u2 || list[1].UID != u1 {
		t.Fatalf("search, newest first: %+v %v", list, err)
	}
	if !list[0].HasAttachments || list[0].Snippet != "Here are the photos. Album <https://pics.test/1>" {
		t.Errorf("summary of the multipart message: %+v", list[0])
	}
	if list[1].Snippet != "Your statement is ready. Grüße" || list[1].From[0] != "Bank <info@bank.test>" {
		t.Errorf("summary of the plain message: %+v", list[1])
	}
	only, err := c.Search(ctx, l, mail.Query{Folder: "INBOX", From: "bank", Limit: 10})
	if err != nil || len(only) != 1 || only[0].UID != u1 {
		t.Errorf("search by sender: %+v %v", only, err)
	}
	unread, err := c.Search(ctx, l, mail.Query{Folder: "INBOX", Unread: true, Limit: 10})
	if err != nil || len(unread) != 1 || unread[0].UID != u2 {
		t.Errorf("unread: %+v %v", unread, err)
	}

	m, err := c.Message(ctx, l, "INBOX", u2, 1000)
	if err != nil {
		t.Fatal(err)
	}
	if m.Subject != "Photos" || m.MessageID != "2@friends.test" || len(m.References) != 2 {
		t.Errorf("headers: %+v", m)
	}
	if !strings.Contains(m.Text, "Here are the photos.") || strings.Contains(m.Text, "x()") || !strings.Contains(m.Text, "<https://pics.test/1>") {
		t.Errorf("text: %q", m.Text)
	}
	if len(m.Attachments) != 1 || m.Attachments[0].Name != "beach.jpg" || m.Attachments[0].Type != "image/jpeg" {
		t.Errorf("attachments: %+v", m.Attachments)
	}
	short, err := c.Message(ctx, l, "INBOX", u1, 10)
	if err != nil || !short.Truncated || len([]rune(short.Text)) != 10 {
		t.Errorf("truncated: %+v %v", short, err)
	}
	if _, err := c.Message(ctx, l, "Nope", u1, 10); !kernel.Is(err, kernel.NotFound) {
		t.Errorf("unknown folder: %v", err)
	}
	if _, err := c.Message(ctx, l, "INBOX", 999, 10); !kernel.Is(err, kernel.NotFound) {
		t.Errorf("unknown uid: %v", err)
	}
}

func TestLoginRefused(t *testing.T) {
	_, c, l := setup(t)
	l.Password = "wrong"
	_, err := c.Check(ctx, l)
	if !kernel.Is(err, kernel.Precondition) || strings.Contains(err.Error(), "wrong") {
		t.Errorf("refused login: %v", err)
	}
}

func TestSMTP(t *testing.T) {
	s, _, l := setup(t)
	c := smtp.Client{Guard: netguard.Guard{Ports: s.Ports(), AllowPrivate: true}, TLS: s.Client}
	if err := c.Check(ctx, l); err != nil {
		t.Fatal(err)
	}
	if err := c.Send(ctx, l, mailtest.User, []string{"a@example.test"}, []byte("Subject: x\r\n\r\nhi\r\n")); err != nil {
		t.Fatal(err)
	}
	if sent := s.Sent(); len(sent) != 1 || sent[0].To[0] != "a@example.test" {
		t.Errorf("sent: %+v", sent)
	}
	if err := c.Send(ctx, l, mailtest.User, []string{"refuse@example.test"}, []byte("x")); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("refused recipient: %v", err)
	}
	l.Password = "wrong"
	if err := c.Check(ctx, l); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("refused login: %v", err)
	}
	_ = time.Second
}
