package netguard

import (
	"context"
	"net"
	"strconv"
	"testing"

	"mailgate/internal/kernel"
)

func TestGuard(t *testing.T) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			c.Close()
		}
	}()
	port, _ := strconv.Atoi(l.Addr().(*net.TCPAddr).AddrPort().String()[len("127.0.0.1:"):])
	ctx := context.Background()

	strict := Guard{Ports: []int{port}}
	if _, err := strict.Dial(ctx, "127.0.0.1", port); !kernel.Is(err, kernel.Invalid) {
		t.Errorf("loopback must be refused: %v", err)
	}
	if _, err := strict.Dial(ctx, "127.0.0.1", port+1); !kernel.Is(err, kernel.Invalid) {
		t.Errorf("a port not on the list must be refused: %v", err)
	}
	open := Guard{Ports: []int{port}, AllowPrivate: true}
	c, err := open.Dial(ctx, "127.0.0.1", port)
	if err != nil {
		t.Fatalf("allowed: %v", err)
	}
	c.Close()
}
