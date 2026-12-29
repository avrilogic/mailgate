// Package imap reads mailboxes for the mail core: folders, search, messages.
// It opens one connection per call, logs in with the app password and logs
// out again. Messages are fetched part by part, so attachments are never
// downloaded.
package imap

import (
	"bytes"
	"context"
	"crypto/tls"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
	"mime"
	"mime/quotedprintable"
	"net"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	imap "github.com/emersion/go-imap/v2"
	"github.com/emersion/go-imap/v2/imapclient"
	"github.com/emersion/go-message/charset"

	"mailgate/internal/kernel"
	"mailgate/internal/mail"
	"mailgate/internal/platform/netguard"
)

const (
	callTimeout = 30 * time.Second
	// slowest is the least a server should move per second.
	slowest      = 640 << 10
	maxFolders   = 200
	snippetBytes = 1024
	snippetLen   = 200
	maxSnippets  = 25
	// maxTextPart is the most of one text part that is fetched.
	maxTextPart = 1 << 20
)

// Client implements mail.IMAP.
type Client struct {
	Guard netguard.Guard
	// TLS is the base TLS configuration; nil for the system's roots.
	TLS *tls.Config
}

var _ mail.IMAP = Client{}

var decoder = &mime.WordDecoder{CharsetReader: charset.Reader}

// session is one logged-in connection.
type session struct {
	c    *imapclient.Client
	conn net.Conn
	stop func() bool
}

// allow gives the call time for so many bytes.
func (s *session) allow(size int64) {
	_ = s.conn.SetDeadline(time.Now().Add(callTimeout + time.Duration(size/slowest)*time.Second))
}

func (s *session) close() {
	_ = s.c.Logout().Wait()
	_ = s.c.Close()
	s.stop()
}

func (cl Client) open(ctx context.Context, l mail.Login) (*session, error) {
	conn, err := cl.Guard.Dial(ctx, l.IMAP.Host, l.IMAP.Port)
	if err != nil {
		return nil, err
	}
	_ = conn.SetDeadline(time.Now().Add(callTimeout))
	stop := context.AfterFunc(ctx, func() { _ = conn.Close() })
	cfg := &tls.Config{MinVersion: tls.VersionTLS12}
	if cl.TLS != nil {
		cfg = cl.TLS.Clone()
	}
	cfg.ServerName = l.IMAP.Host
	opts := &imapclient.Options{TLSConfig: cfg, WordDecoder: decoder}
	var c *imapclient.Client
	if l.IMAP.Security == mail.TLS {
		tc := tls.Client(conn, cfg)
		if err := tc.HandshakeContext(ctx); err != nil {
			conn.Close()
			stop()
			return nil, kernel.Fail(kernel.Precondition, "TLS with the IMAP server %s:%d failed: %v; check port and security", l.IMAP.Host, l.IMAP.Port, err)
		}
		c = imapclient.New(tc, opts)
	} else {
		c, err = imapclient.NewStartTLS(conn, opts)
		if err != nil {
			conn.Close()
			stop()
			return nil, kernel.Fail(kernel.Precondition, "STARTTLS with the IMAP server %s:%d failed: %v; check port and security", l.IMAP.Host, l.IMAP.Port, err)
		}
	}
	if err := c.WaitGreeting(); err != nil {
		c.Close()
		stop()
		return nil, kernel.Fail(kernel.Precondition, "the IMAP server %s did not greet: %v", l.IMAP.Host, err)
	}
	if err := c.Login(l.Username, l.Password).Wait(); err != nil {
		c.Close()
		stop()
		return nil, kernel.Fail(kernel.Precondition, "the IMAP server refused the login for %s (%s); check the user name and the app password", l.Username, serverText(err))
	}
	return &session{c: c, conn: conn, stop: stop}, nil
}

// serverText is the server's own words for a refusal, never more.
func serverText(err error) string {
	var ie *imap.Error
	if errors.As(err, &ie) && ie.Text != "" {
		return ie.Text
	}
	var ne net.Error
	if errors.As(err, &ne) {
		return "connection lost"
	}
	return "no reason given"
}

func fault(what string, err error) error {
	var ie *imap.Error
	if errors.As(err, &ie) {
		return kernel.Fail(kernel.Precondition, "%s: the server says %q", what, ie.Text)
	}
	return fmt.Errorf("%s: %w", what, err)
}

