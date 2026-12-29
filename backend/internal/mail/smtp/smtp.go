// Package smtp logs in to and sends through the SMTP server of a mailbox.
package smtp

import (
	"bytes"
	"context"
	"crypto/tls"
	"errors"
	"time"

	"github.com/emersion/go-sasl"
	gosmtp "github.com/emersion/go-smtp"

	"mailgate/internal/kernel"
	"mailgate/internal/mail"
	"mailgate/internal/platform/netguard"
)

const (
	callTimeout = 60 * time.Second
	// slowest is the least a server should take per second. With it the
	// largest message (config: 100 MB of files) is through before the draft
	// counts as stalled (mail.StallAfter).
	slowest = 640 << 10
)

// Client implements mail.SMTP.
type Client struct {
	Guard netguard.Guard
	// TLS is the base TLS configuration; nil for the system's roots.
	TLS *tls.Config
	// Hello is the name mailgate gives in EHLO.
	Hello string
}

var _ mail.SMTP = Client{}

// open connects and logs in; size is how much is to be sent.
func (cl Client) open(ctx context.Context, l mail.Login, size int) (*gosmtp.Client, func(), error) {
	conn, err := cl.Guard.Dial(ctx, l.SMTP.Host, l.SMTP.Port)
	if err != nil {
		return nil, nil, err
	}
	_ = conn.SetDeadline(time.Now().Add(callTimeout + time.Duration(size/slowest)*time.Second))
	stop := context.AfterFunc(ctx, func() { _ = conn.Close() })
	cfg := &tls.Config{MinVersion: tls.VersionTLS12}
	if cl.TLS != nil {
		cfg = cl.TLS.Clone()
	}
	cfg.ServerName = l.SMTP.Host
	var c *gosmtp.Client
	if l.SMTP.Security == mail.TLS {
		tc := tls.Client(conn, cfg)
		if err := tc.HandshakeContext(ctx); err != nil {
			conn.Close()
			stop()
			return nil, nil, kernel.Fail(kernel.Precondition, "TLS with the SMTP server %s:%d failed: %v; check port and security", l.SMTP.Host, l.SMTP.Port, err)
		}
		c = gosmtp.NewClient(tc)
	} else {
		c, err = gosmtp.NewClientStartTLS(conn, cfg)
		if err != nil {
			conn.Close()
			stop()
			return nil, nil, kernel.Fail(kernel.Precondition, "STARTTLS with the SMTP server %s:%d failed: %v; check port and security", l.SMTP.Host, l.SMTP.Port, text(err))
		}
	}
	done := func() { _ = c.Close(); stop() }
	hello := cl.Hello
	if hello == "" {
		hello = "mailgate"
	}
	if err := c.Hello(hello); err != nil {
		done()
		return nil, nil, kernel.Fail(kernel.Precondition, "the SMTP server %s refused the greeting: %s", l.SMTP.Host, text(err))
	}
	if err := c.Auth(sasl.NewPlainClient("", l.Username, l.Password)); err != nil {
		done()
		return nil, nil, kernel.Fail(kernel.Precondition, "the SMTP server refused the login for %s (%s); check the user name and the app password", l.Username, text(err))
	}
	return c, done, nil
}

// text is the server's own words, never more.
func text(err error) string {
	var se *gosmtp.SMTPError
	if errors.As(err, &se) {
		return se.Message
	}
	return "connection failed"
}

// Check logs in without sending.
func (cl Client) Check(ctx context.Context, l mail.Login) error {
	_, err := cl.MaxMessage(ctx, l)
	return err
}

// MaxMessage logs in and returns the limit the server announces (SIZE, RFC
// 1870); 0 if it names none.
func (cl Client) MaxMessage(ctx context.Context, l mail.Login) (int64, error) {
	c, done, err := cl.open(ctx, l, 0)
	if err != nil {
		return 0, err
	}
	defer done()
	most, _ := c.MaxMessageSize()
	_ = c.Quit()
	return int64(most), nil
}

// Send hands one message to the server, unless it is larger than the server
// takes. A refusal of the server is a kernel.Precondition with its words;
// anything else is unknown: the message may or may not have left.
func (cl Client) Send(ctx context.Context, l mail.Login, from string, to []string, msg []byte) error {
	c, done, err := cl.open(ctx, l, len(msg))
	if err != nil {
		return err
	}
	defer done()
	most, _ := c.MaxMessageSize()
	if err := mail.FitsServer(len(msg), int64(most)); err != nil {
		_ = c.Quit()
		return err
	}
	if err := c.SendMail(from, to, bytes.NewReader(msg)); err != nil {
		var se *gosmtp.SMTPError
		if errors.As(err, &se) {
			return kernel.Fail(kernel.Precondition, "the SMTP server refused the message: %d %s", se.Code, se.Message)
		}
		return err
	}
	_ = c.Quit()
	return nil
}
