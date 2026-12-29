package mail

import (
	"fmt"
	"html"
	"strings"
	"time"
	"unicode"
	"uuid"

	"mailgate/internal/kernel"
)

// SharedData is a file that is too large for a mail: mailgate keeps it, and
// the mail has a link.
type SharedData struct {
	// AttachmentInfo is the file as the draft names it, with the same id.
	AttachmentInfo
	DraftID   uuid.UUID
	AccountID uuid.UUID
	Version   int64
	// Token is the secret part of the link. It is kept as it is, because
	// every copy of the draft needs the same link.
	Token string
	// File is the name of the bytes in Files.
	File uuid.UUID
	// KeepDays and KeepAfterDays are what the mail promises. Settings that
	// change later do not change them.
	KeepDays      int
	KeepAfterDays int
	ExpiresAt     time.Time
	// Served counts the bytes sent since the last complete download.
	Served       int64
	Downloads    int
	DownloadedAt time.Time
	EndedAt      time.Time
}

// LastDay is the last day the file can be downloaded, as the mail and the
// app name it.
func (d SharedData) LastDay() time.Time { return d.ExpiresAt.Add(-dayRest) }

// dayRest is how long after midnight UTC a last day ends: it is then over
// everywhere on earth.
const dayRest = 36 * time.Hour

// lastMoment is the end of the day that is so many days from now.
func lastMoment(now time.Time, days int) time.Time {
	return now.UTC().Truncate(24*time.Hour).AddDate(0, 0, days).Add(dayRest)
}

// SharedFile is the aggregate.
type SharedFile struct{ d SharedData }

// RestoreShared rebuilds a stored file; only stores call it.
func RestoreShared(d SharedData) *SharedFile { return &SharedFile{d: d} }

// Data returns a copy.
func (f *SharedFile) Data() SharedData { return f.d }

// NewSharedFile puts a file of a draft behind a link.
func NewSharedFile(a AttachmentInfo, d *Draft, file uuid.UUID, token string, l Limits, now time.Time) *SharedFile {
	return &SharedFile{d: SharedData{
		AttachmentInfo: a, DraftID: d.d.ID, AccountID: d.d.AccountID, Version: 1, Token: token, File: file,
		KeepDays: l.KeepDays, KeepAfterDays: l.KeepAfterDays, ExpiresAt: lastMoment(now, l.KeepDays),
	}}
}

// Available reports whether the link works.
func (f *SharedFile) Available(now time.Time) bool {
	return f.d.EndedAt.IsZero() && now.Before(f.d.ExpiresAt)
}

// Renew starts the time over, because a message with the link is written
// now. Downloads until then were not by its recipients.
func (f *SharedFile) Renew(now time.Time) error {
	if !f.Available(now) {
		return f.gone()
	}
	f.d.ExpiresAt = lastMoment(now, f.d.KeepDays)
	f.d.Served, f.d.Downloads, f.d.DownloadedAt = 0, 0, time.Time{}
	return nil
}

func (f *SharedFile) gone() error {
	return kernel.Fail(kernel.Precondition, "the file %q can no longer be downloaded; take it off the draft and attach it again", f.d.Name)
}

// Sent notes that n bytes went out in one answer, up to the end of the file
// or not. A download that broke off and went on counts as one; the first
// complete one may end the file's time earlier.
func (f *SharedFile) Sent(n int64, toEnd bool, now time.Time) {
	f.d.Served += n
	if !toEnd || f.d.Served < f.d.Size {
		return
	}
	f.d.Served = 0
	f.d.Downloads++
	if f.d.DownloadedAt.IsZero() {
		f.d.DownloadedAt = now
		if t := lastMoment(now, f.d.KeepAfterDays); t.Before(f.d.ExpiresAt) {
			f.d.ExpiresAt = t
		}
	}
}

// End stops sharing the file. The mail may be with its recipients, so only
// the owner may.
func (f *SharedFile) End(actor kernel.Actor, now time.Time) error {
	if actor.Agent() {
		return kernel.Fail(kernel.Forbidden, "only the owner can stop sharing a file")
	}
	if !f.Available(now) {
		return kernel.Fail(kernel.Precondition, "the file %q is no longer shared", f.d.Name)
	}
	f.d.EndedAt = now
	return nil
}

