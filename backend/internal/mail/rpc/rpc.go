// Package rpc serves MailboxService. It translates between protobuf and the
// core and decides nothing.
package rpc

import (
	"context"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/internal/kernel"
	"mailgate/internal/mail"
	"mailgate/internal/platform/rpcx"
)

// Handler implements mailgatev1connect.MailboxServiceHandler.
type Handler struct{ Service *mail.Service }

var securities = map[mail.Security]pb.Security{mail.TLS: pb.Security_SECURITY_TLS, mail.StartTLS: pb.Security_SECURITY_STARTTLS}

var levels = map[mail.Level]pb.SendLevel{
	mail.LevelRead: pb.SendLevel_SEND_LEVEL_READ, mail.LevelDrafts: pb.SendLevel_SEND_LEVEL_DRAFTS,
	mail.LevelApprove: pb.SendLevel_SEND_LEVEL_APPROVE, mail.LevelAllowlist: pb.SendLevel_SEND_LEVEL_ALLOWLIST,
	mail.LevelDirect: pb.SendLevel_SEND_LEVEL_DIRECT,
}

var copies = map[mail.SentCopy]pb.SentCopy{mail.SentAppend: pb.SentCopy_SENT_COPY_APPEND, mail.SentServer: pb.SentCopy_SENT_COPY_SERVER}

// back finds the core value of an enum; unspecified is the zero value,
// which the core fills with its default or refuses.
func back[K comparable, V comparable](m map[K]V, v V) K {
	for k, p := range m {
		if p == v {
			return k
		}
	}
	var zero K
	return zero
}

func server(s *pb.Server) mail.Server {
	if s == nil {
		return mail.Server{}
	}
	return mail.Server{Host: s.Host, Port: int(s.Port), Security: back(securities, s.Security)}
}

func toServer(s mail.Server) *pb.Server {
	return &pb.Server{Host: s.Host, Port: int32(s.Port), Security: securities[s.Security]}
}

func settings(s *pb.MailboxSettings) (mail.Settings, error) {
	if s == nil {
		return mail.Settings{}, kernel.Fail(kernel.Invalid, "settings are missing")
	}
	return mail.Settings{
		Name: s.Name, Address: s.Address, Username: s.Username,
		IMAP: server(s.Imap), SMTP: server(s.Smtp),
		Level: back(levels, s.SendLevel), Allowlist: s.Allowlist, SentCopy: back(copies, s.SentCopy),
		DraftsFolder: s.DraftsFolder, SentFolder: s.SentFolder, DailyLimit: int(s.DailyLimit),
	}, nil
}

func toProto(m *mail.Mailbox) *pb.Mailbox {
	d := m.Data()
	return &pb.Mailbox{
		Id: d.ID.String(), Version: d.Version,
		Settings: &pb.MailboxSettings{
			Name: d.Name, Address: d.Address, Username: d.Username,
			Imap: toServer(d.IMAP), Smtp: toServer(d.SMTP),
			SendLevel: levels[d.Level], Allowlist: d.Allowlist, SentCopy: copies[d.SentCopy],
			DraftsFolder: d.DraftsFolder, SentFolder: d.SentFolder, DailyLimit: int32(d.DailyLimit),
		},
		CheckedAt: rpcx.Time(d.CheckedAt), CheckError: d.CheckError,
		CreatedAt: rpcx.Time(d.CreatedAt), UpdatedAt: rpcx.Time(d.UpdatedAt),
	}
}

func (h Handler) SuggestSettings(ctx context.Context, r *pb.SuggestSettingsRequest) (*pb.SuggestSettingsResponse, error) {
	s, err := h.Service.Suggest(ctx, r.Address)
	if err != nil {
		return nil, err
	}
	out := &pb.SuggestSettingsResponse{Found: s.Found, Source: s.Source, Provider: s.Provider, Username: s.Username}
	if s.Found {
		out.Imap, out.Smtp = toServer(s.IMAP), toServer(s.SMTP)
	}
	return out, nil
}

func (h Handler) TestMailbox(ctx context.Context, r *pb.TestMailboxRequest) (*pb.TestMailboxResponse, error) {
	st, err := settings(r.Settings)
	if err != nil {
		return nil, err
	}
	f, err := h.Service.Test(ctx, rpcx.Actor(ctx), st, r.Password)
	if err != nil {
		return nil, err
	}
	return &pb.TestMailboxResponse{DraftsFolder: f.Drafts, SentFolder: f.Sent}, nil
}

func (h Handler) CreateMailbox(ctx context.Context, r *pb.CreateMailboxRequest) (*pb.CreateMailboxResponse, error) {
	st, err := settings(r.Settings)
	if err != nil {
		return nil, err
	}
	m, err := h.Service.Create(ctx, rpcx.Actor(ctx), st, r.Password)
	if err != nil {
		return nil, err
	}
	return &pb.CreateMailboxResponse{Mailbox: toProto(m)}, nil
}

func (h Handler) GetMailbox(ctx context.Context, r *pb.GetMailboxRequest) (*pb.GetMailboxResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	m, err := h.Service.Get(ctx, rpcx.Actor(ctx), id)
	if err != nil {
		return nil, err
	}
	return &pb.GetMailboxResponse{Mailbox: toProto(m)}, nil
}

func (h Handler) ListMailboxes(ctx context.Context, _ *pb.ListMailboxesRequest) (*pb.ListMailboxesResponse, error) {
	list, err := h.Service.List(ctx, rpcx.Actor(ctx))
	if err != nil {
		return nil, err
	}
	out := &pb.ListMailboxesResponse{Mailboxes: make([]*pb.Mailbox, len(list))}
	for i, m := range list {
		out.Mailboxes[i] = toProto(m)
	}
	return out, nil
}

func (h Handler) UpdateMailbox(ctx context.Context, r *pb.UpdateMailboxRequest) (*pb.UpdateMailboxResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	st, err := settings(r.Settings)
	if err != nil {
		return nil, err
	}
	m, err := h.Service.Update(ctx, rpcx.Actor(ctx), id, r.Version, st, r.Password)
	if err != nil {
		return nil, err
	}
	return &pb.UpdateMailboxResponse{Mailbox: toProto(m)}, nil
}

func (h Handler) DeleteMailbox(ctx context.Context, r *pb.DeleteMailboxRequest) (*pb.DeleteMailboxResponse, error) {
	id, err := rpcx.ID(r.Id)
	if err != nil {
		return nil, err
	}
	return &pb.DeleteMailboxResponse{}, h.Service.Delete(ctx, rpcx.Actor(ctx), id, r.Version)
}
