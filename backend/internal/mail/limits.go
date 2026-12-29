package mail

import (
	"fmt"

	"mailgate/internal/kernel"
)

const (
	// MaxInline is the largest file that travels inside a tool call, in
	// base64 and through the model. Larger ones go with an upload.
	MaxInline = 15 << 20
	// minDraftTotal is what all files of a draft may have together, even if
	// one file alone may have less.
	minDraftTotal = 20 << 20
)

// Limits says how large files may be. The operator sets them.
type Limits struct {
	// File is the largest single file inside a mail, in bytes.
	File int64
	// Link is the largest file that goes out as a link, because it is
	// larger than File; 0 if none does.
	Link int64
	// Space is what all files behind links may take together.
	Space int64
	// KeepDays is how long such a file is there, KeepAfterDays how long
	// after somebody downloaded it.
	KeepDays      int
	KeepAfterDays int
}

// Largest is the largest file a draft takes, one way or the other.
func (l Limits) Largest() int64 { return max(l.File, l.Link) }

// asLink tells whether a file goes out as a link.
func (l Limits) asLink(size int64) bool { return size > l.File && size <= l.Link }

// Draft is the most for all files of one draft together.
func (l Limits) Draft() int64 { return max(l.File, minDraftTotal) }

// Inline is the largest file a tool call may carry onto a draft.
func (l Limits) Inline() int64 { return min(l.File, MaxInline) }

func (l Limits) check(size int64) error {
	if size > l.Largest() {
		return &TooLarge{Limit: l.Largest()}
	}
	return nil
}

// TooLarge refuses a file over the limit. It has a type of its own because
// HTTP has a status of its own for it.
type TooLarge struct {
	Limit int64
	// Unsized: a larger file would do if its size were known before it is
	// sent.
	Unsized bool
}

func (e *TooLarge) Error() string {
	if e.Unsized {
		return fmt.Sprintf("the file is larger than %s, the most mailgate takes without knowing the size first; send it with a Content-Length", Size(e.Limit))
	}
	return fmt.Sprintf("the file is larger than %s (%d bytes), the most mailgate takes", Size(e.Limit), e.Limit)
}

// Unwrap makes it a refusal like any other.
func (e *TooLarge) Unwrap() error { return kernel.Fail(kernel.Invalid, "%s", e.Error()) }

// FitsServer refuses a message of size bytes that is larger than the most
// its mail server takes; most is 0 if the server names no limit.
func FitsServer(size int, most int64) error {
	if most <= 0 || int64(size) <= most {
		return nil
	}
	const mb = 1 << 20
	return kernel.Fail(kernel.Precondition,
		"the message has %.1f MB, but the mail server takes at most %.1f MB; attachments grow by a third inside a message, so remove one or make it smaller",
		float64(size)/mb, float64(most)/mb)
}
