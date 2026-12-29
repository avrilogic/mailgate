package pg

import (
	"context"
	"encoding/json"
	"errors"
	"time"
	"uuid"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/kernel"
	"mailgate/internal/mail"
)

// Drafts implements mail.Drafts.
type Drafts struct {
	db *pgxpool.Pool
	q  *Queries
}

var _ mail.Drafts = Drafts{}

// NewDrafts returns a draft store on the pool.
func NewDrafts(db *pgxpool.Pool) Drafts { return Drafts{db: db, q: New(db)} }

func idOrNull(id uuid.UUID) *uuid.UUID {
	if id == uuid.Nil() {
		return nil
	}
	return &id
}

func idOrZero(id *uuid.UUID) uuid.UUID {
	if id == nil {
		return uuid.Nil()
	}
	return *id
}

func restoreDraft(r Draft) *mail.Draft {
	var files []mail.AttachmentInfo
	_ = json.Unmarshal(r.Attachments, &files) // written by encodeFiles only
	return mail.RestoreDraft(mail.DraftData{
		Attachments: files,
		ID:          r.ID, MailboxID: r.MailboxID, AccountID: r.AccountID, Version: r.Version, State: r.State,
		Content: mail.Content{
			To: r.ToAddresses, Cc: r.CcAddresses, Bcc: r.BccAddresses, Subject: r.Subject, Text: r.Text, HTML: r.Html,
		},
		InReplyTo: r.InReplyTo, References: r.Refs, MessageID: r.MessageID, Connection: idOrZero(r.ConnectionID),
		DecidedAt: orZero(r.DecidedAt), DecisionNote: r.DecisionNote,
		Copy: mail.Copy{UID: uint32(r.CopyUid), Validity: uint32(r.CopyValidity)}, CopyError: r.CopyError,
		Attempts: int(r.Attempts), LastError: r.LastError,
		SendingSince: orZero(r.SendingSince), SentAt: orZero(r.SentAt),
		CreatedAt: r.CreatedAt, UpdatedAt: r.UpdatedAt,
	})
}

func draftChanged() error {
	return kernel.Fail(kernel.Conflict, "the draft was changed in the meantime; read it again")
}

// InsertDraft adds a draft.
func (s Drafts) InsertDraft(ctx context.Context, x *mail.Draft) error {
	d := x.Data()
	return s.q.InsertDraft(ctx, InsertDraftParams{
		ID: d.ID, MailboxID: d.MailboxID, AccountID: d.AccountID, Version: d.Version, State: d.State,
		ToAddresses: nonNil(d.To), CcAddresses: nonNil(d.Cc), BccAddresses: nonNil(d.Bcc),
		Subject: d.Subject, Text: d.Text, InReplyTo: d.InReplyTo, Refs: nonNil(d.References), MessageID: d.MessageID,
		ConnectionID: idOrNull(d.Connection), DecidedAt: orNull(d.DecidedAt), DecisionNote: d.DecisionNote,
		CopyUid: int64(d.Copy.UID), CopyValidity: int64(d.Copy.Validity), CopyError: d.CopyError,
		Attempts: int32(d.Attempts), LastError: d.LastError,
		SendingSince: orNull(d.SendingSince), SentAt: orNull(d.SentAt), CreatedAt: d.CreatedAt, UpdatedAt: d.UpdatedAt,
		Attachments: encodeFiles(d.Attachments), Html: d.HTML,
	})
}

func encodeFiles(files []mail.AttachmentInfo) []byte {
	if files == nil {
		files = []mail.AttachmentInfo{}
	}
	b, _ := json.Marshal(files)
	return b
}

// GetDraft reads one draft of the actor.
func (s Drafts) GetDraft(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*mail.Draft, error) {
	r, err := s.q.GetDraft(ctx, GetDraftParams{ID: id, AccountID: actor.ID})
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, kernel.Fail(kernel.NotFound, "there is no such draft")
	}
	if err != nil {
		return nil, err
	}
	return restoreDraft(r), nil
}

// SaveDraft writes the draft if nobody changed it since it was read.
func (s Drafts) SaveDraft(ctx context.Context, actor kernel.Actor, x *mail.Draft) (*mail.Draft, error) {
	return save(ctx, s.q, actor, x)
}

