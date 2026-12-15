// Package rpc serves ReportService.
package rpc

import (
	"context"
	"slices"

	"connectrpc.com/connect/v2"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/internal/platform/rpcx"
	"mailgate/internal/report"
)

// Handler implements mailgatev1connect.ReportServiceHandler.
type Handler struct{ Service *report.Service }

var kinds = map[pb.ReportKind]report.Kind{
	pb.ReportKind_REPORT_KIND_BUG: report.Bug, pb.ReportKind_REPORT_KIND_IDEA: report.Idea, pb.ReportKind_REPORT_KIND_QUESTION: report.Question,
}

var targets = map[report.Target]pb.ReportTarget{report.Operator: pb.ReportTarget_REPORT_TARGET_OPERATOR, report.Author: pb.ReportTarget_REPORT_TARGET_AUTHOR}

func (h Handler) GetReportOptions(ctx context.Context, _ *pb.GetReportOptionsRequest) (*pb.GetReportOptionsResponse, error) {
	out := &pb.GetReportOptionsResponse{}
	ts := h.Service.Targets(rpcx.Actor(ctx))
	for _, t := range ts {
		out.Targets = append(out.Targets, targets[t])
	}
	out.Enabled = len(ts) > 0
	if slices.Contains(ts, report.Author) {
		for k, v := range h.Service.UpstreamSettings.Info {
			if v != "" {
				out.AuthorInfo = append(out.AuthorInfo, string(k))
			}
		}
		slices.Sort(out.AuthorInfo)
	}
	return out, nil
}

func (h Handler) SubmitReport(ctx context.Context, r *pb.SubmitReportRequest) (*pb.SubmitReportResponse, error) {
	var browser string
	if info, ok := connect.CallInfoForServerContext(ctx); ok {
		browser = info.RequestHeader().Get("User-Agent")
	}
	to := report.Operator
	if r.Target == pb.ReportTarget_REPORT_TARGET_AUTHOR {
		to = report.Author
	}
	n, err := h.Service.Submit(ctx, rpcx.Actor(ctx), to, report.Report{
		Kind: kinds[r.Kind], Title: r.Title, Text: r.Text, Page: r.Page, Contact: r.Contact,
	}, browser)
	if err != nil {
		return nil, err
	}
	return &pb.SubmitReportResponse{Number: int32(n)}, nil
}

func (h Handler) ListMyReports(ctx context.Context, _ *pb.ListMyReportsRequest) (*pb.ListMyReportsResponse, error) {
	list, err := h.Service.Mine(ctx, rpcx.Actor(ctx))
	if err != nil {
		return nil, err
	}
	out := &pb.ListMyReportsResponse{}
	for _, r := range list {
		p := &pb.SentReport{
			Id: r.ID.String(), Target: targets[r.Target], Number: int32(r.Number), Title: r.Title,
			Status: string(r.Status), IssueUrl: r.IssueURL, CreatedAt: rpcx.Time(r.CreatedAt), UpdatedAt: rpcx.Time(r.UpdatedAt),
		}
		for _, x := range r.Replies {
			p.Replies = append(p.Replies, &pb.ReportReply{Text: x.Text, Author: x.Author, At: rpcx.Time(x.At)})
		}
		out.Reports = append(out.Reports, p)
	}
	return out, nil
}
