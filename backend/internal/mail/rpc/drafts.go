package rpc

import (
	"context"
	"time"
	"uuid"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/internal/kernel"
	"mailgate/internal/mail"
	"mailgate/internal/platform/rpcx"
)

// Drafts implements mailgatev1connect.DraftServiceHandler.
type Drafts struct{ Service *mail.Service }

var draftStates = map[mail.DraftState]pb.DraftState{
	mail.StateDraft: pb.DraftState_DRAFT_STATE_DRAFT, mail.StateWaiting: pb.DraftState_DRAFT_STATE_WAITING,
	mail.StateApproved: pb.DraftState_DRAFT_STATE_APPROVED, mail.StateSending: pb.DraftState_DRAFT_STATE_SENDING,
	mail.StateSent: pb.DraftState_DRAFT_STATE_SENT, mail.StateRejected: pb.DraftState_DRAFT_STATE_REJECTED,
	mail.StateFailed: pb.DraftState_DRAFT_STATE_FAILED,
}

func text(id uuid.UUID) string {
	if id == uuid.Nil() {
		return ""
	}
	return id.String()
}

func link(f mail.FileState) *pb.FileLink {
	return &pb.FileLink{
		Url: f.URL, Available: f.Available, LastDay: f.LastDay().Format(time.DateOnly), Downloads: int32(f.Downloads),
		FirstDownloadedAt: rpcx.Time(f.DownloadedAt), EndedAt: rpcx.Time(f.EndedAt),
	}
}

func (h Drafts) toProto(x *mail.Draft, links map[uuid.UUID]mail.FileState) *pb.Draft {
	d := x.Data()
	files := make([]*pb.DraftAttachment, len(d.Attachments))
	for i, a := range d.Attachments {
		files[i] = &pb.DraftAttachment{Id: a.ID.String(), Name: a.Name, Type: a.Type, Size: a.Size}
		if f, ok := links[a.ID]; ok {
			files[i].Link = link(f)
		}
	}
	return &pb.Draft{
		Attachments: files,
		Id:          d.ID.String(), Version: d.Version, MailboxId: d.MailboxID.String(), State: draftStates[d.State],
		To: d.To, Cc: d.Cc, Bcc: d.Bcc, Subject: d.Subject, Text: d.Text, Html: d.HTML, InReplyTo: d.InReplyTo,
		ConnectionId: text(d.Connection), DecisionNote: d.DecisionNote, LastError: d.LastError, CopyError: d.CopyError,
		Attempts: int32(d.Attempts), Stalled: h.Service.Stalled(x),
		DecidedAt: rpcx.Time(d.DecidedAt), SentAt: rpcx.Time(d.SentAt),
		CreatedAt: rpcx.Time(d.CreatedAt), UpdatedAt: rpcx.Time(d.UpdatedAt),
	}
}

// answer translates drafts with the state of their links.
func (h Drafts) answer(ctx context.Context, list ...*mail.Draft) ([]*pb.Draft, error) {
	links, err := h.Service.Links(ctx, rpcx.Actor(ctx), list...)
	if err != nil {
		return nil, err
	}
	out := make([]*pb.Draft, len(list))
	for i, d := range list {
		out[i] = h.toProto(d, links)
	}
	return out, nil
}

func (h Drafts) ListDrafts(ctx context.Context, r *pb.ListDraftsRequest) (*pb.ListDraftsResponse, error) {
	f := mail.DraftFilter{Limit: int(r.PageSize)}
	var err error
	if r.MailboxId != "" {
		if f.Mailbox, err = rpcx.ID(r.MailboxId); err != nil {
			return nil, err
		}
	}
	for _, st := range r.States {
		f.States = append(f.States, back(draftStates, st))
	}
	if r.PageToken != "" {
		if f.Before, err = uuid.Parse(r.PageToken); err != nil {
			return nil, kernel.Fail(kernel.Invalid, "the page token is not valid; start with the first page")
		}
	}
	list, next, err := h.Service.ListDrafts(ctx, rpcx.Actor(ctx), f)
	if err != nil {
		return nil, err
	}
	drafts, err := h.answer(ctx, list...)
	if err != nil {
		return nil, err
	}
	return &pb.ListDraftsResponse{NextPageToken: text(next), Drafts: drafts}, nil
}

func (h Drafts) GetDraft(ctx context.Context, r *pb.GetDraftRequest) (*pb.GetDraftResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	d, err := h.Service.GetDraft(ctx, rpcx.Actor(ctx), id)
	if err != nil {
		return nil, err
	}
	out, err := h.answer(ctx, d)
	if err != nil {
		return nil, err
	}
	return &pb.GetDraftResponse{Draft: out[0]}, nil
}

func (h Drafts) ApproveDraft(ctx context.Context, r *pb.ApproveDraftRequest) (*pb.ApproveDraftResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	d, err := h.Service.Approve(ctx, rpcx.Actor(ctx), id, r.Version)
	if err != nil {
		return nil, err
	}
	out, err := h.answer(ctx, d)
	if err != nil {
		return nil, err
	}
	return &pb.ApproveDraftResponse{Draft: out[0]}, nil
}

func (h Drafts) RejectDraft(ctx context.Context, r *pb.RejectDraftRequest) (*pb.RejectDraftResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	d, err := h.Service.Reject(ctx, rpcx.Actor(ctx), id, r.Version, r.Note)
	if err != nil {
		return nil, err
	}
	out, err := h.answer(ctx, d)
	if err != nil {
		return nil, err
	}
	return &pb.RejectDraftResponse{Draft: out[0]}, nil
}

func (h Drafts) RetryDraft(ctx context.Context, r *pb.RetryDraftRequest) (*pb.RetryDraftResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	d, err := h.Service.Retry(ctx, rpcx.Actor(ctx), id, r.Version)
	if err != nil {
		return nil, err
	}
	out, err := h.answer(ctx, d)
	if err != nil {
		return nil, err
	}
	return &pb.RetryDraftResponse{Draft: out[0]}, nil
}

func (h Drafts) DeleteDraft(ctx context.Context, r *pb.DeleteDraftRequest) (*pb.DeleteDraftResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	return &pb.DeleteDraftResponse{}, h.Service.DeleteDraft(ctx, rpcx.Actor(ctx), id, r.Version)
}

func (h Drafts) GetDraftAttachment(ctx context.Context, r *pb.GetDraftAttachmentRequest) (*pb.GetDraftAttachmentResponse, error) {
	id, err := rpcx.ID(r.DraftId)
	if err != nil {
		return nil, err
	}
	file, err := rpcx.ID(r.AttachmentId)
	if err != nil {
		return nil, err
	}
	f, err := h.Service.DraftFile(ctx, rpcx.Actor(ctx), id, file)
	if err != nil {
		return nil, err
	}
	return &pb.GetDraftAttachmentResponse{
		Attachment: &pb.DraftAttachment{Id: f.ID.String(), Name: f.Name, Type: f.Type, Size: f.Size}, Data: f.Data,
	}, nil
}

func (h Drafts) StopSharing(ctx context.Context, r *pb.StopSharingRequest) (*pb.StopSharingResponse, error) {
	id, err := rpcx.ID(r.DraftId)
	if err != nil {
		return nil, err
	}
	file, err := rpcx.ID(r.AttachmentId)
	if err != nil {
		return nil, err
	}
	d, err := h.Service.StopSharing(ctx, rpcx.Actor(ctx), id, file)
	if err != nil {
		return nil, err
	}
	out, err := h.answer(ctx, d)
	if err != nil {
		return nil, err
	}
	return &pb.StopSharingResponse{Draft: out[0]}, nil
}