var specials = map[imap.MailboxAttr]string{
	imap.MailboxAttrDrafts:  "drafts",
	imap.MailboxAttrSent:    "sent",
	imap.MailboxAttrTrash:   "trash",
	imap.MailboxAttrJunk:    "junk",
	imap.MailboxAttrArchive: "archive",
}

// Usual names where a server has no special-use flags.
var usual = map[string][]string{
	"drafts": {"drafts", "entwürfe", "inbox.drafts", "[gmail]/drafts", "brouillons"},
	"sent":   {"sent", "sent items", "sent messages", "gesendet", "gesendete objekte", "gesendete elemente", "inbox.sent", "[gmail]/sent mail"},
}

func special(d *imap.ListData) string {
	if strings.EqualFold(d.Mailbox, "INBOX") {
		return "inbox"
	}
	for _, a := range d.Attrs {
		if s, ok := specials[a]; ok {
			return s
		}
	}
	return ""
}

func selectable(d *imap.ListData) bool {
	return !slices.Contains(d.Attrs, imap.MailboxAttrNoSelect) && !slices.Contains(d.Attrs, imap.MailboxAttrNonExistent)
}

func (s *session) list() ([]*imap.ListData, error) {
	opts := &imap.ListOptions{}
	if s.c.Caps().Has(imap.CapSpecialUse) {
		opts.ReturnSpecialUse = true
	}
	all, err := s.c.List("", "*", opts).Collect()
	if err != nil {
		return nil, fault("listing folders failed", err)
	}
	list := all[:0]
	for _, d := range all {
		if selectable(d) {
			list = append(list, d)
		}
	}
	if len(list) > maxFolders {
		list = list[:maxFolders]
	}
	return list, nil
}

// Check logs in and finds Drafts and Sent.
func (cl Client) Check(ctx context.Context, l mail.Login) (mail.Folders, error) {
	s, err := cl.open(ctx, l)
	if err != nil {
		return mail.Folders{}, err
	}
	defer s.close()
	list, err := s.list()
	if err != nil {
		return mail.Folders{}, err
	}
	var f mail.Folders
	for _, d := range list {
		switch special(d) {
		case "drafts":
			f.Drafts = d.Mailbox
		case "sent":
			f.Sent = d.Mailbox
		}
	}
	for _, d := range list {
		name := strings.ToLower(d.Mailbox)
		if f.Drafts == "" && slices.Contains(usual["drafts"], name) {
			f.Drafts = d.Mailbox
		}
		if f.Sent == "" && slices.Contains(usual["sent"], name) {
			f.Sent = d.Mailbox
		}
	}
	return f, nil
}

// Folders lists the folders with their counts.
func (cl Client) Folders(ctx context.Context, l mail.Login) ([]mail.Folder, error) {
	s, err := cl.open(ctx, l)
	if err != nil {
		return nil, err
	}
	defer s.close()
	list, err := s.list()
	if err != nil {
		return nil, err
	}
	out := make([]mail.Folder, 0, len(list))
	for _, d := range list {
		f := mail.Folder{Name: d.Mailbox, Special: special(d)}
		st, err := s.c.Status(d.Mailbox, &imap.StatusOptions{NumMessages: true, NumUnseen: true}).Wait()
		if err == nil {
			if st.NumMessages != nil {
				f.Messages = *st.NumMessages
			}
			if st.NumUnseen != nil {
				f.Unseen = *st.NumUnseen
			}
		}
		out = append(out, f)
	}
	return out, nil
}

func (s *session) open(folder string) error {
	if _, err := s.c.Select(folder, &imap.SelectOptions{ReadOnly: true}).Wait(); err != nil {
		var ie *imap.Error
		if errors.As(err, &ie) {
			return kernel.Fail(kernel.NotFound, "there is no folder %q; list_folders shows the names", folder)
		}
		return fault("opening the folder failed", err)
	}
	return nil
}

