package server

import (
	"context"
	"strings"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/internal/account"
	"mailgate/internal/kernel"
	"mailgate/internal/mail"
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
	mail     *mail.Service
}

func toSettings(v settings.Values) *pb.Settings {
	set := func(n int) *int32 {
		if n == 0 {
			return nil
		}
		return new(int32(n))
	}
	return &pb.Settings{
		MaxAttachmentMb: set(v.MaxAttachmentMB), ShareLinks: v.ShareLinks, MaxLinkGb: set(v.MaxLinkGB),
		KeepDays: set(v.KeepDays), KeepAfterDays: set(v.KeepAfterDays), SpaceGb: set(v.SpaceGB),
	}
}

// fromSettings refuses zeros: in the core they mean "not set".
func fromSettings(p *pb.Settings) (settings.Values, error) {
	if p == nil {
		p = &pb.Settings{}
	}
	v := settings.Values{ShareLinks: p.ShareLinks}
	for _, f := range []struct {
		from *int32
		to   *int
	}{
		{p.MaxAttachmentMb, &v.MaxAttachmentMB}, {p.MaxLinkGb, &v.MaxLinkGB}, {p.KeepDays, &v.KeepDays},
		{p.KeepAfterDays, &v.KeepAfterDays}, {p.SpaceGb, &v.SpaceGB},
	} {
		if f.from == nil {
			continue
		}
		if *f.from == 0 {
			return v, kernel.Fail(kernel.Invalid, "0 is no value here; leave the field empty for the default")
		}
		*f.to = int(*f.from)
	}
	return v, nil
}

func (a admin) UpdateSettings(ctx context.Context, r *pb.UpdateSettingsRequest) (*pb.UpdateSettingsResponse, error) {
	v, err := fromSettings(r.Settings)
	if err != nil {
		return nil, err
	}
	s, err := a.settings.Change(ctx, rpcx.Actor(ctx), r.Version, v)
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
	used, err := a.mail.Shared.UsedSpace(ctx, now())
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
		CanShareLinks: set.CanShare(), UsedSpace: used,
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
