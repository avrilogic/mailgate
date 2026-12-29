// Package mailtest starts a real IMAP server and a real SMTP server on
// localhost for tests, both with TLS from a certificate made for the test.
package mailtest

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"io"
	"math/big"
	"net"
	"strconv"
	"sync"
	"testing"
	"time"

	"github.com/emersion/go-imap/v2"
	"github.com/emersion/go-imap/v2/imapserver"
	"github.com/emersion/go-imap/v2/imapserver/imapmemserver"
	"github.com/emersion/go-sasl"
	"github.com/emersion/go-smtp"
)

// User and Password are the login of the test mailbox.
const (
	User     = "jean@example.test"
	Password = "app-password"
)

// Servers are the running servers.
type Servers struct {
	// Client is the TLS configuration that trusts the test certificate.
	Client   *tls.Config
	IMAPPort int // implicit TLS
	SMTPPort int // STARTTLS
	Mailbox  *imapmemserver.User
	// StuckPort takes connections and never says a word; Stuck hears of
	// each one.
	StuckPort int
	Stuck     chan struct{}

	mu   sync.Mutex
	sent []Sent
}

// Sent is a message the SMTP server received.
type Sent struct {
	From string
	To   []string
	Data []byte
}

// Start runs both servers until the test ends. The mailbox has INBOX, Drafts,
// Sent, Trash and Archive.
func Start(t testing.TB) *Servers { return StartWithLimit(t, 0) }

// StartWithLimit is Start with an SMTP server that takes messages of at most
// so many bytes and says so; 0 for no limit.
func StartWithLimit(t testing.TB, maxMessage int64) *Servers {
	t.Helper()
	cert, pool := certificate(t)
	server := &tls.Config{Certificates: []tls.Certificate{cert}}
	s := &Servers{Client: &tls.Config{RootCAs: pool}}

	mem := imapmemserver.New()
	s.Mailbox = imapmemserver.NewUser(User, Password)
	for _, name := range []string{"INBOX", "Drafts", "Sent", "Trash", "Archive"} {
		if err := s.Mailbox.Create(name, nil); err != nil {
			t.Fatal(err)
		}
	}
	mem.AddUser(s.Mailbox)
	is := imapserver.New(&imapserver.Options{
		NewSession: func(*imapserver.Conn) (imapserver.Session, *imapserver.GreetingData, error) {
			return mem.NewSession(), nil, nil
		},
		Caps:         imap.CapSet{imap.CapIMAP4rev1: {}, imap.CapIMAP4rev2: {}},
		InsecureAuth: true,
		Logger:       quiet{},
	})
	il, err := tls.Listen("tcp", "127.0.0.1:0", server)
	if err != nil {
		t.Fatal(err)
	}
	go func() { _ = is.Serve(il) }()
	s.IMAPPort = port(il)

	ss := smtp.NewServer(smtp.BackendFunc(func(*smtp.Conn) (smtp.Session, error) { return &session{s: s}, nil }))
	ss.Domain = "localhost"
	ss.TLSConfig = server
	ss.ErrorLog = quiet{}
	ss.MaxMessageBytes = maxMessage
	sl, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	go func() { _ = ss.Serve(sl) }()
	s.SMTPPort = port(sl)

	stuck, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	s.StuckPort, s.Stuck = port(stuck), make(chan struct{}, 8)
	go func() {
		for {
			c, err := stuck.Accept()
			if err != nil {
				return
			}
			defer c.Close()
			s.Stuck <- struct{}{}
		}
	}()

	t.Cleanup(func() {
		_ = is.Close()
		_ = ss.Close()
		_ = stuck.Close()
	})
	return s
}

func port(l net.Listener) int {
	_, p, _ := net.SplitHostPort(l.Addr().String())
	n, _ := strconv.Atoi(p)
	return n
}

// Ports are all ports, for netguard.
func (s *Servers) Ports() []int { return []int{s.IMAPPort, s.SMTPPort, s.StuckPort} }

// Add puts a message into a folder and returns its UID.
func (s *Servers) Add(t testing.TB, folder string, raw string, flags ...imap.Flag) uint32 {
	t.Helper()
	data, err := s.Mailbox.Append(folder, literal{bytes.NewReader([]byte(raw)), int64(len(raw))}, &imap.AppendOptions{Flags: flags, Time: time.Now()})
	if err != nil {
		t.Fatal(err)
	}
	return uint32(data.UID)
}

// Sent returns what the SMTP server received so far.
func (s *Servers) Sent() []Sent {
	s.mu.Lock()
	defer s.mu.Unlock()
	return append([]Sent(nil), s.sent...)
}

type literal struct {
	*bytes.Reader
	n int64
}

func (l literal) Size() int64 { return l.n }

type session struct {
	s     *Servers
	authd bool
	msg   Sent
}

func (x *session) AuthMechanisms() []string { return []string{sasl.Plain} }

func (x *session) Auth(string) (sasl.Server, error) {
	return sasl.NewPlainServer(func(_, user, pass string) error {
		if user != User || pass != Password {
			return &smtp.SMTPError{Code: 535, EnhancedCode: smtp.EnhancedCode{5, 7, 8}, Message: "Authentication failed"}
		}
		x.authd = true
		return nil
	}), nil
}

func (x *session) Mail(from string, _ *smtp.MailOptions) error {
	if !x.authd {
		return smtp.ErrAuthRequired
	}
	x.msg = Sent{From: from}
	return nil
}

func (x *session) Rcpt(to string, _ *smtp.RcptOptions) error {
	if to == "refuse@example.test" {
		return &smtp.SMTPError{Code: 550, EnhancedCode: smtp.EnhancedCode{5, 1, 1}, Message: "No such user"}
	}
	x.msg.To = append(x.msg.To, to)
	return nil
}

func (x *session) Data(r io.Reader) error {
	b, err := io.ReadAll(r)
	if err != nil {
		return err
	}
	x.msg.Data = b
	x.s.mu.Lock()
	x.s.sent = append(x.s.sent, x.msg)
	x.s.mu.Unlock()
	return nil
}

func (x *session) Reset()        { x.msg = Sent{} }
func (x *session) Logout() error { return nil }

func certificate(t testing.TB) (tls.Certificate, *x509.CertPool) {
	t.Helper()
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	tpl := &x509.Certificate{
		SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "localhost"},
		NotBefore: time.Now().Add(-time.Hour), NotAfter: time.Now().Add(time.Hour),
		DNSNames: []string{"localhost"}, IPAddresses: []net.IP{net.ParseIP("127.0.0.1")},
		KeyUsage: x509.KeyUsageDigitalSignature | x509.KeyUsageCertSign, IsCA: true, BasicConstraintsValid: true,
		ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
	}
	der, err := x509.CreateCertificate(rand.Reader, tpl, tpl, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	c, err := x509.ParseCertificate(der)
	if err != nil {
		t.Fatal(err)
	}
	pool := x509.NewCertPool()
	pool.AddCert(c)
	return tls.Certificate{Certificate: [][]byte{der}, PrivateKey: key, Leaf: c}, pool
}

type quiet struct{}

func (quiet) Printf(string, ...any) {}
func (quiet) Println(...any)        {}