// Search finds messages, newest first.
func (cl Client) Search(ctx context.Context, l mail.Login, q mail.Query) ([]mail.Summary, error) {
	s, err := cl.open(ctx, l)
	if err != nil {
		return nil, err
	}
	defer s.close()
	if err := s.open(q.Folder); err != nil {
		return nil, err
	}
	c := &imap.SearchCriteria{Since: q.Since, Before: q.Before}
	for k, v := range map[string]string{"From": q.From, "To": q.To, "Subject": q.Subject} {
		if v = strings.TrimSpace(v); v != "" {
			c.Header = append(c.Header, imap.SearchCriteriaHeaderField{Key: k, Value: v})
		}
	}
	if t := strings.TrimSpace(q.Text); t != "" {
		c.Text = []string{t}
	}
	if q.Unread {
		c.NotFlag = []imap.Flag{imap.FlagSeen}
	}
	c.NotFlag = append(c.NotFlag, imap.FlagDeleted)
	data, err := s.c.UIDSearch(c, nil).Wait()
	if err != nil {
		return nil, fault("search failed", err)
	}
	uids := data.AllUIDs()
	slices.SortFunc(uids, func(a, b imap.UID) int { return int(b) - int(a) })
	if len(uids) > q.Limit {
		uids = uids[:q.Limit]
	}
	if len(uids) == 0 {
		return []mail.Summary{}, nil
	}
	msgs, err := s.c.Fetch(imap.UIDSetNum(uids...), &imap.FetchOptions{
		UID: true, Envelope: true, Flags: true, InternalDate: true,
		BodyStructure: &imap.FetchItemBodyStructure{Extended: true},
	}).Collect()
	if err != nil {
		return nil, fault("fetching messages failed", err)
	}
	byUID := make(map[imap.UID]*imapclient.FetchMessageBuffer, len(msgs))
	for _, m := range msgs {
		byUID[m.UID] = m
	}
	out := make([]mail.Summary, 0, len(uids))
	for i, uid := range uids {
		m, ok := byUID[uid]
		if !ok {
			continue
		}
		sum := mail.Summary{UID: uint32(uid), Date: date(m), Flags: flags(m.Flags)}
		if e := m.Envelope; e != nil {
			sum.From, sum.To, sum.Subject = addresses(e.From), addresses(e.To), e.Subject
		}
		if m.BodyStructure != nil {
			parts := walk(m.BodyStructure)
			sum.HasAttachments = len(parts.attachments) > 0
			if i < maxSnippets && parts.text != nil {
				if t, _, err := s.part(uid, parts.text, snippetBytes); err == nil {
					sum.Snippet = snippet(t, parts.text)
				}
			}
		}
		out = append(out, sum)
	}
	return out, nil
}

func date(m *imapclient.FetchMessageBuffer) time.Time {
	if m.Envelope != nil && !m.Envelope.Date.IsZero() {
		return m.Envelope.Date.UTC()
	}
	return m.InternalDate.UTC()
}

