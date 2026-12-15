package mail

import (
	"context"
	"slices"
	"strconv"
	"strings"
	"uuid"

	"mailgate/internal/kernel"
)

var flags = []string{"seen", "flagged", "answered"}

func (s *Service) organize(ctx context.Context, actor kernel.Actor, mailbox uuid.UUID) (*Mailbox, Login, error) {
	m, l, err := s.open(ctx, actor, mailbox)
	if err != nil {
		return nil, Login{}, err
	}
	return m, l, m.MayOrganize()
}

func where(folder string, uid uint32) string {
	return folder + "/" + strconv.FormatUint(uint64(uid), 10)
}

func clean(folder string) string {
	if folder = strings.TrimSpace(folder); folder == "" {
		return "INBOX"
	}
	return folder
}

// MoveMessage moves a message to another folder of the same mailbox.
func (s *Service) MoveMessage(ctx context.Context, actor kernel.Actor, mailbox uuid.UUID, folder string, uid uint32, to string) (err error) {
	folder, to = clean(folder), strings.TrimSpace(to)
	defer func() { s.Audit.Record(ctx, actor, "move_message", mailbox, where(folder, uid)+" → "+to, err) }()
	if uid == 0 || to == "" {
		return kernel.Fail(kernel.Invalid, "uid and to_folder are required")
	}
	if to == folder {
		return kernel.Fail(kernel.Invalid, "the message is in %q already", to)
	}
	_, l, err := s.organize(ctx, actor, mailbox)
	if err != nil {
		return err
	}
	return s.IMAP.Move(ctx, l, folder, uid, to)
}

// MarkMessage sets and clears flags of a message.
func (s *Service) MarkMessage(ctx context.Context, actor kernel.Actor, mailbox uuid.UUID, folder string, uid uint32, set, clear []string) (err error) {
	folder = clean(folder)
	defer func() { s.Audit.Record(ctx, actor, "mark_message", mailbox, where(folder, uid), err) }()
	for _, f := range slices.Concat(set, clear) {
		if !slices.Contains(flags, f) {
			return kernel.Fail(kernel.Invalid, "unknown flag %q; use seen, flagged or answered", f)
		}
	}
	if uid == 0 || len(set)+len(clear) == 0 {
		return kernel.Fail(kernel.Invalid, "uid and at least one flag are required")
	}
	_, l, err := s.organize(ctx, actor, mailbox)
	if err != nil {
		return err
	}
	return s.IMAP.Mark(ctx, l, folder, uid, set, clear)
}

// TrashMessage moves a message to the Trash folder; mailgate never deletes
// for good.
func (s *Service) TrashMessage(ctx context.Context, actor kernel.Actor, mailbox uuid.UUID, folder string, uid uint32) (err error) {
	folder = clean(folder)
	defer func() { s.Audit.Record(ctx, actor, "delete_message", mailbox, where(folder, uid), err) }()
	if uid == 0 {
		return kernel.Fail(kernel.Invalid, "uid is required")
	}
	_, l, err := s.organize(ctx, actor, mailbox)
	if err != nil {
		return err
	}
	list, err := s.IMAP.Folders(ctx, l)
	if err != nil {
		return err
	}
	trash := ""
	for _, f := range list {
		if f.Special == "trash" || trash == "" && slices.Contains([]string{"trash", "papierkorb", "deleted items", "inbox.trash", "[gmail]/trash"}, strings.ToLower(f.Name)) {
			trash = f.Name
		}
	}
	if trash == "" {
		return kernel.Fail(kernel.Precondition, "the mailbox has no Trash folder; mailgate does not delete for good")
	}
	if strings.EqualFold(folder, trash) {
		return kernel.Fail(kernel.Precondition, "the message is in the Trash already; mailgate does not delete for good")
	}
	return s.IMAP.Move(ctx, l, folder, uid, trash)
}
