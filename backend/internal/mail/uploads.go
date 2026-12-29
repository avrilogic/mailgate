package mail

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"io"
	"log/slog"
	"slices"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

// CreateUpload makes a ticket for one file and returns its token, which is
// told only here.
func (s *Service) CreateUpload(ctx context.Context, actor kernel.Actor, name, contentType string, size int64, sum string) (d UploadData, token string, err error) {
	id := s.NewID()
	defer func() { s.Audit.Record(ctx, actor, "create_upload", uuid.Nil(), id.String(), err) }()
	limits, err := s.Operator.Limits(ctx)
	if err != nil {
		return d, "", err
	}
	token = s.Tokens.NewToken()
	u, err := NewUpload(id, actor, s.Tokens.HashToken(token), name, contentType, size, sum, limits, s.Now())
	if err != nil {
		return d, "", err
	}
	if limits.asLink(size) {
		// Better said now than after a long transfer. Room is taken only
		// when it starts.
		used, err := s.Shared.UsedSpace(ctx, s.Now())
		if err != nil {
			return d, "", err
		}
		if used+size > limits.Space {
			return d, "", NoSpace(limits.Space)
		}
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
	limits, err := s.Operator.Limits(ctx)
	if err != nil {
		return d, err
	}
	if err := u.Receive(in.Size, s.NewID(), limits, s.Now()); err != nil {
		return d, err
	}
	// The upload names its file before there is one. A file nothing names
	// may be deleted at any time.
	file := u.d.File
	if file == uuid.Nil() {
		err = s.Uploads.SaveUpload(ctx, u)
	} else {
		err = s.Uploads.ReserveUpload(ctx, u, limits.Space, s.Now())
	}
	if err != nil {
		return d, err
	}
	// A sender that goes away ends the body; what follows still has to be
	// written down.
	ctx = context.WithoutCancel(ctx)
	size, sum, err := s.keepBody(ctx, u, body, limits)
	if err == nil {
		err = u.Received(in, size, sum, limits, s.Now())
	}
	if err != nil {
		u.Failed()
		if e := s.Uploads.SaveUpload(ctx, u); e != nil && !kernel.Is(e, kernel.Conflict) {
			slog.Error("failed upload not reopened", "upload", u.d.ID, "err", e)
		}
		if file != uuid.Nil() {
			s.dropFile(file)
		}
		return d, err
	}
	if err := s.Uploads.SaveUpload(ctx, u); err != nil {
		return d, err
	}
	return u.Data(), nil
}

// dropFile deletes bytes nothing needs any more. If that fails, SweepUploads
// does it.
func (s *Service) dropFile(file uuid.UUID) {
	if err := s.Files.Delete(file); err != nil {
		slog.Warn("file not deleted yet", "file", file, "err", err)
	}
}

// keepBody writes the body piece by piece to the database, or to the file
// the upload names.
func (s *Service) keepBody(ctx context.Context, u *Upload, body io.Reader, limits Limits) (size int64, sum string, err error) {
	hash := sha256.New()
	buf := make([]byte, uploadChunk)
	keep := func(n int, p []byte) error { return s.Uploads.AddChunk(ctx, u, n, p) }
	if u.d.File != uuid.Nil() {
		w, err := s.Files.Create(u.d.File)
		if err != nil {
			return 0, "", err
		}
		defer func() {
			if e := w.Close(); err == nil {
				err = e
			}
		}()
		keep = func(_ int, p []byte) error { _, err := w.Write(p); return err }
	}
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
		size += int64(k)
		if err := u.fits(size, limits); err != nil {
			return 0, "", err
		}
		if k > 0 {
			hash.Write(buf[:k])
			if err := keep(n, buf[:k]); err != nil {
				return 0, "", err
			}
		}
		if end == nil && u.Alive(s.Now()) {
			if err := s.Uploads.SaveUpload(ctx, u); err != nil {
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
	f, file, err := u.Use(s.NewID(), name, s.Now())
	if err != nil {
		return nil, err
	}
	return s.attach(ctx, actor, id, version, f, func(d *Draft, l Limits) (*Draft, error) {
		if !f.Link {
			return s.Uploads.SaveDraftUpload(ctx, actor, d, f, u)
		}
		return s.Shared.SaveDraftShared(ctx, actor, d, NewSharedFile(f, d, file, s.Tokens.NewToken(), l, s.Now()), u)
	})
}

// sweepAfter leaves time to whoever renewed a file in its last moment.
const sweepAfter = time.Minute

// Sweep deletes uploads that have expired and files nothing needs any more,
// and says how many of both. It is the one place that has to be right for
// files to go: whatever deletes the row of a file (its draft, its account)
// need not think of the bytes.
func (s *Service) Sweep(ctx context.Context) (uploads, files int64, err error) {
	now := s.Now()
	if uploads, err = s.Uploads.DeleteExpiredUploads(ctx, now, now.Add(-ReceiveLimit)); err != nil || s.Files == nil {
		return uploads, 0, err
	}
	// First the files, then who needs them: a file is named in the database
	// before it is there, so a new one cannot slip in between.
	list, err := s.Files.List()
	if err != nil || len(list) == 0 {
		return uploads, 0, err
	}
	needed, err := s.Shared.NeededFiles(ctx, list, now.Add(-sweepAfter))
	if err != nil {
		return uploads, 0, err
	}
	for _, f := range list {
		if !slices.Contains(needed, f) {
			if err := s.Files.Delete(f); err != nil {
				return uploads, files, err
			}
			files++
		}
	}
	return uploads, files, nil
}
