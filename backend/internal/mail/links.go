package mail

import (
	"context"
	"fmt"
	"io"
	"log/slog"
	"uuid"

	"mailgate/internal/kernel"
)

// NoSpace refuses a file because all of them together have no more room.
func NoSpace(space int64) error {
	return kernel.Fail(kernel.Exhausted, "there is no room for this file: all files behind links may take %s together. Try again when older ones have expired, or ask an admin", Size(space))
}

// again repeats what lost against somebody else at the same moment, such as
// two downloads that end together.
func again(f func() error) error {
	for try := 1; ; try++ {
		if err := f(); try == 5 || !kernel.Is(err, kernel.Conflict) {
			return err
		}
	}
}

// sharedOf returns the draft's files behind links, in no order.
func (s *Service) sharedOf(ctx context.Context, actor kernel.Actor, drafts ...*Draft) ([]*SharedFile, error) {
	var ids []uuid.UUID
	for _, d := range drafts {
		for _, a := range d.d.Attachments {
			if a.Link {
				ids = append(ids, d.d.ID)
				break
			}
		}
	}
	if len(ids) == 0 {
		return nil, nil
	}
	return s.Shared.SharedOf(ctx, actor, ids)
}

// renewLinks starts the time of the draft's files over and returns their
// links, in the order of the draft.
func (s *Service) renewLinks(ctx context.Context, actor kernel.Actor, d *Draft) (links []Link, err error) {
	err = again(func() error {
		shared, err := s.sharedOf(ctx, actor, d)
		if err != nil {
			return err
		}
		links = links[:0]
		for _, a := range d.d.Attachments {
			for _, f := range shared {
				if !a.Link || f.d.ID != a.ID {
					continue
				}
				if err := f.Renew(s.Now()); err != nil {
					return err
				}
				if err := s.Shared.SaveShared(ctx, f); err != nil {
					return err
				}
				links = append(links, Link{URL: s.FilesURL + f.d.Token, SharedData: f.d})
			}
		}
		return nil
	})
	return links, err
}

// FileState is a file behind a link as its owner sees it.
type FileState struct {
	Link
	Available bool
}

// Links returns the files behind links of these drafts by their id.
func (s *Service) Links(ctx context.Context, actor kernel.Actor, drafts ...*Draft) (map[uuid.UUID]FileState, error) {
	shared, err := s.sharedOf(ctx, actor, drafts...)
	if err != nil {
		return nil, err
	}
	out := make(map[uuid.UUID]FileState, len(shared))
	for _, f := range shared {
		out[f.d.ID] = FileState{Link: Link{URL: s.FilesURL + f.d.Token, SharedData: f.d}, Available: f.Available(s.Now())}
	}
	return out, nil
}

// StopSharing ends the link to a file of a draft and deletes the file.
func (s *Service) StopSharing(ctx context.Context, actor kernel.Actor, id, file uuid.UUID) (d *Draft, err error) {
	defer func() {
		s.draftChanged(actor, d)
		s.Audit.Record(ctx, actor, "stop_sharing", mailboxOf(d), id.String(), err)
	}()
	if d, err = s.loadDraft(ctx, actor, id, 0); err != nil {
		return d, err
	}
	var ended *SharedFile
	err = again(func() error {
		shared, err := s.sharedOf(ctx, actor, d)
		if err != nil {
			return err
		}
		for _, f := range shared {
			if f.d.ID == file {
				if err := f.End(actor, s.Now()); err != nil {
					return err
				}
				ended = f
				return s.Shared.SaveShared(ctx, f)
			}
		}
		return kernel.Fail(kernel.NotFound, "the draft has no shared file %s", file)
	})
	if err != nil {
		return d, err
	}
	if s.Files != nil {
		s.dropFile(ended.d.File)
	}
	return d, nil
}

// LinkedFile returns the file a link leads to. A link that never was, one
// that ended and one that expired are the same.
func (s *Service) LinkedFile(ctx context.Context, token string) (SharedData, error) {
	f, err := s.Shared.SharedByToken(ctx, token)
	if err != nil {
		return SharedData{}, err
	}
	if !f.Available(s.Now()) {
		return SharedData{}, kernel.Fail(kernel.NotFound, "there is no such file")
	}
	return f.d, nil
}

// OpenLinkedFile returns the file with its bytes. The caller closes them and
// then says with SentLinkedFile how much went out.
func (s *Service) OpenLinkedFile(ctx context.Context, token string) (SharedData, io.ReadSeekCloser, error) {
	d, err := s.LinkedFile(ctx, token)
	if err != nil {
		return d, nil, err
	}
	if s.Files == nil {
		return d, nil, fmt.Errorf("shared file %s: the server has no folder for files any more", d.ID)
	}
	b, err := s.Files.Open(d.File)
	return d, b, err
}

// SentLinkedFile notes an answer with n bytes of the file; toEnd says that
// its last byte was among them.
func (s *Service) SentLinkedFile(ctx context.Context, token string, n int64, toEnd bool) {
	// Often the reader is gone by now, and that is worth noting.
	ctx = context.WithoutCancel(ctx)
	var before, after SharedData
	err := again(func() error {
		f, err := s.Shared.SharedByToken(ctx, token)
		if err != nil {
			return err
		}
		before = f.d
		f.Sent(n, toEnd, s.Now())
		after = f.d
		return s.Shared.SaveShared(ctx, f)
	})
	if err != nil {
		if !kernel.Is(err, kernel.NotFound) {
			slog.Error("download not noted", "file", before.ID, "err", err)
		}
		return
	}
	if after.Downloads != before.Downloads && s.Changes != nil {
		s.Changes.DraftChanged(after.AccountID, after.DraftID)
	}
}