// SaveDraftFiles saves the draft and its added and removed files together.
func (s Drafts) SaveDraftFiles(ctx context.Context, actor kernel.Actor, x *mail.Draft, add []mail.AttachmentFile, remove []uuid.UUID) (*mail.Draft, error) {
	var saved *mail.Draft
	err := pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		var err error
		if saved, err = save(ctx, q, actor, x); err != nil {
			return err
		}
		for _, f := range add {
			if err := q.InsertDraftFile(ctx, InsertDraftFileParams{ID: f.ID, DraftID: x.Data().ID, AccountID: actor.ID, Data: f.Data}); err != nil {
				return err
			}
		}
		for _, id := range remove {
			if err := q.DeleteDraftFile(ctx, DeleteDraftFileParams{ID: id, AccountID: actor.ID}); err != nil {
				return err
			}
			if err := q.DeleteSharedFile(ctx, DeleteSharedFileParams{ID: id, AccountID: actor.ID}); err != nil {
				return err
			}
		}
		return nil
	})
	return saved, err
}

// DraftFiles returns the bytes of a draft's files.
func (s Drafts) DraftFiles(ctx context.Context, actor kernel.Actor, draft uuid.UUID) (map[uuid.UUID][]byte, error) {
	rows, err := s.q.DraftFiles(ctx, DraftFilesParams{DraftID: draft, AccountID: actor.ID})
	if err != nil {
		return nil, err
	}
	out := make(map[uuid.UUID][]byte, len(rows))
	for _, r := range rows {
		out[r.ID] = r.Data
	}
	return out, nil
}

func save(ctx context.Context, q *Queries, actor kernel.Actor, x *mail.Draft) (*mail.Draft, error) {
	d := x.Data()
	r, err := q.SaveDraft(ctx, SaveDraftParams{
		ID: d.ID, AccountID: actor.ID, Version: d.Version, State: d.State,
		ToAddresses: nonNil(d.To), CcAddresses: nonNil(d.Cc), BccAddresses: nonNil(d.Bcc),
		Subject: d.Subject, Text: d.Text, DecidedAt: orNull(d.DecidedAt), DecisionNote: d.DecisionNote,
		CopyUid: int64(d.Copy.UID), CopyValidity: int64(d.Copy.Validity), CopyError: d.CopyError,
		Attempts: int32(d.Attempts), LastError: d.LastError,
		SendingSince: orNull(d.SendingSince), SentAt: orNull(d.SentAt), UpdatedAt: d.UpdatedAt,
		Attachments: encodeFiles(d.Attachments), Html: d.HTML,
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, draftChanged()
	}
	if err != nil {
		return nil, err
	}
	return restoreDraft(r), nil
}

// DeleteDraft removes the draft if nobody changed it since it was read.
func (s Drafts) DeleteDraft(ctx context.Context, actor kernel.Actor, x *mail.Draft) error {
	d := x.Data()
	rows, err := s.q.DeleteDraft(ctx, DeleteDraftParams{ID: d.ID, AccountID: actor.ID, Version: d.Version})
	if err == nil && rows == 0 {
		return draftChanged()
	}
	return err
}

// SentWithoutApproval counts the mailbox's sends without approval since then.
func (s Drafts) SentWithoutApproval(ctx context.Context, actor kernel.Actor, mailbox uuid.UUID, since time.Time) (int, error) {
	n, err := s.q.SentWithoutApproval(ctx, SentWithoutApprovalParams{AccountID: actor.ID, MailboxID: mailbox, SentAt: &since})
	return int(n), err
}

// ListDrafts reads a page of the actor's drafts, newest first.
func (s Drafts) ListDrafts(ctx context.Context, actor kernel.Actor, f mail.DraftFilter) ([]*mail.Draft, error) {
	states := make([]string, len(f.States))
	for i, st := range f.States {
		states[i] = string(st)
	}
	rows, err := s.q.ListDrafts(ctx, ListDraftsParams{
		AccountID: actor.ID, MailboxID: idOrNull(f.Mailbox), States: states,
		Before: idOrNull(f.Before), PageSize: int32(f.Limit),
	})
	if err != nil {
		return nil, err
	}
	list := make([]*mail.Draft, len(rows))
	for i, r := range rows {
		list[i] = restoreDraft(r)
	}
	return list, nil
}
