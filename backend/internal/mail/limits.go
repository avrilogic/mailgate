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

// Limits says how large files may be. The operator sets File.
type Limits struct {
	// File is the largest single file on a draft, in bytes.
	File int64
}

// Draft is the most for all files of one draft together.
func (l Limits) Draft() int64 { return max(l.File, minDraftTotal) }

// Inline is the largest file a tool call may carry onto a draft.
func (l Limits) Inline() int64 { return min(l.File, MaxInline) }

func (l Limits) check(size int64) error {
	if size > l.File {
		return &TooLarge{Limit: l.File}
	}
	return nil
}

// TooLarge refuses a file over the limit. It has a type of its own because
// HTTP has a status of its own for it.
type TooLarge struct{ Limit int64 }

func (e *TooLarge) Error() string {
	return fmt.Sprintf("the file is larger than %d MB (%d bytes), the most mailgate takes", e.Limit>>20, e.Limit)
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
