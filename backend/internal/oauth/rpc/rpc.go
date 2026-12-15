// Package rpc serves ConnectionService: the consent page and the list of
// connections.
package rpc

import (
	"context"
	"net/url"
	"uuid"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/internal/oauth"
	"mailgate/internal/platform/rpcx"
)

// Handler implements mailgatev1connect.ConnectionServiceHandler.
type Handler struct{ Service *oauth.Service }

func toProto(d oauth.ConnectionData, client string) *pb.Connection {
	ids := make([]string, len(d.Mailboxes))
	for i, id := range d.Mailboxes {
		ids[i] = id.String()
	}
	return &pb.Connection{
		Id: d.ID.String(), Version: d.Version, Name: d.Name, ClientName: client, MailboxIds: ids,
		CreatedAt: rpcx.Time(d.CreatedAt), LastUsedAt: rpcx.Time(d.LastUsedAt), RevokedAt: rpcx.Time(d.RevokedAt),
	}
}

func ids(list []string) ([]uuid.UUID, error) {
	out := make([]uuid.UUID, len(list))
	for i, s := range list {
		id, err := rpcx.ID(s)
		if err != nil {
			return nil, err
		}
		out[i] = id
	}
	return out, nil
}

func (h Handler) GetAuthorizationRequest(ctx context.Context, r *pb.GetAuthorizationRequestRequest) (*pb.GetAuthorizationRequestResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	p, err := h.Service.Pending(ctx, rpcx.Actor(ctx), id)
	if err != nil {
		return nil, err
	}
	out := &pb.GetAuthorizationRequestResponse{ClientName: p.Client.Name}
	if u, err := url.Parse(p.Request.RedirectURI); err == nil {
		out.RedirectHost = u.Host
		if out.RedirectHost == "" {
			out.RedirectHost = u.Scheme + ":"
		}
	}
	if p.Existing != nil {
		out.Existing = toProto(p.Existing.Data(), p.Client.Name)
	}
	return out, nil
}

func (h Handler) DecideAuthorization(ctx context.Context, r *pb.DecideAuthorizationRequest) (*pb.DecideAuthorizationResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	mailboxes, err := ids(r.MailboxIds)
	if err != nil {
		return nil, err
	}
	to, err := h.Service.Decide(ctx, rpcx.Actor(ctx), id, r.Allow, r.Name, mailboxes)
	if err != nil {
		return nil, err
	}
	return &pb.DecideAuthorizationResponse{RedirectUrl: to}, nil
}

func (h Handler) ListConnections(ctx context.Context, _ *pb.ListConnectionsRequest) (*pb.ListConnectionsResponse, error) {
	rows, err := h.Service.Connections(ctx, rpcx.Actor(ctx))
	if err != nil {
		return nil, err
	}
	out := &pb.ListConnectionsResponse{Connections: make([]*pb.Connection, len(rows))}
	for i, r := range rows {
		out.Connections[i] = toProto(r.ConnectionData, r.ClientName)
	}
	return out, nil
}

func (h Handler) UpdateConnection(ctx context.Context, r *pb.UpdateConnectionRequest) (*pb.UpdateConnectionResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	mailboxes, err := ids(r.MailboxIds)
	if err != nil {
		return nil, err
	}
	c, err := h.Service.ChangeConnection(ctx, rpcx.Actor(ctx), id, r.Version, r.Name, mailboxes)
	if err != nil {
		return nil, err
	}
	return &pb.UpdateConnectionResponse{Connection: toProto(c.Data(), "")}, nil
}

func (h Handler) RevokeConnection(ctx context.Context, r *pb.RevokeConnectionRequest) (*pb.RevokeConnectionResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	c, err := h.Service.RevokeConnection(ctx, rpcx.Actor(ctx), id, r.Version)
	if err != nil {
		return nil, err
	}
	return &pb.RevokeConnectionResponse{Connection: toProto(c.Data(), "")}, nil
}
