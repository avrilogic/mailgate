// Package rpc serves AuditService.
package rpc

import (
	"context"
	"uuid"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/internal/audit"
	"mailgate/internal/kernel"
	"mailgate/internal/platform/rpcx"
)

// Handler implements mailgatev1connect.AuditServiceHandler.
type Handler struct{ Service *audit.Service }

var outcomes = map[audit.Outcome]pb.AuditOutcome{
	audit.OK: pb.AuditOutcome_AUDIT_OUTCOME_OK, audit.Refused: pb.AuditOutcome_AUDIT_OUTCOME_REFUSED, audit.Failed: pb.AuditOutcome_AUDIT_OUTCOME_ERROR,
}

func optional(s string) (uuid.UUID, error) {
	if s == "" {
		return uuid.Nil(), nil
	}
	return rpcx.ID(s)
}

func text(id uuid.UUID) string {
	if id == uuid.Nil() {
		return ""
	}
	return id.String()
}

func (h Handler) ListAudit(ctx context.Context, r *pb.ListAuditRequest) (*pb.ListAuditResponse, error) {
	f := audit.Filter{Limit: int(r.PageSize)}
	var err error
	if f.Connection, err = optional(r.ConnectionId); err != nil {
		return nil, err
	}
	if f.Mailbox, err = optional(r.MailboxId); err != nil {
		return nil, err
	}
	if r.PageToken != "" {
		if f.Before, err = uuid.Parse(r.PageToken); err != nil {
			return nil, kernel.Fail(kernel.Invalid, "the page token is not valid; start with the first page")
		}
	}
	rows, next, err := h.Service.List(ctx, rpcx.Actor(ctx), f)
	if err != nil {
		return nil, err
	}
	out := &pb.ListAuditResponse{NextPageToken: text(next), Entries: make([]*pb.AuditEntry, len(rows))}
	for i, e := range rows {
		out.Entries[i] = &pb.AuditEntry{
			Id: e.ID.String(), At: rpcx.Time(e.At), ConnectionId: text(e.Connection), Action: e.Action,
			MailboxId: text(e.Mailbox), Object: e.Object, Outcome: outcomes[e.Outcome], Detail: e.Detail,
		}
	}
	return out, nil
}
