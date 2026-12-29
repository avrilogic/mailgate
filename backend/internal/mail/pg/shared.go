package pg

import (
	"context"
	"errors"
	"time"
	"uuid"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/kernel"
	"mailgate/internal/mail"
)

// Shared implements mail.SharedFiles.
type Shared struct {
	db *pgxpool.Pool
	q  *Queries
}

var _ mail.SharedFiles = Shared{}

// NewShared returns a store on the pool.
func NewShared(db *pgxpool.Pool) Shared { return Shared{db: db, q: New(db)} }

func restoreShared(r SharedFile) *mail.SharedFile {
	return mail.RestoreShared(mail.SharedData{
		AttachmentInfo: mail.AttachmentInfo{ID: r.ID, Name: r.Name, Type: r.ContentType, Size: r.Size, SHA256: r.Sha256, Link: true},
		DraftID:        r.DraftID, AccountID: r.AccountID, Version: r.Version, Token: r.Token, File: r.File,
		KeepDays: int(r.KeepDays), KeepAfterDays: int(r.KeepAfterDays), ExpiresAt: r.ExpiresAt,
		Served: r.Served, Downloads: int(r.Downloads), DownloadedAt: orZero(r.DownloadedAt), EndedAt: orZero(r.EndedAt),
	})
}

// SaveDraftShared puts the upload's file on the draft, behind a link.
func (s Shared) SaveDraftShared(ctx context.Context, actor kernel.Actor, x *mail.Draft, f *mail.SharedFile, u *mail.Upload) (*mail.Draft, error) {
	var saved *mail.Draft
	err := pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		var err error
		if saved, err = save(ctx, q, actor, x); err != nil {
			return err
		}
		if err := writeUpload(ctx, q, u); err != nil {
			return err
		}
		d := f.Data()
		return q.InsertSharedFile(ctx, InsertSharedFileParams{
			ID: d.ID, DraftID: d.DraftID, AccountID: d.AccountID, Version: d.Version, Token: d.Token, File: d.File,
			Name: d.Name, ContentType: d.Type, Size: d.Size, Sha256: d.SHA256,
			KeepDays: int32(d.KeepDays), KeepAfterDays: int32(d.KeepAfterDays), ExpiresAt: d.ExpiresAt,
			Served: d.Served, Downloads: int32(d.Downloads), DownloadedAt: orNull(d.DownloadedAt), EndedAt: orNull(d.EndedAt),
		})
	})
	return saved, err
}

// SharedByToken finds the file a link leads to.
func (s Shared) SharedByToken(ctx context.Context, token string) (*mail.SharedFile, error) {
	r, err := s.q.SharedFileByToken(ctx, token)
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, kernel.Fail(kernel.NotFound, "there is no such file")
	}
	if err != nil {
		return nil, err
	}
	return restoreShared(r), nil
}

// SharedOf returns the files of these drafts.
func (s Shared) SharedOf(ctx context.Context, actor kernel.Actor, drafts []uuid.UUID) ([]*mail.SharedFile, error) {
	rows, err := s.q.SharedFilesOf(ctx, SharedFilesOfParams{AccountID: actor.ID, Drafts: drafts})
	if err != nil {
		return nil, err
	}
	out := make([]*mail.SharedFile, len(rows))
	for i, r := range rows {
		out[i] = restoreShared(r)
	}
	return out, nil
}

// SaveShared writes what changes in the life of a file.
func (s Shared) SaveShared(ctx context.Context, f *mail.SharedFile) error {
	d := f.Data()
	n, err := s.q.SaveSharedFile(ctx, SaveSharedFileParams{
		ID: d.ID, AccountID: d.AccountID, Version: d.Version, ExpiresAt: d.ExpiresAt, Served: d.Served,
		Downloads: int32(d.Downloads), DownloadedAt: orNull(d.DownloadedAt), EndedAt: orNull(d.EndedAt),
	})
	if err == nil && n == 0 {
		return kernel.Fail(kernel.Conflict, "the file was changed in the meantime; try again")
	}
	return err
}

// UsedSpace is what all files take.
func (s Shared) UsedSpace(ctx context.Context, now time.Time) (int64, error) {
	return s.q.UsedSpace(ctx, UsedSpaceParams{Now: now})
}

// NeededFiles returns the files a row still names.
func (s Shared) NeededFiles(ctx context.Context, files []uuid.UUID, at time.Time) ([]uuid.UUID, error) {
	return s.q.NeededFiles(ctx, NeededFilesParams{Files: files, At: at})
}
