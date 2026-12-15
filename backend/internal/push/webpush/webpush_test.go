package webpush

import (
	"context"
	"crypto/ecdh"
	"crypto/rand"
	"encoding/base64"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"mailgate/internal/push"
)

func TestSend(t *testing.T) {
	var got http.Header
	status := http.StatusCreated
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got = r.Header.Clone()
		w.WriteHeader(status)
	}))
	defer srv.Close()
	keys, err := Generate()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := FromKeys([]byte(strings.Join(strings.Fields(keys), ",")), "x", nil); err != nil {
		t.Errorf("comma separated: %v", err)
	}
	s, err := FromKeys([]byte(keys), "https://mail.example.test", srv.Client().Transport)
	if err != nil {
		t.Fatal(err)
	}
	priv, _ := ecdh.P256().GenerateKey(rand.Reader)
	auth := make([]byte, 16)
	_, _ = rand.Read(auth)
	sub := push.Subscription{
		Endpoint: srv.URL + "/push", P256dh: base64.RawURLEncoding.EncodeToString(priv.PublicKey().Bytes()),
		Auth: base64.RawURLEncoding.EncodeToString(auth),
	}
	gone, err := s.Send(context.Background(), sub, push.Message{Title: "t", Tag: "0193-abc"})
	if err != nil || gone {
		t.Fatalf("send: %v %v", gone, err)
	}
	if got.Get("Content-Encoding") != "aes128gcm" || !strings.HasPrefix(got.Get("Authorization"), "vapid t=") || got.Get("Topic") != "0193-abc" {
		t.Errorf("headers: %v", got)
	}
	status = http.StatusGone
	if gone, err := s.Send(context.Background(), sub, push.Message{}); !gone || err != nil {
		t.Errorf("410 means gone: %v %v", gone, err)
	}
}
