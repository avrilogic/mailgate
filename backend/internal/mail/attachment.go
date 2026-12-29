package mail

import (
	"crypto/sha256"
	"encoding/hex"
	"mime"
	"path"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"
	"uuid"

	"mailgate/internal/kernel"
)

const (
	maxAttachmentCount = 20
	maxAttachmentName  = 200
)

// AttachmentInfo describes a file on a draft; the bytes are kept apart.
type AttachmentInfo struct {
	ID   uuid.UUID `json:"id"`
	Name string    `json:"name"`
	Type string    `json:"type"`
	Size int64     `json:"size"`
	// SHA256 in hex; empty for files attached before mailgate kept it.
	SHA256 string `json:"sha256,omitempty"`
	// Link: too large for a mail; the mail has a link to it (SharedFile).
	Link bool `json:"link,omitempty"`
}

// AttachmentFile is a file with its bytes.
type AttachmentFile struct {
	AttachmentInfo
	Data []byte
}

// unsafeInName tells runes that break a header or disguise a name: control
// characters, and those that turn the reading direction ("gnp.exe" that
// reads "exe.png").
func unsafeInName(r rune) bool { return unicode.IsControl(r) || unicode.Is(unicode.Bidi_Control, r) }

// FileName takes a plain file name as it is or refuses it.
func FileName(name string) (string, error) {
	switch {
	case name == "" || name == "." || name == "..":
		return "", kernel.Fail(kernel.Invalid, "the attachment needs a file name")
	case !utf8.ValidString(name) || strings.ContainsAny(name, `/\`) || strings.ContainsFunc(name, unsafeInName):
		return "", kernel.Fail(kernel.Invalid, "the file name must be a plain name such as invoice.pdf: no path, no control characters")
	case utf8.RuneCountInString(name) > maxAttachmentName:
		return "", kernel.Fail(kernel.Invalid, "the file name may have at most %d characters", maxAttachmentName)
	}
	return name, nil
}

// fileType returns a valid content type: the given one, or the one the name
// suggests.
func fileType(name, contentType string) string {
	contentType = strings.ToLower(strings.TrimSpace(contentType))
	if mt, _, err := mime.ParseMediaType(contentType); err == nil && strings.Contains(mt, "/") {
		return contentType
	}
	if t := mime.TypeByExtension(path.Ext(name)); t != "" {
		return t
	}
	return "application/octet-stream"
}

// NewAttachment checks a file before it goes on a draft. Names come from
// received mail too, so what does not belong into one is taken out. max is
// the most bytes on this way (Limits).
func NewAttachment(id uuid.UUID, name, contentType string, data []byte, max int64) (AttachmentFile, error) {
	name = strings.TrimSpace(path.Base(strings.ReplaceAll(name, "\\", "/")))
	name = strings.Map(func(r rune) rune {
		if unsafeInName(r) || r == '"' {
			return -1
		}
		return r
	}, name)
	if name == "" || name == "." || name == "/" {
		return AttachmentFile{}, kernel.Fail(kernel.Invalid, "the attachment needs a file name")
	}
	if utf8.RuneCountInString(name) > maxAttachmentName {
		return AttachmentFile{}, kernel.Fail(kernel.Invalid, "the file name may have at most %d characters", maxAttachmentName)
	}
	if len(data) == 0 {
		return AttachmentFile{}, kernel.Fail(kernel.Invalid, "the attachment %q is empty", name)
	}
	if int64(len(data)) > max {
		return AttachmentFile{}, kernel.Fail(kernel.Invalid, "the attachment %q is larger than %d MB", name, max>>20)
	}
	sum := sha256.Sum256(data)
	return AttachmentFile{AttachmentInfo: AttachmentInfo{
		ID: id, Name: name, Type: fileType(name, contentType), Size: int64(len(data)), SHA256: hex.EncodeToString(sum[:]),
	}, Data: data}, nil
}

func (x *Draft) mayChangeFiles() error {
	switch x.d.State {
	case StateDraft, StateWaiting, StateRejected, StateFailed, StateApproved:
		return nil
	}
	return kernel.Fail(kernel.Precondition, "the draft is %s and can no longer be changed", x.d.State)
}

// Attach adds a file. Like any change, it takes a waiting draft back: the
// owner approves exactly what is sent, files included.
func (x *Draft) Attach(m *Mailbox, f AttachmentInfo, l Limits, now time.Time) error {
	if err := m.MayDraft(); err != nil {
		return err
	}
	if err := x.mayChangeFiles(); err != nil {
		return err
	}
	if len(x.d.Attachments) >= maxAttachmentCount {
		return kernel.Fail(kernel.Invalid, "a draft may have at most %d attachments", maxAttachmentCount)
	}
	// Files behind links do not make the mail larger.
	var total int64
	for _, a := range append(x.d.Attachments[:len(x.d.Attachments):len(x.d.Attachments)], f) {
		if !a.Link {
			total += a.Size
		}
	}
	if !f.Link && total > l.Draft() {
		return kernel.Fail(kernel.Invalid, "the attachments of a draft may have at most %d MB together", l.Draft()>>20)
	}
	x.d.Attachments = append(x.d.Attachments, f)
	x.changed(now)
	return nil
}

// Detach removes a file.
func (x *Draft) Detach(m *Mailbox, id uuid.UUID, now time.Time) error {
	if err := m.MayDraft(); err != nil {
		return err
	}
	if err := x.mayChangeFiles(); err != nil {
		return err
	}
	for i, a := range x.d.Attachments {
		if a.ID == id {
			x.d.Attachments = append(x.d.Attachments[:i:i], x.d.Attachments[i+1:]...)
			x.changed(now)
			return nil
		}
	}
	return kernel.Fail(kernel.NotFound, "the draft has no attachment %s", id)
}

func (x *Draft) changed(now time.Time) {
	x.d.State, x.d.UpdatedAt = StateDraft, now
	x.d.DecidedAt, x.d.DecisionNote = time.Time{}, ""
}
