package pg

import (
	"context"
	"errors"
	"fmt"
	"time"
	"uuid"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/kernel"
	"mailgate/internal/mail"
)

// Uploads implements mail.Uploads.
type Uploads struct {
	db *pgxpool.Pool
	q  *Queries
}

var _ mail.Uploads = Uploads{}

// NewUploads returns an upload store on the pool.
func NewUploads(db *pgxpool.Pool) Uploads { return Uploads{db: db, q: New(db)} }

func restoreUpload(r Upload) *mail.Upload {
	return mail.RestoreUpload(mail.UploadData{
		ID: r.ID, AccountID: r.AccountID, Connection: idOrZero(r.ConnectionID), Version: r.Version, TokenHash: r.TokenHash,
		Name: r.Name, Type: r.ContentType, WantSize: r.WantSize, WantSHA256: r.WantSha256, Size: r.Size, SHA256: r.Sha256,
		State: r.State, Attempt: int(r.Attempt), File: idOrZero(r.File), Reserved: r.Reserved, ReceivingSince: orZero(r.ReceivingSince),
		CreatedAt: r.CreatedAt, ExpiresAt: r.ExpiresAt,
	})
}

func readUpload(r Upload, err error) (*mail.Upload, error) {
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, kernel.Fail(kernel.NotFound, "there is no such upload, or it has expired; make a new one with create_upload")
	}
	if err != nil {
		return nil, err
	}
	return restoreUpload(r), nil
}

func uploadChanged() error {
	return kernel.Fail(kernel.Conflict, "the upload was used or filled by somebody else in the meantime")
}

// InsertUpload adds an upload while the account has fewer than max.
func (s Uploads) InsertUpload(ctx context.Context, u *mail.Upload, max int, now time.Time) error {
	d := u.Data()
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		if err := q.LockAccount(ctx, d.AccountID); err != nil {
			return err
		}
		n, err := q.CountUploads(ctx, CountUploadsParams{AccountID: d.AccountID, Now: now})
		if err != nil {
			return err
		}
		if n >= int64(max) {
			return kernel.Fail(kernel.Exhausted, "there are %d uploads waiting already; use them, or wait until they expire", n)
		}
		return q.InsertUpload(ctx, InsertUploadParams{
			ID: d.ID, AccountID: d.AccountID, ConnectionID: idOrNull(d.Connection), Version: d.Version, TokenHash: d.TokenHash,
			Name: d.Name, ContentType: d.Type, WantSize: d.WantSize, WantSha256: d.WantSHA256, Size: d.Size, Sha256: d.SHA256,
			State: d.State, Attempt: int32(d.Attempt), File: idOrNull(d.File), Reserved: d.Reserved, ReceivingSince: orNull(d.ReceivingSince),
			CreatedAt: d.CreatedAt, ExpiresAt: d.ExpiresAt,
		})
	})
}

// UploadByToken finds the upload a token opens.
func (s Uploads) UploadByToken(ctx context.Context, tokenHash []byte) (*mail.Upload, error) {
	return readUpload(s.q.UploadByToken(ctx, tokenHash))
}

// GetUpload reads one upload of the actor.
func (s Uploads) GetUpload(ctx context.Context, actor kernel.Actor, id uuid.UUID) (*mail.Upload, error) {
	return readUpload(s.q.GetUpload(ctx, GetUploadParams{ID: id, AccountID: actor.ID}))
}

// SaveUpload writes the upload if nobody changed it since it was read.
func (s Uploads) SaveUpload(ctx context.Context, u *mail.Upload) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error { return writeUpload(ctx, s.q.WithTx(tx), u) })
}

// ReserveUpload saves an upload that takes room for its file, if there is
// any left.
func (s Uploads) ReserveUpload(ctx context.Context, u *mail.Upload, space int64, now time.Time) error {
	return pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		if err := q.LockSpace(ctx); err != nil {
			return err
		}
		d := u.Data()
		used, err := q.UsedSpace(ctx, UsedSpaceParams{ExceptUpload: d.ID, Now: now})
		if err != nil {
			return err
		}
		if used+d.Reserved > space {
			return mail.NoSpace(space)
		}
		return writeUpload(ctx, q, u)
	})
}

func writeUpload(ctx context.Context, q *Queries, u *mail.Upload) error {
	d := u.Data()
	r, err := q.SaveUpload(ctx, SaveUploadParams{
		ID: d.ID, AccountID: d.AccountID, Version: d.Version, Name: d.Name, ContentType: d.Type, Size: d.Size, Sha256: d.SHA256,
		State: d.State, Attempt: int32(d.Attempt), File: idOrNull(d.File), Reserved: d.Reserved,
		ReceivingSince: orNull(d.ReceivingSince), ExpiresAt: d.ExpiresAt,
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return uploadChanged()
	}
	if err != nil {
		return err
	}
	keep := int32(0)
	if d.State == mail.UploadReceiving || d.State == mail.UploadStored {
		keep = int32(d.Attempt)
	}
	if err := q.DeleteUploadChunks(ctx, DeleteUploadChunksParams{UploadID: d.ID, Keep: keep}); err != nil {
		return err
	}
	*u = *restoreUpload(r)
	return nil
}

// AddChunk keeps one piece of the running transfer.
func (s Uploads) AddChunk(ctx context.Context, u *mail.Upload, n int, data []byte) error {
	d := u.Data()
	rows, err := s.q.InsertUploadChunk(ctx, InsertUploadChunkParams{UploadID: d.ID, Attempt: int32(d.Attempt), N: int32(n), Data: data})
	if err == nil && rows == 0 {
		return uploadChanged()
	}
	return err
}

// SaveDraftUpload moves the upload's bytes onto the draft. They stay inside
// the database.
func (s Uploads) SaveDraftUpload(ctx context.Context, actor kernel.Actor, x *mail.Draft, f mail.AttachmentInfo, u *mail.Upload) (*mail.Draft, error) {
	var saved *mail.Draft
	err := pgx.BeginFunc(ctx, s.db, func(tx pgx.Tx) error {
		q := s.q.WithTx(tx)
		var err error
		if saved, err = save(ctx, q, actor, x); err != nil {
			return err
		}
		d := u.Data()
		rows, err := q.InsertDraftFileFromUpload(ctx, InsertDraftFileFromUploadParams{
			ID: f.ID, DraftID: x.Data().ID, AccountID: actor.ID, UploadID: d.ID, Attempt: int32(d.Attempt),
		})
		if err != nil {
			return err
		}
		if err := writeUpload(ctx, q, u); err != nil {
			return err
		}
		if rows == 0 {
			return fmt.Errorf("upload %s is stored but has no bytes", d.ID)
		}
		return nil
	})
	return saved, err
}

// DeleteExpiredUploads deletes expired uploads with their bytes.
func (s Uploads) DeleteExpiredUploads(ctx context.Context, now, stalled time.Time) (int64, error) {
	return s.q.DeleteExpiredUploads(ctx, DeleteExpiredUploadsParams{Now: now, Stalled: &stalled})
}