func flags(fs []imap.Flag) []string {
	out := make([]string, 0, len(fs))
	for _, f := range fs {
		out = append(out, strings.TrimPrefix(strings.ToLower(string(f)), `\`))
	}
	return out
}

func addresses(as []imap.Address) []string {
	out := make([]string, 0, len(as))
	for _, a := range as {
		addr := a.Addr()
		if addr == "" {
			continue
		}
		if a.Name != "" {
			out = append(out, fmt.Sprintf("%s <%s>", a.Name, addr))
		} else {
			out = append(out, addr)
		}
	}
	return out
}

func snippet(t string, p *part) string {
	if p.html {
		t = htmlText(t)
	}
	t = strings.Join(strings.Fields(t), " ")
	if utf8.RuneCountInString(t) > snippetLen {
		t = string([]rune(t)[:snippetLen]) + "…"
	}
	return t
}

// part is one part of a message found in its structure.
type part struct {
	path     []int
	encoding string
	charset  string
	html     bool
	size     uint32
}

type parts struct {
	text        *part // the text to show: text/plain, else text/html
	attachments []mail.Attachment
}

func walk(bs imap.BodyStructure) parts {
	var plain, rich *part
	var ps parts
	bs.Walk(func(path []int, p imap.BodyStructure) bool {
		sp, ok := p.(*imap.BodyStructureSinglePart)
		if !ok {
			return true
		}
		disp := sp.Disposition()
		name := sp.Filename()
		attached := (disp != nil && strings.EqualFold(disp.Value, "attachment")) || name != ""
		mt := strings.ToLower(sp.MediaType())
		if !attached && (mt == "text/plain" || mt == "text/html") {
			pt := &part{path: slices.Clone(path), encoding: strings.ToLower(sp.Encoding), charset: sp.Params["charset"], html: mt == "text/html", size: sp.Size}
			if mt == "text/plain" && plain == nil {
				plain = pt
			}
			if mt == "text/html" && rich == nil {
				rich = pt
			}
			return false
		}
		if attached || !strings.HasPrefix(mt, "multipart/") && mt != "message/rfc822" {
			if name == "" {
				name = "unnamed"
			}
			ps.attachments = append(ps.attachments, mail.Attachment{ID: partID(path), Name: name, Type: mt, Size: int64(sp.Size)})
			return false
		}
		return true
	})
	ps.text = plain
	if ps.text == nil {
		ps.text = rich
	}
	return ps
}

// part fetches a text part, decodes it and reports whether it was cut.
func (s *session) part(uid imap.UID, p *part, limit int64) (string, bool, error) {
	sec := &imap.FetchItemBodySection{Part: p.path, Peek: true, Partial: &imap.SectionPartial{Offset: 0, Size: limit}}
	msgs, err := s.c.Fetch(imap.UIDSetNum(uid), &imap.FetchOptions{UID: true, BodySection: []*imap.FetchItemBodySection{sec}}).Collect()
	if err != nil {
		return "", false, fault("fetching the text failed", err)
	}
	if len(msgs) == 0 || len(msgs[0].BodySection) == 0 {
		return "", false, nil
	}
	raw := msgs[0].BodySection[0].Bytes
	cut := int64(p.size) > limit
	return decode(raw, p.encoding, p.charset), cut, nil
}

func decode(raw []byte, encoding, cs string) string {
	var r io.Reader = bytes.NewReader(raw)
	switch encoding {
	case "base64":
		clean := bytes.Map(func(r rune) rune {
			if r == '\r' || r == '\n' || r == ' ' || r == '\t' {
				return -1
			}
			return r
		}, raw)
		clean = clean[:len(clean)/4*4] // a cut part ends anywhere
		r = base64.NewDecoder(base64.StdEncoding, bytes.NewReader(clean))
	case "quoted-printable":
		r = quotedprintable.NewReader(r)
	}
	if cs != "" && !strings.EqualFold(cs, "utf-8") && !strings.EqualFold(cs, "us-ascii") {
		if cr, err := charset.Reader(cs, r); err == nil {
			r = cr
		}
	}
	b, _ := io.ReadAll(r) // what decodes until an error is better than nothing
	return strings.ToValidUTF8(string(b), "�")
}

// Message reads one message: headers, text and the list of attachments.
func (cl Client) Message(ctx context.Context, l mail.Login, folder string, uid uint32, maxChars int) (mail.Message, error) {
	s, err := cl.open(ctx, l)
	if err != nil {
		return mail.Message{}, err
	}
	defer s.close()
	if err := s.open(folder); err != nil {
		return mail.Message{}, err
	}
	hdr := &imap.FetchItemBodySection{Specifier: imap.PartSpecifierHeader, HeaderFields: []string{"References"}, Peek: true}
	msgs, err := s.c.Fetch(imap.UIDSetNum(imap.UID(uid)), &imap.FetchOptions{
		UID: true, Envelope: true, InternalDate: true,
		BodyStructure: &imap.FetchItemBodyStructure{Extended: true},
		BodySection:   []*imap.FetchItemBodySection{hdr},
	}).Collect()
	if err != nil {
		return mail.Message{}, fault("fetching the message failed", err)
	}
	if len(msgs) == 0 {
		return mail.Message{}, kernel.Fail(kernel.NotFound, "there is no message with uid %d in %q", uid, folder)
	}
	m := msgs[0]
	out := mail.Message{UID: uid, Folder: folder, Date: date(m)}
	if e := m.Envelope; e != nil {
		out.From, out.To, out.Cc, out.ReplyTo = addresses(e.From), addresses(e.To), addresses(e.Cc), addresses(e.ReplyTo)
		out.Subject, out.MessageID = e.Subject, e.MessageID
		if len(e.InReplyTo) > 0 {
			out.InReplyTo = e.InReplyTo[0]
		}
	}
	if len(m.BodySection) > 0 {
		out.References = references(m.BodySection[0].Bytes)
	}
	if m.BodyStructure == nil {
		return out, nil
	}
	ps := walk(m.BodyStructure)
	out.Attachments = ps.attachments
	if ps.text != nil {
		limit := int64(maxChars) * 4
		if limit > maxTextPart {
			limit = maxTextPart
		}
		t, cut, err := s.part(imap.UID(uid), ps.text, limit)
		if err != nil {
			return mail.Message{}, err
		}
		if ps.text.html {
			t = htmlText(t)
		}
		if utf8.RuneCountInString(t) > maxChars {
			t, cut = string([]rune(t)[:maxChars]), true
		}
		out.Text, out.Truncated = strings.TrimSpace(t), cut
	}
	return out, nil
}

func references(raw []byte) []string {
	_, v, ok := strings.Cut(string(raw), ":")
	if !ok {
		return nil
	}
	return strings.Fields(v)
}

// Append files a message in a folder.
func (cl Client) Append(ctx context.Context, l mail.Login, folder string, msg []byte, draft bool) (mail.Copy, error) {
	s, err := cl.open(ctx, l)
	if err != nil {
		return mail.Copy{}, err
	}
	defer s.close()
	flags := []imap.Flag{imap.FlagSeen}
	if draft {
		flags = append(flags, imap.FlagDraft)
	}
	s.allow(int64(len(msg)))
	cmd := s.c.Append(folder, int64(len(msg)), &imap.AppendOptions{Flags: flags, Time: time.Now()})
	if _, err := cmd.Write(msg); err != nil {
		_ = cmd.Close()
		return mail.Copy{}, fault("filing the message failed", err)
	}
	if err := cmd.Close(); err != nil {
		return mail.Copy{}, fault("filing the message failed", err)
	}
	data, err := cmd.Wait()
	if err != nil {
		var ie *imap.Error
		if errors.As(err, &ie) {
			return mail.Copy{}, kernel.Fail(kernel.Precondition, "filing in %q failed: the server says %q", folder, ie.Text)
		}
		return mail.Copy{}, fault("filing the message failed", err)
	}
	return mail.Copy{UID: uint32(data.UID), Validity: data.UIDValidity}, nil
}

// Remove deletes one message filed by Append. Without UIDPLUS it only marks
// it deleted: a plain EXPUNGE would also remove what the person marked.
func (cl Client) Remove(ctx context.Context, l mail.Login, folder string, c mail.Copy) error {
	if c.UID == 0 {
		return nil
	}
	s, err := cl.open(ctx, l)
	if err != nil {
		return err
	}
	defer s.close()
	sel, err := s.c.Select(folder, nil).Wait()
	if err != nil {
		return fault("opening the folder failed", err)
	}
	if c.Validity != 0 && sel.UIDValidity != c.Validity {
		return nil // the folder was recreated; the copy is gone
	}
	uids := imap.UIDSetNum(imap.UID(c.UID))
	if err := s.c.Store(uids, &imap.StoreFlags{Op: imap.StoreFlagsAdd, Silent: true, Flags: []imap.Flag{imap.FlagDeleted}}, nil).Close(); err != nil {
		return fault("marking the copy deleted failed", err)
	}
	if s.c.Caps().Has(imap.CapUIDPlus) || s.c.Caps().Has(imap.CapIMAP4rev2) {
		if err := s.c.UIDExpunge(uids).Close(); err != nil {
			return fault("removing the copy failed", err)
		}
	}
	return nil
}

func partID(path []int) string {
	parts := make([]string, len(path))
	for i, p := range path {
		parts[i] = strconv.Itoa(p)
	}
	return strings.Join(parts, ".")
}

// decodeBytes undoes the transfer encoding of a binary part.
func decodeBytes(raw []byte, encoding string) ([]byte, error) {
	switch strings.ToLower(encoding) {
	case "base64":
		clean := bytes.Map(func(r rune) rune {
			if r == '\r' || r == '\n' || r == ' ' || r == '\t' {
				return -1
			}
			return r
		}, raw)
		return base64.StdEncoding.DecodeString(string(clean))
	case "quoted-printable":
		return io.ReadAll(quotedprintable.NewReader(bytes.NewReader(raw)))
	}
	return raw, nil
}

// Attachment fetches one part of a message whole, after checking its size.
func (cl Client) Attachment(ctx context.Context, l mail.Login, folder string, uid uint32, id string, max int64) (mail.AttachmentFile, error) {
	s, err := cl.open(ctx, l)
	if err != nil {
		return mail.AttachmentFile{}, err
	}
	defer s.close()
	if err := s.open(folder); err != nil {
		return mail.AttachmentFile{}, err
	}
	msgs, err := s.c.Fetch(imap.UIDSetNum(imap.UID(uid)), &imap.FetchOptions{UID: true, BodyStructure: &imap.FetchItemBodyStructure{Extended: true}}).Collect()
	if err != nil {
		return mail.AttachmentFile{}, fault("fetching the message failed", err)
	}
	if len(msgs) == 0 || msgs[0].BodyStructure == nil {
		return mail.AttachmentFile{}, kernel.Fail(kernel.NotFound, "there is no message with uid %d in %q", uid, folder)
	}
	var found *imap.BodyStructureSinglePart
	var path []int
	msgs[0].BodyStructure.Walk(func(p []int, part imap.BodyStructure) bool {
		if sp, ok := part.(*imap.BodyStructureSinglePart); ok && partID(p) == id {
			found, path = sp, slices.Clone(p)
		}
		return found == nil
	})
	if found == nil {
		return mail.AttachmentFile{}, kernel.Fail(kernel.NotFound, "the message has no attachment %q; get_message lists them", id)
	}
	// The encoded size is about 4/3 of the file for base64.
	if int64(found.Size)*3/4 > max {
		return mail.AttachmentFile{}, kernel.Fail(kernel.Invalid, "the attachment is larger than %d MB", max>>20)
	}
	s.allow(int64(found.Size))
	sec := &imap.FetchItemBodySection{Part: path, Peek: true}
	got, err := s.c.Fetch(imap.UIDSetNum(imap.UID(uid)), &imap.FetchOptions{UID: true, BodySection: []*imap.FetchItemBodySection{sec}}).Collect()
	if err != nil {
		return mail.AttachmentFile{}, fault("fetching the attachment failed", err)
	}
	if len(got) == 0 || len(got[0].BodySection) == 0 {
		return mail.AttachmentFile{}, kernel.Fail(kernel.NotFound, "the attachment %q is empty", id)
	}
	data, err := decodeBytes(got[0].BodySection[0].Bytes, found.Encoding)
	if err != nil {
		return mail.AttachmentFile{}, kernel.Fail(kernel.Precondition, "the attachment %q cannot be decoded", id)
	}
	name := found.Filename()
	if name == "" {
		name = "attachment-" + id
	}
	return mail.AttachmentFile{
		AttachmentInfo: mail.AttachmentInfo{Name: name, Type: strings.ToLower(found.MediaType()), Size: int64(len(data))},
		Data:           data,
	}, nil
}

// Move moves one message to another folder (MOVE, or COPY and expunge).
func (cl Client) Move(ctx context.Context, l mail.Login, folder string, uid uint32, to string) error {
	s, err := cl.open(ctx, l)
	if err != nil {
		return err
	}
	defer s.close()
	if _, err := s.c.Select(folder, nil).Wait(); err != nil {
		return kernel.Fail(kernel.NotFound, "there is no folder %q; list_folders shows the names", folder)
	}
	if st, err := s.c.Status(to, &imap.StatusOptions{NumMessages: true}).Wait(); err != nil || st == nil {
		return kernel.Fail(kernel.NotFound, "there is no folder %q; list_folders shows the names", to)
	}
	if _, err := s.c.Move(imap.UIDSetNum(imap.UID(uid)), to).Wait(); err != nil {
		return fault("moving the message failed", err)
	}
	return nil
}

// Mark sets or clears flags of one message.
func (cl Client) Mark(ctx context.Context, l mail.Login, folder string, uid uint32, set, clear []string) error {
	s, err := cl.open(ctx, l)
	if err != nil {
		return err
	}
	defer s.close()
	if _, err := s.c.Select(folder, nil).Wait(); err != nil {
		return kernel.Fail(kernel.NotFound, "there is no folder %q; list_folders shows the names", folder)
	}
	flag := func(names []string) []imap.Flag {
		out := make([]imap.Flag, len(names))
		for i, n := range names {
			out[i] = imap.Flag(`\` + strings.ToUpper(n[:1]) + n[1:])
		}
		return out
	}
	uids := imap.UIDSetNum(imap.UID(uid))
	if len(set) > 0 {
		if err := s.c.Store(uids, &imap.StoreFlags{Op: imap.StoreFlagsAdd, Silent: true, Flags: flag(set)}, nil).Close(); err != nil {
			return fault("marking the message failed", err)
		}
	}
	if len(clear) > 0 {
		if err := s.c.Store(uids, &imap.StoreFlags{Op: imap.StoreFlagsDel, Silent: true, Flags: flag(clear)}, nil).Close(); err != nil {
			return fault("marking the message failed", err)
		}
	}
	return nil
}
