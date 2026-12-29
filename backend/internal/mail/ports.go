package mail

import (
	"context"
	"io"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

// Store keeps mailboxes. Every method is one transaction and sees only the
// actor's own mailboxes; anything else is kernel.NotFound.
type Store interface {
	InsertMailbox(ctx context.Context, m *Mailbox) error
	GetMailbox(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*Mailbox, error)
	// SaveMailbox writes m if the stored version is still the one m was read
	// with; otherwise kernel.Conflict.
	SaveMailbox(ctx context.Context, actor kernel.Actor, m *Mailbox) (*Mailbox, error)
	DeleteMailbox(ctx context.Context, actor kernel.Actor, m *Mailbox) error
	ListMailboxes(ctx context.Context, actor kernel.Actor) ([]*Mailbox, error)
}

// Drafts keeps drafts, with the same rules as Store.
type Drafts interface {
	InsertDraft(ctx context.Context, d *Draft) error
	GetDraft(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*Draft, error)
	SaveDraft(ctx context.Context, actor kernel.Actor, d *Draft) (*Draft, error)
	DeleteDraft(ctx context.Context, actor kernel.Actor, d *Draft) error
	// SaveDraftFiles saves the draft with its attachments added and removed,
	// in one transaction (version check as SaveDraft).
	SaveDraftFiles(ctx context.Context, actor kernel.Actor, d *Draft, add []AttachmentFile, remove []uuid.UUID) (*Draft, error)
	// DraftFiles returns the bytes of the draft's attachments by id.
	DraftFiles(ctx context.Context, actor kernel.Actor, draft uuid.UUID) (map[uuid.UUID][]byte, error)
	// SentWithoutApproval counts the mailbox's drafts sent since then that
	// needed no approval (allowlist or direct).
	SentWithoutApproval(ctx context.Context, actor kernel.Actor, mailbox uuid.UUID, since time.Time) (int, error)
	// ListDrafts is a read model: newest first.
	ListDrafts(ctx context.Context, actor kernel.Actor, f DraftFilter) ([]*Draft, error)
}

// Uploads keeps files on their way to a draft.
type Uploads interface {
	// InsertUpload adds an upload unless the account has max of them that
	// are neither used nor expired; then it is kernel.Exhausted. Two at the
	// same time cannot both take the last place.
	InsertUpload(ctx context.Context, u *Upload, max int, now time.Time) error
	// UploadByToken finds an upload of an active account by its token's
	// hash. The token is the right to it, so there is no actor.
	UploadByToken(ctx context.Context, tokenHash []byte) (*Upload, error)
	GetUpload(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*Upload, error)
	// SaveUpload writes u if the stored version is still the one u was read
	// with (otherwise kernel.Conflict) and moves u to the new version.
	// Pieces that no longer belong to it go in the same transaction.
	SaveUpload(ctx context.Context, u *Upload) error
	// ReserveUpload is SaveUpload for one that takes room for its file. If
	// all files together would then take more than space, it is NoSpace. Two
	// at the same time cannot both take the last room.
	ReserveUpload(ctx context.Context, u *Upload, space int64, now time.Time) error
	// AddChunk keeps piece n of the running transfer; kernel.Conflict if
	// another one took its place.
	AddChunk(ctx context.Context, u *Upload, n int, data []byte) error
	// SaveDraftUpload saves the draft with the upload's bytes as its file f
	// and the used upload, in one transaction; version checks as SaveDraft
	// and SaveUpload.
	SaveDraftUpload(ctx context.Context, actor kernel.Actor, d *Draft, f AttachmentInfo, u *Upload) (*Draft, error)
	// DeleteExpiredUploads deletes what expired by now, except transfers
	// that started after stalled.
	DeleteExpiredUploads(ctx context.Context, now, stalled time.Time) (int64, error)
}

// SharedFiles keeps what is known about files behind links; Files has their
// bytes.
type SharedFiles interface {
	// SaveDraftShared saves the draft, its new file f and the used upload,
	// in one transaction; version checks as SaveDraft and SaveUpload.
	SaveDraftShared(ctx context.Context, actor kernel.Actor, d *Draft, f *SharedFile, u *Upload) (*Draft, error)
	// SharedByToken finds the file of an active account. The token is the
	// right to it, so there is no actor.
	SharedByToken(ctx context.Context, token string) (*SharedFile, error)
	// SharedOf returns the files of these drafts.
	SharedOf(ctx context.Context, actor kernel.Actor, drafts []uuid.UUID) ([]*SharedFile, error)
	// SaveShared writes f if the stored version is still the one f was read
	// with; otherwise kernel.Conflict.
	SaveShared(ctx context.Context, f *SharedFile) error
	// UsedSpace is what all files take, those on their way included.
	UsedSpace(ctx context.Context, now time.Time) (int64, error)
	// NeededFiles returns those of files that an upload or a file still
	// available at that time names.
	NeededFiles(ctx context.Context, files []uuid.UUID, at time.Time) ([]uuid.UUID, error)
}

// Files keeps bytes that are too many for the database.
type Files interface {
	// Create starts a new file. It is safe on the disk once Close returned
	// no error.
	Create(id uuid.UUID) (io.WriteCloser, error)
	Open(id uuid.UUID) (io.ReadSeekCloser, error)
	// Delete is content if there is no such file.
	Delete(id uuid.UUID) error
	List() ([]uuid.UUID, error)
}

// Operator tells what the operator set. It may change at any time.
type Operator interface {
	Limits(ctx context.Context) (Limits, error)
}

// Tokens makes random tokens. Only a token's hash is kept.
type Tokens interface {
	NewToken() string
	HashToken(token string) []byte
}

// DraftFilter selects a page of drafts.
type DraftFilter struct {
	// Mailbox is zero for all mailboxes.
	Mailbox uuid.UUID
	// States are empty for every state.
	States []DraftState
	Before uuid.UUID
	Limit  int
}

// Changes tells open web apps that something changed (a hint to read
// again). Optional.
type Changes interface {
	DraftChanged(account uuid.UUID, id uuid.UUID)
	MailboxChanged(account uuid.UUID, id uuid.UUID)
}

// Notifier tells the owner that a draft waits for approval. It never fails
// the action.
type Notifier interface {
	Waiting(ctx context.Context, account uuid.UUID, d DraftData, mailbox string)
}

// Vault seals the app passwords. The mailbox id is bound in, so a sealed
// password works only for its own mailbox.
type Vault interface {
	Seal(mailbox uuid.UUID, password string) ([]byte, error)
	Open(mailbox uuid.UUID, sealed []byte) (string, error)
}

// Login is everything needed to reach a mailbox.
type Login struct {
	Address  string
	Username string
	Password string
	IMAP     Server
	SMTP     Server
}

// IMAP reads and files messages. Its refusals are kernel errors with a text
// for the owner (wrong password, server not reachable); they never show the
// password.
type IMAP interface {
	// Check logs in and finds the special folders.
	Check(ctx context.Context, l Login) (Folders, error)
	Folders(ctx context.Context, l Login) ([]Folder, error)
	Search(ctx context.Context, l Login, q Query) ([]Summary, error)
	Message(ctx context.Context, l Login, folder string, uid uint32, maxChars int) (Message, error)
	// Attachment returns one attachment of a message, by the id Message
	// lists; kernel.Invalid if it is larger than max.
	Attachment(ctx context.Context, l Login, folder string, uid uint32, id string, max int64) (AttachmentFile, error)
	// Move moves a message to another folder.
	Move(ctx context.Context, l Login, folder string, uid uint32, to string) error
	// Mark sets and clears flags: "seen", "flagged", "answered".
	Mark(ctx context.Context, l Login, folder string, uid uint32, set, clear []string) error
	// Append files a message; draft marks it as a draft, otherwise as seen.
	Append(ctx context.Context, l Login, folder string, msg []byte, draft bool) (Copy, error)
	// Remove deletes a message filed by Append, if the folder still has it.
	Remove(ctx context.Context, l Login, folder string, c Copy) error
}

// SMTP sends messages; refusals as with IMAP.
type SMTP interface {
	// Check logs in without sending anything.
	Check(ctx context.Context, l Login) error
	// MaxMessage is the largest message the server says it takes, in bytes;
	// 0 if it names no limit.
	MaxMessage(ctx context.Context, l Login) (int64, error)
	// Send hands a message to the server, unless it is larger than the
	// server takes (FitsServer). A kernel.Precondition is a refusal; any
	// other error leaves open whether it left.
	Send(ctx context.Context, l Login, from string, to []string, msg []byte) error
}

// Discovery suggests server settings for an address.
type Discovery interface {
	Suggest(ctx context.Context, address string) (Suggestion, error)
}

// Audit records what happened. It never fails the action.
type Audit interface {
	Record(ctx context.Context, actor kernel.Actor, action string, mailbox uuid.UUID, object string, err error)
}

// Suggestion are server settings found for an address.
type Suggestion struct {
	Found    bool
	Source   string // "autoconfig", "ispdb", "mx"
	Provider string
	Username string
	IMAP     Server
	SMTP     Server
}

// Folder is one folder of a mailbox.
type Folder struct {
	Name string
	// Special is "inbox", "drafts", "sent", "trash", "junk", "archive" or "".
	Special  string
	Messages uint32
	Unseen   uint32
}

// Query selects messages of one folder.
type Query struct {
	Folder  string
	From    string
	To      string
	Subject string
	Text    string
	Since   time.Time
	Before  time.Time
	Unread  bool
	Limit   int
}

// Summary is one message in a list.
type Summary struct {
	UID            uint32
	Date           time.Time
	From           []string
	To             []string
	Subject        string
	Snippet        string
	Flags          []string
	HasAttachments bool
}

// Attachment is listed with a message; get_attachment fetches it by ID.
type Attachment struct {
	ID   string
	Name string
	Type string
	Size int64
}

// Message is one message to read.
type Message struct {
	UID         uint32
	Folder      string
	Date        time.Time
	From        []string
	To          []string
	Cc          []string
	ReplyTo     []string
	Subject     string
	MessageID   string
	InReplyTo   string
	References  []string
	Text        string
	Truncated   bool
	Attachments []Attachment
}