// Link is what a message says about a file it does not carry.
type Link struct {
	URL string
	SharedData
}

// Size writes a number of bytes as people read it.
func Size(n int64) string {
	unit, name := int64(1<<20), "MB"
	if n >= 1<<30 {
		unit, name = 1<<30, "GB"
	}
	return strings.TrimSuffix(fmt.Sprintf("%.1f", float64(n)/float64(unit)), ".0") + " " + name
}

// linkWords are the few words a message gets from mailgate.
type linkWords struct {
	download string
	until    func(day time.Time) string
	atMost   func(days int) string
}

var (
	english = linkWords{
		download: "Download",
		until:    func(d time.Time) string { return "Available until " + d.Format("2 January 2006") },
		atMost: func(n int) string {
			if n == 1 {
				return ", at most 1 day after the first download"
			}
			return fmt.Sprintf(", at most %d days after the first download", n)
		},
	}
	german = linkWords{
		download: "Download",
		until: func(d time.Time) string {
			months := [...]string{"Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"}
			return fmt.Sprintf("Verfügbar bis %d. %s %d", d.Day(), months[d.Month()-1], d.Year())
		},
		atMost: func(n int) string {
			if n == 1 {
				return ", höchstens 1 Tag nach dem ersten Download"
			}
			return fmt.Sprintf(", höchstens %d Tage nach dem ersten Download", n)
		},
	}
)

// wordsFor tells the language of a mail by its small words, so a German mail
// gets German lines. Every other language gets English ones.
func wordsFor(text string) linkWords {
	n := 0
	for w := range strings.FieldsFuncSeq(strings.ToLower(text), func(r rune) bool { return !unicode.IsLetter(r) }) {
		switch w {
		case "und", "der", "das", "ist", "ich", "sie", "nicht", "mit", "für", "anbei", "hallo", "grüße", "wir", "den", "ein", "eine", "im", "zu", "auf", "dir", "ihnen", "wie", "viele":
			n++
		case "and", "the", "is", "i", "you", "not", "with", "for", "attached", "hi", "hello", "regards", "we", "a", "to", "of", "as", "your", "this", "are":
			n--
		}
	}
	if n > 0 {
		return german
	}
	return english
}

func (w linkWords) terms(l Link) string {
	s := w.until(l.LastDay())
	if l.KeepAfterDays < l.KeepDays {
		s += w.atMost(l.KeepAfterDays)
	}
	return s + "."
}

// withLinks adds the links to the text and to the HTML of a message.
func withLinks(c Content, links []Link) (text, htm string) {
	text, htm = c.Text, c.HTML
	if len(links) == 0 {
		return text, htm
	}
	w := wordsFor(c.Subject + " " + c.Text)
	var t, h strings.Builder
	for i, l := range links {
		fmt.Fprintf(&t, "\n\n%s: %s (%s)\n%s", w.download, l.Name, Size(l.Size), l.URL)
		fmt.Fprintf(&h, `<p style="margin:0 0 4px"><a href="%s"><b>%s</b></a> (%s)</p>`, html.EscapeString(l.URL), html.EscapeString(l.Name), Size(l.Size))
		// Once for all, as long as it is the same.
		if i == len(links)-1 || w.terms(links[i+1]) != w.terms(l) {
			t.WriteString("\n" + w.terms(l))
			fmt.Fprintf(&h, `<p style="margin:0 0 4px;font-size:13px;color:#57606a">%s</p>`, w.terms(l))
		}
	}
	text = strings.TrimRight(text, " \r\n") + t.String() + "\n"
	if htm != "" {
		box := `<div style="margin:24px 0 0;padding:12px 16px;border:1px solid #d0d7de;border-radius:6px;font-family:sans-serif;font-size:14px">` + h.String() + `</div>`
		end := strings.LastIndex(strings.ToLower(htm), "</body>")
		if end < 0 || end > len(htm) {
			end = len(htm)
		}
		htm = htm[:end] + box + htm[end:]
	}
	return text, htm
}
