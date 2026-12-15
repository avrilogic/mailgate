// Package rpc serves PageService.
package rpc

import (
	"context"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/internal/pages"
)

// Handler implements mailgatev1connect.PageServiceHandler.
type Handler struct{ Service *pages.Service }

func (h Handler) ListPages(ctx context.Context, _ *pb.ListPagesRequest) (*pb.ListPagesResponse, error) {
	list, err := h.Service.List(ctx)
	if err != nil {
		return nil, err
	}
	out := &pb.ListPagesResponse{}
	for _, p := range list {
		out.Pages = append(out.Pages, &pb.PageLink{Slug: p.Slug, Title: p.Title})
	}
	return out, nil
}

func (h Handler) GetPage(ctx context.Context, r *pb.GetPageRequest) (*pb.GetPageResponse, error) {
	p, err := h.Service.Get(ctx, r.Slug)
	if err != nil {
		return nil, err
	}
	return &pb.GetPageResponse{Title: p.Title, Html: p.HTML}, nil
}
