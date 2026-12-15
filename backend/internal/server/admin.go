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
)

// admin serves AdminService. It only reports the configuration, so it lives
// with the wiring, which is the one place that knows it.
type admin struct {
	cfg      config.Config
	accounts *account.Service
	pages    *pages.Service
	push     bool
}

func (a admin) GetPlatform(ctx context.Context, _ *pb.GetPlatformRequest) (*pb.GetPlatformResponse, error) {
	actor := rpcx.Actor(ctx)
	if !actor.Admin || actor.Agent() {
		return nil, kernel.Fail(kernel.Forbidden, "only an admin can see this")
	}
	list, err := a.accounts.List(ctx, actor)
	if err != nil {
		return nil, err
	}
	out := &pb.GetPlatformResponse{
		PublicUrl: a.cfg.PublicURL, Version: Version, OpenSignUp: a.cfg.OpenSignUp, GoogleSignIn: a.cfg.GoogleClientID != "",
		Push: a.push, PostgateUrl: a.cfg.PostgateURL, UpstreamReports: a.cfg.UpstreamReports,
		UpstreamReporters: a.cfg.UpstreamReporters, MailPrivateNetworks: a.cfg.MailAllowPrivate, Accounts: int32(len(list)),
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
