// Package rpc serves LiveService.
package rpc

import (
	"context"
	"time"

	"connectrpc.com/connect/v2"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/gen/mailgate/v1/mailgatev1connect"
	"mailgate/internal/live"
	"mailgate/internal/platform/rpcx"
)

// Heartbeat keeps proxies from closing a quiet stream.
const Heartbeat = 25 * time.Second

// Handler implements mailgatev1connect.LiveServiceHandler.
type Handler struct{ Hub *live.Hub }

var topics = map[live.Topic]pb.Topic{
	live.Draft: pb.Topic_TOPIC_DRAFT, live.Mailbox: pb.Topic_TOPIC_MAILBOX,
	live.Connection: pb.Topic_TOPIC_CONNECTION, live.Audit: pb.Topic_TOPIC_AUDIT, live.Report: pb.Topic_TOPIC_REPORT,
}

func (h Handler) Watch(ctx context.Context, _ *pb.WatchRequest, s mailgatev1connect.LiveServiceWatchServerStream) error {
	changes, stop := h.Hub.Watch(rpcx.Actor(ctx).ID)
	defer stop()
	// nginx (edgegate) holds small messages back from HTTP/1.1 clients
	// behind TLS; this turns its buffering off for the stream (as postgate).
	if info, ok := connect.CallInfoForServerContext(ctx); ok {
		info.ResponseHeader().Set("X-Accel-Buffering", "no")
	}
	if err := s.SendHeaders(); err != nil {
		return err
	}
	tick := time.NewTicker(Heartbeat)
	defer tick.Stop()
	for {
		select {
		case <-ctx.Done():
			return nil
		case c := <-changes:
			if err := s.Send(&pb.WatchResponse{Topic: topics[c.Topic], Id: c.ID}); err != nil {
				return err
			}
		case <-tick.C:
			if err := s.Send(&pb.WatchResponse{}); err != nil {
				return err
			}
		}
	}
}
