// Package netguard dials mail servers that users typed in. It allows only the
// operator's ports and, unless the operator allows it, no address in a
// private, loopback or link-local network: a user must not reach the
// operator's own network through mailgate.
package netguard

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/netip"
	"slices"
	"strconv"
	"syscall"
	"time"

	"mailgate/internal/kernel"
)

// Guard dials with the rules of the operator.
type Guard struct {
	Ports        []int
	AllowPrivate bool
	Timeout      time.Duration
}

// CheckPort refuses a port the operator did not allow.
func (g Guard) CheckPort(port int) error {
	if !slices.Contains(g.Ports, port) {
		return kernel.Fail(kernel.Invalid, "port %d is not allowed for mail servers here; allowed are %v", port, g.Ports)
	}
	return nil
}

// Dial connects to host:port. The address check runs on the resolved IP right
// before connecting, so a DNS name cannot point somewhere else in between.
func (g Guard) Dial(ctx context.Context, host string, port int) (net.Conn, error) {
	if err := g.CheckPort(port); err != nil {
		return nil, err
	}
	timeout := g.Timeout
	if timeout == 0 {
		timeout = 15 * time.Second
	}
	d := net.Dialer{Timeout: timeout, Control: g.control}
	conn, err := d.DialContext(ctx, "tcp", net.JoinHostPort(host, strconv.Itoa(port)))
	if err != nil {
		var ke *kernel.Error
		if errors.As(err, &ke) {
			return nil, ke
		}
		return nil, kernel.Fail(kernel.Precondition, "could not reach %s:%d: %v", host, port, short(err))
	}
	return conn, nil
}

func (g Guard) control(_, address string, _ syscall.RawConn) error {
	if g.AllowPrivate {
		return nil
	}
	ap, err := netip.ParseAddrPort(address)
	if err != nil {
		return err
	}
	ip := ap.Addr().Unmap()
	if ip.IsPrivate() || ip.IsLoopback() || ip.IsLinkLocalUnicast() || ip.IsUnspecified() || ip.IsMulticast() || cgnat.Contains(ip) {
		return kernel.Fail(kernel.Invalid, "the mail server resolves to %s, a private address; mailgate does not connect there", ip)
	}
	return nil
}

var cgnat = netip.MustParsePrefix("100.64.0.0/10")

// short leaves out the dialer's own words around the cause.
func short(err error) string {
	if op, ok := err.(*net.OpError); ok && op.Err != nil {
		return op.Err.Error()
	}
	return fmt.Sprint(err)
}

// Transport is an HTTP transport for addresses users influence (autoconfig
// lookups): it refuses private addresses like Dial, on any port.
func (g Guard) Transport() *http.Transport {
	t := http.DefaultTransport.(*http.Transport).Clone()
	d := &net.Dialer{Timeout: 5 * time.Second, Control: g.control}
	t.DialContext = d.DialContext
	t.Proxy = nil
	return t
}
