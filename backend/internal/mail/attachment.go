package mail

import (
	"mime"
	"path"
	"strings"
	"time"
	"unicode/utf8"
	"uuid"

	"mailgate/internal/kernel"
)

const (
	// MaxAttachment is the largest single file, read or attached.
	MaxAttachment = 15 << 20
	// MaxAttachments are the most files and bytes on one draft.
	maxAttachmentCount = 20
	maxAttachmentTotal = 20 << 20
	maxAttachmentName  = 200
)

// AttachmentInfo describes a file on a draft; the bytes are kept apart.
type AttachmentInfo struct {
	ID   uuid.UUID `json:"id"`
	Name string    `json:"name"`
	Type string    `json:"type"`
	Size int64     `json:"size"`
}

// AttachmentFile is a file with its bytes.
type AttachmentFile struct {
	AttachmentInfo
	Data []byte
}

// NewAttachment checks a file before it goes on a draft.
func NewAttachment(id uuid.UUID, name, contentType string, data []byte) (AttachmentFile, error) {
	name = strings.TrimSpace(path.Base(strings.ReplaceAll(name, "\\", "/")))
	name = strings.Map(func(r rune) rune {
		if r < 32 || r == 127 || r == '"' {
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
	if len(data) > MaxAttachment {
		return AttachmentFile{}, kernel.Fail(kernel.Invalid, "the attachment %q is larger than %d MB", name, MaxAttachment>>20)
	}
	contentType = strings.ToLower(strings.TrimSpace(contentType))
	if mt, _, err := mime.ParseMediaType(contentType); err != nil || !strings.Contains(mt, "/") {
		contentType = "application/octet-stream"
		if t := mime.TypeByExtension(path.Ext(name)); t != "" {
			contentType = t
		}
	}
	return AttachmentFile{AttachmentInfo: AttachmentInfo{ID: id, Name: name, Type: contentType, Size: int64(len(data))}, Data: data}, nil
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
func (x *Draft) Attach(m *Mailbox, f AttachmentInfo, now time.Time) error {
	if err := m.MayDraft(); err != nil {
		return err
	}
	if err := x.mayChangeFiles(); err != nil {
		return err
	}
	if len(x.d.Attachments) >= maxAttachmentCount {
		return kernel.Fail(kernel.Invalid, "a draft may have at most %d attachments", maxAttachmentCount)
	}
	var total int64
	for _, a := range x.d.Attachments {
		total += a.Size
	}
	if total+f.Size > maxAttachmentTotal {
		return kernel.Fail(kernel.Invalid, "the attachments of a draft may have at most %d MB together", maxAttachmentTotal>>20)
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
