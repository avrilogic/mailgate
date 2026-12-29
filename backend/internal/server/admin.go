package server

import (
	"context"
	"strings"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/internal/account"
	"mailgate/internal/kernel"
	"mailgate/internal/pages"
	"mailgate/internal/platform/config"
	"mailgate/internal/platform/rpcx"
	"mailgate/internal/settings"
)

// admin serves AdminService. It mostly reports the configuration, so it
// lives with the wiring, which is the one place that knows it.
type admin struct {
	cfg      config.Config
	accounts *account.Service
	pages    *pages.Service
	push     bool
	settings *settings.Service
}

func toSettings(v settings.Values) *pb.Settings {
	out := &pb.Settings{}
	if v.MaxAttachmentMB != 0 {
		out.MaxAttachmentMb = new(int32(v.MaxAttachmentMB))
	}
	return out
}

func (a admin) UpdateSettings(ctx context.Context, r *pb.UpdateSettingsRequest) (*pb.UpdateSettingsResponse, error) {
	if r.Settings != nil && r.Settings.MaxAttachmentMb != nil && *r.Settings.MaxAttachmentMb == 0 {
		return nil, kernel.Fail(kernel.Invalid, "0 MB is no limit for attachments; leave the field empty for the default")
	}
	s, err := a.settings.Change(ctx, rpcx.Actor(ctx), r.Version, settings.Values{MaxAttachmentMB: int(r.Settings.GetMaxAttachmentMb())})
	if err != nil {
		return nil, err
	}
	return &pb.UpdateSettingsResponse{Settings: toSettings(s.Data().Chosen), Version: s.Data().Version}, nil
}

func (a admin) GetPlatform(ctx context.Context, _ *pb.GetPlatformRequest) (*pb.GetPlatformResponse, error) {
	actor := rpcx.Actor(ctx)
	if err := settings.MayManage(actor); err != nil {
		return nil, err
	}
	set, err := a.settings.Get(ctx)
	if err != nil {
		return nil, err
	}
	list, err := a.accounts.List(ctx, actor)
	if err != nil {
		return nil, err
	}
	out := &pb.GetPlatformResponse{
		PublicUrl: a.cfg.PublicURL, Version: Version, OpenSignUp: a.cfg.OpenSignUp, GoogleSignIn: a.cfg.GoogleClientID != "",
		Push: a.push, PostgateUrl: a.cfg.PostgateURL, UpstreamReports: a.cfg.UpstreamReports,
		UpstreamReporters: a.cfg.UpstreamReporters, MailPrivateNetworks: a.cfg.MailAllowPrivate, Accounts: int32(len(list)),
		Settings: toSettings(set.Data().Chosen), SettingsVersion: set.Data().Version, DefaultSettings: toSettings(set.Defaults()),
	}
	for _, i := range strings.Split(a.cfg.UpstreamInfo, ",") {
		if i = strings.TrimSpace(i); i != "" {
			out.UpstreamInfo = append(out.UpstreamInfo, i)
		}
	}
	for _, p := range a.cfg.MailPorts {
		out.MailPorts = append(out.MailPorts, int32(p))
	}
	ps, _ := a.pages.List(ctx)
	for _, p := range ps {
		out.Pages = append(out.Pages, p.Title)
	}
	return out, nil
}
