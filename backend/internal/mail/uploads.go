package mail

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"io"
	"log/slog"
	"uuid"

	"mailgate/internal/kernel"
)

// CreateUpload makes a ticket for one file and returns its token, which is
// told only here.
func (s *Service) CreateUpload(ctx context.Context, actor kernel.Actor, name, contentType string, size int64, sum string) (d UploadData, token string, err error) {
	id := s.NewID()
	defer func() { s.Audit.Record(ctx, actor, "create_upload", uuid.Nil(), id.String(), err) }()
	token = s.Tokens.NewToken()
	u, err := NewUpload(id, actor, s.Tokens.HashToken(token), name, contentType, size, sum, s.Now())
	if err != nil {
		return d, "", err
	}
	if err := s.Uploads.InsertUpload(ctx, u, maxWaitingUploads, s.Now()); err != nil {
		return d, "", err
	}
	return u.Data(), token, nil
}

// ReceiveUpload takes the file for a token. Whatever goes wrong, the token
// stays good for another try until it expires.
func (s *Service) ReceiveUpload(ctx context.Context, token string, in Incoming, body io.Reader) (d UploadData, err error) {
	u, err := s.Uploads.UploadByToken(ctx, s.Tokens.HashToken(token))
	if err != nil {
		return d, err
	}
	// The token speaks for the connection that made the ticket.
	actor := kernel.Actor{ID: u.d.AccountID, Connection: u.d.Connection}
	defer func() { s.Audit.Record(ctx, actor, "upload", uuid.Nil(), u.d.ID.String(), err) }()
	if err := u.Receive(s.Now()); err != nil {
		return d, err
	}
	if in.Size > MaxAttachment {
		return d, ErrTooLarge
	}
	if err := s.Uploads.SaveUpload(ctx, u); err != nil {
		return d, err
	}
	// A sender that goes away ends the body; what follows still has to be
	// written down.
	ctx = context.WithoutCancel(ctx)
	size, sum, err := s.keepBody(ctx, u, body)
	if err == nil {
		err = u.Received(in, size, sum, s.Now())
	}
	if err != nil {
		u.Failed()
		if e := s.Uploads.SaveUpload(ctx, u); e != nil && !kernel.Is(e, kernel.Conflict) {
			slog.Error("failed upload not reopened", "upload", u.d.ID, "err", e)
		}
		return d, err
	}
	if err := s.Uploads.SaveUpload(ctx, u); err != nil {
		return d, err
	}
	return u.Data(), nil
}

// keepBody writes the body to the store piece by piece.
func (s *Service) keepBody(ctx context.Context, u *Upload, body io.Reader) (int64, string, error) {
	hash := sha256.New()
	buf := make([]byte, uploadChunk)
	var size int64
	for n := 0; ; n++ {
		// Not io.ReadFull: it reports a full stop and a broken body alike.
		var k int
		var end error
		for k < len(buf) && end == nil {
			var r int
			r, end = body.Read(buf[k:])
			k += r
		}
		if end != nil && !errors.Is(end, io.EOF) {
			return 0, "", ErrCut
		}
		if size += int64(k); size > MaxAttachment {
			return 0, "", ErrTooLarge
		}
		if k > 0 {
			hash.Write(buf[:k])
			if err := s.Uploads.AddChunk(ctx, u, n, buf[:k]); err != nil {
				return 0, "", err
			}
		}
		if end != nil {
			return size, hex.EncodeToString(hash.Sum(nil)), nil
		}
	}
}

// AttachUpload puts a received file on a draft. If the draft changed
// meanwhile, the upload can still be used.
func (s *Service) AttachUpload(ctx context.Context, actor kernel.Actor, id uuid.UUID, version int64, upload uuid.UUID, name string) (d *Draft, err error) {
	defer func() {
		s.draftChanged(actor, d)
		s.Audit.Record(ctx, actor, "add_attachment", mailboxOf(d), id.String(), err)
	}()
	u, err := s.Uploads.GetUpload(ctx, actor, upload)
	if err != nil {
		return nil, err
	}
	f, err := u.Use(s.NewID(), name, s.Now())
	if err != nil {
		return nil, err
	}
	return s.attach(ctx, actor, id, version, f, func(d *Draft) (*Draft, error) {
		return s.Uploads.SaveDraftUpload(ctx, actor, d, f, u)
	})
}

// SweepUploads deletes what has expired and says how many.
func (s *Service) SweepUploads(ctx context.Context) (int64, error) {
	now := s.Now()
	return s.Uploads.DeleteExpiredUploads(ctx, now, now.Add(-ReceiveLimit))
}
