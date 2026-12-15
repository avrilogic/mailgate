package server_test

import (
	"context"
	"testing"
	"time"

	"connectrpc.com/connect/v2"
	"connectrpc.com/connect/v2/connecthttp"

	pb "mailgate/gen/mailgate/v1"
	"mailgate/gen/mailgate/v1/mailgatev1connect"
)

func TestLiveChanges(t *testing.T) {
	w := start(t)
	jean := w.person("jean@example.test")
	box := jean.mailbox("Work")
	s, _ := jean.agent(box)

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	ctx, info := connect.NewClientContext(ctx)
	client := mailgatev1connect.NewLiveServiceClient(connect.NewClient(connecthttp.NewTransport(jean.c, w.base)))
	stream, err := client.Watch(ctx, &pb.WatchRequest{})
	if err != nil {
		t.Fatal(err)
	}
	got := make(chan *pb.WatchResponse, 16)
	var streamErr error
	go func() {
		for {
			m, err := stream.Receive()
			if err != nil {
				streamErr = err
				close(got)
				return
			}
			got <- m
		}
	}()
	time.Sleep(200 * time.Millisecond) // the server registers the watcher

	d, msg := draftOf(t, s, "create_draft", map[string]any{"mailbox_id": box, "to": []string{"a@friends.test"}, "text": "x"})
	if msg != "" {
		t.Fatal(msg)
	}
	seen := map[pb.Topic]string{}
	deadline := time.After(5 * time.Second)
	for seen[pb.Topic_TOPIC_DRAFT] == "" || seen[pb.Topic_TOPIC_AUDIT] == "" {
		select {
		case m, ok := <-got:
			if !ok {
				t.Fatalf("stream ended: %v", streamErr)
			}
			seen[m.Topic] = m.Id + "."
		case <-deadline:
			t.Fatalf("changes seen: %v", seen)
		}
	}
	if seen[pb.Topic_TOPIC_DRAFT] != d.ID+"." {
		t.Errorf("draft change for %q, want %q", seen[pb.Topic_TOPIC_DRAFT], d.ID)
	}
	if info.ResponseHeader().Get("X-Accel-Buffering") != "no" {
		t.Error("the stream must turn proxy buffering off")
	}
}
