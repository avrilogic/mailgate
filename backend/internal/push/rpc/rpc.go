// Package rpc serves PushService.
package rpc

import (
	"context"

	"connectrpc.com/connect/v2"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/internal/kernel"
	"mailgate/internal/platform/rpcx"
	"mailgate/internal/push"
)

// Handler implements mailgatev1connect.PushServiceHandler.
type Handler struct{ Service *push.Service }

func (h Handler) GetPushKey(context.Context, *pb.GetPushKeyRequest) (*pb.GetPushKeyResponse, error) {
	return &pb.GetPushKeyResponse{Key: h.Service.Key()}, nil
}

func agent(ctx context.Context) string {
	if info, ok := connect.CallInfoForServerContext(ctx); ok {
		return info.RequestHeader().Get("User-Agent")
	}
	return ""
}

func (h Handler) Subscribe(ctx context.Context, r *pb.SubscribeRequest) (*pb.SubscribeResponse, error) {
	return &pb.SubscribeResponse{}, h.Service.Subscribe(ctx, rpcx.Actor(ctx), r.Endpoint, r.P256Dh, r.Auth, agent(ctx))
}

func (h Handler) Unsubscribe(ctx context.Context, r *pb.UnsubscribeRequest) (*pb.UnsubscribeResponse, error) {
	return &pb.UnsubscribeResponse{}, h.Service.Unsubscribe(ctx, rpcx.Actor(ctx), r.Endpoint)
}

func (h Handler) SendTestPush(ctx context.Context, _ *pb.SendTestPushRequest) (*pb.SendTestPushResponse, error) {
	if !h.Service.Enabled() {
		return nil, kernel.Fail(kernel.Precondition, "push is not set up on this server")
	}
	n := h.Service.Notify(ctx, rpcx.Actor(ctx).ID, push.Message{Title: "mailgate", Body: "Notifications work on this device.", URL: "/drafts", Tag: "test"})
	return &pb.SendTestPushResponse{Devices: int32(n)}, nil
}
