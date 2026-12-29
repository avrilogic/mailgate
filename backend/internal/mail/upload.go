package mail

import (
	"encoding/hex"
	"slices"
	"strings"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

// UploadState says how far a file on its way to a draft is.
type UploadState string

const (
	// UploadOpen waits for the bytes.
	UploadOpen UploadState = "open"
	// UploadReceiving: a transfer runs.
	UploadReceiving UploadState = "receiving"
	// UploadStored: complete and checked, ready for a draft.
	UploadStored UploadState = "stored"
	// UploadUsed: on a draft; it serves no second one.
	UploadUsed UploadState = "used"
)

const (
	// uploadOpenFor is how long the token takes a file.
	uploadOpenFor = 30 * time.Minute
	// uploadStoredFor is how long a received file waits for a draft.
	uploadStoredFor = 24 * time.Hour
	// ReceiveLimit is how long a transfer may show no sign of life. After it
	// the transfer counts as dead, e.g. because the service was replaced
	// meanwhile, and the same token may try again.
	ReceiveLimit = 10 * time.Minute
	// aliveEvery is how often a running transfer gives such a sign.
	aliveEvery = time.Minute
	// maxWaitingUploads is how many uploads an account may have at a time.
	maxWaitingUploads = 20
	// uploadChunk is how much of a file is in memory at a time.
	uploadChunk = 1 << 20
)

// ErrCut is a refusal an edge answers in its own way, like TooLarge.
var ErrCut = kernel.Fail(kernel.Invalid, "the transfer broke off before the file was complete; send it again")

// UploadData is what an upload consists of.
type UploadData struct {
	ID         uuid.UUID
	AccountID  uuid.UUID
	Connection uuid.UUID
	Version    int64
	// TokenHash is all that is kept of the token.
	TokenHash []byte
	Name      string
	Type      string
	// WantSize and WantSHA256 are what was announced; zero if nothing was.
	WantSize   int64
	WantSHA256 string
	Size       int64
	SHA256     string
	State      UploadState
	// Attempt counts the transfers, from 1.
	Attempt int
	// File is where the bytes go or are if the file is meant for a link;
	// zero if they are in the database. Reserved is the room it takes.
	File     uuid.UUID
	Reserved int64
	// ReceivingSince is the start or the last sign of life of the transfer.
	ReceivingSince time.Time
	CreatedAt      time.Time
	ExpiresAt      time.Time
}

// Upload is a ticket for one file: whoever holds its token may put the file
// here once, and the account may put it on one draft.
type Upload struct{ d UploadData }

// RestoreUpload rebuilds an upload from the store.
func RestoreUpload(d UploadData) *Upload { return &Upload{d: d} }

// Data returns a copy.
func (u *Upload) Data() UploadData {
	d := u.d
	d.TokenHash = slices.Clone(d.TokenHash)
	return d
}

// NewUpload makes a ticket. size and sum are optional; when given, only that
// very file is taken.
func NewUpload(id uuid.UUID, actor kernel.Actor, tokenHash []byte, name, contentType string, size int64, sum string, l Limits, now time.Time) (*Upload, error) {
	name, err := FileName(name)
	if err != nil {
		return nil, err
	}
	if size < 0 {
		return nil, kernel.Fail(kernel.Invalid, "size must be the number of bytes of the file")
	}
	if err := l.check(size); err != nil {
		return nil, err
	}
	sum = strings.ToLower(strings.TrimSpace(sum))
	if raw, err := hex.DecodeString(sum); sum != "" && (err != nil || len(raw) != 32) {
		return nil, kernel.Fail(kernel.Invalid, "sha256 must be 64 hexadecimal digits, as sha256sum prints them")
	}
	return &Upload{d: UploadData{
		ID: id, AccountID: actor.ID, Connection: actor.Connection, Version: 1, TokenHash: tokenHash,
		Name: name, Type: fileType(name, contentType), WantSize: size, WantSHA256: sum,
		State: UploadOpen, CreatedAt: now, ExpiresAt: now.Add(uploadOpenFor),
	}}, nil
}

func (u *Upload) gone() error {
	return kernel.Fail(kernel.NotFound, "there is no such upload, or it has expired; make a new one with create_upload")
}

// Receive starts a transfer of size bytes, negative if the sender did not
// say. A file for a link is kept as file.
func (u *Upload) Receive(size int64, file uuid.UUID, l Limits, now time.Time) error {
	if !now.Before(u.d.ExpiresAt) {
		return u.gone()
	}
	switch u.d.State {
	case UploadOpen:
	case UploadReceiving:
		if now.Sub(u.d.ReceivingSince) < ReceiveLimit {
			return kernel.Fail(kernel.Precondition, "this upload is receiving a file right now")
		}
	default:
		return kernel.Fail(kernel.Precondition, "this upload already has its file; for another one use create_upload again")
	}
	if size < 0 {
		size = u.d.WantSize
	}
	if err := l.check(size); err != nil {
		return err
	}
	u.d.File, u.d.Reserved = uuid.Nil(), 0
	if l.asLink(size) {
		u.d.File, u.d.Reserved = file, size
	}
	u.d.State, u.d.ReceivingSince = UploadReceiving, now
	u.d.Attempt++
	return nil
}

// fits refuses more bytes than the running transfer may have.
func (u *Upload) fits(size int64, l Limits) error {
	if u.d.File != uuid.Nil() {
		if size > u.d.Reserved {
			return kernel.Fail(kernel.Invalid, "the file is larger than announced (%d bytes)", u.d.Reserved)
		}
		return nil
	}
	if size > l.File {
		// Had the size been known, the file would be meant for a link.
		return &TooLarge{Limit: l.File, Unsized: l.Link > 0}
	}
	return nil
}

// Alive notes that the running transfer moves, and tells whether it is time
// to save that.
func (u *Upload) Alive(now time.Time) bool {
	if u.d.State != UploadReceiving || now.Sub(u.d.ReceivingSince) < aliveEvery {
		return false
	}
	u.d.ReceivingSince = now
	return true
}

// Incoming is what a sender says about the file it sends.
type Incoming struct {
	// Size is negative if the sender did not say.
	Size int64
	// Name and Type are those of a file a person picked. Empty keeps what
	// the ticket says.
	Name string
	Type string
}

// Received ends a transfer that arrived complete. A file that is not the
// announced one is refused.
func (u *Upload) Received(in Incoming, size int64, sum string, l Limits, now time.Time) error {
	if u.d.State != UploadReceiving {
		return kernel.Fail(kernel.Precondition, "this upload is not receiving a file")
	}
	if size == 0 {
		return kernel.Fail(kernel.Invalid, "the file is empty")
	}
	if err := u.fits(size, l); err != nil {
		return err
	}
	if u.d.WantSize > 0 && size != u.d.WantSize {
		return kernel.Fail(kernel.Invalid, "the size does not match: announced %d bytes, received %d", u.d.WantSize, size)
	}
	if u.d.WantSHA256 != "" && sum != u.d.WantSHA256 {
		return kernel.Fail(kernel.Invalid, "the SHA-256 does not match the announced one: another file, or changed on the way")
	}
	if in.Name != "" {
		name, err := FileName(in.Name)
		if err != nil {
			return err
		}
		u.d.Name, u.d.Type = name, fileType(name, in.Type)
	}
	u.d.State, u.d.Size, u.d.SHA256 = UploadStored, size, sum
	u.d.ReceivingSince, u.d.ExpiresAt = time.Time{}, now.Add(uploadStoredFor)
	return nil
}

// Failed ends a transfer that did not work out. The token stays good.
func (u *Upload) Failed() {
	if u.d.State == UploadReceiving {
		u.d.State, u.d.ReceivingSince = UploadOpen, time.Time{}
		u.d.File, u.d.Reserved = uuid.Nil(), 0
	}
}

// Use hands the file to a draft, once. An empty name keeps the upload's.
// file is where the bytes are if the file goes out as a link.
func (u *Upload) Use(id uuid.UUID, name string, now time.Time) (f AttachmentInfo, file uuid.UUID, err error) {
	if u.d.State == UploadUsed {
		return f, file, kernel.Fail(kernel.Precondition, "this upload is on a draft already; for another copy use create_upload again")
	}
	if !now.Before(u.d.ExpiresAt) {
		return f, file, u.gone()
	}
	if u.d.State != UploadStored {
		return f, file, kernel.Fail(kernel.Precondition, "this upload has no file yet; run its curl command first, or let the user open browser_url")
	}
	f = AttachmentInfo{ID: id, Name: u.d.Name, Type: u.d.Type, Size: u.d.Size, SHA256: u.d.SHA256, Link: u.d.File != uuid.Nil()}
	if name != "" {
		if f.Name, err = FileName(name); err != nil {
			return AttachmentInfo{}, file, err
		}
	}
	file = u.d.File
	u.d.State, u.d.File, u.d.Reserved = UploadUsed, uuid.Nil(), 0
	return f, file, nil
}
