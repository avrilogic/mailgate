// Command mailgate runs the service.
//
//	mailgate serve                                migrate the database and serve
//	mailgate migrate                              only migrate
//	mailgate create-admin --email E --name N      print the first password
//	mailgate healthcheck                          for the container, which has no curl
//	mailgate vapid-keys                           print a new key pair for Web Push
package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"syscall"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"

	"mailgate/internal/platform/config"
	"mailgate/internal/platform/db"
	"mailgate/internal/platform/webui"
	"mailgate/internal/push/webpush"
	"mailgate/internal/server"
)

const usage = `usage:
  mailgate serve
  mailgate migrate
  mailgate create-admin --email <e-mail> --name <name>
  mailgate healthcheck
  mailgate vapid-keys

Settings come from MAILGATE_* environment variables (docu/configuration.md).`

// version is the image tag; the Dockerfile sets it.
var version = "dev"

func main() {
	slog.SetDefault(slog.New(slog.NewTextHandler(os.Stderr, nil)))
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, "mailgate:", err)
		os.Exit(1)
	}
}

func run(ctx context.Context, args []string) error {
	var command string
	if len(args) > 0 {
		command = args[0]
	}
	switch command {
	case "serve":
		return serve(ctx)
	case "migrate":
		_, pool, err := open(ctx)
		if err == nil {
			pool.Close()
			fmt.Println("the database is up to date")
		}
		return err
	case "create-admin":
		return createAdmin(ctx, args[1:])
	case "healthcheck":
		return healthcheck(ctx)
	case "vapid-keys":
		keys, err := webpush.Generate()
		if err == nil {
			fmt.Print(keys)
		}
		return err
	}
	return errors.New(usage)
}

// open reads the settings, connects and migrates.
func open(ctx context.Context) (config.Config, *pgxpool.Pool, error) {
	cfg, err := config.FromEnv()
	if err != nil {
		return cfg, nil, err
	}
	pc, err := pgxpool.ParseConfig(cfg.DatabaseURL)
	if err != nil {
		return cfg, nil, errors.New("MAILGATE_DATABASE_URL is not a PostgreSQL address")
	}
	pool, err := db.Open(ctx, pc)
	if err != nil {
		return cfg, nil, err
	}
	if err := db.Migrate(ctx, pool); err != nil {
		pool.Close()
		return cfg, nil, err
	}
	return cfg, pool, nil
}

func createAdmin(ctx context.Context, args []string) error {
	fl := flag.NewFlagSet("create-admin", flag.ContinueOnError)
	email := fl.String("email", "", "e-mail address to sign in with")
	name := fl.String("name", "", "display name")
	if err := fl.Parse(args); err != nil {
		return err
	}
	_, pool, err := open(ctx)
	if err != nil {
		return err
	}
	defer pool.Close()
	a, password, err := server.Accounts(pool).Create(ctx, *email, *name, true)
	if err != nil {
		return err
	}
	fmt.Printf("admin %s created; password (shown once): %s\n", a.Email, password)
	return nil
}

func serve(ctx context.Context) error {
	cfg, pool, err := open(ctx)
	if err != nil {
		return err
	}
	defer pool.Close()
	app := webui.Embedded()
	if app == nil {
		slog.Warn("no web app built in; serving the API only")
	}
	server.Version = version
	handler, err := server.Handler(cfg, pool, app, server.Extra{})
	if err != nil {
		return err
	}
	srv := &http.Server{
		Addr:              cfg.Addr,
		Handler:           handler,
		ReadHeaderTimeout: 10 * time.Second,
		IdleTimeout:       2 * time.Minute,
	}
	go server.Housekeeping(ctx, cfg, pool)
	failed := make(chan error, 1)
	go func() { failed <- srv.ListenAndServe() }()
	slog.Info("mailgate is listening", "addr", cfg.Addr, "version", version)
	select {
	case err := <-failed:
		return err
	case <-ctx.Done():
	}
	// Long enough for a delivery that is under way.
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	return srv.Shutdown(ctx)
}

// healthcheck asks the local service's /readyz.
func healthcheck(ctx context.Context) error {
	addr := os.Getenv("MAILGATE_ADDR")
	if addr == "" {
		addr = ":8840"
	}
	if strings.HasPrefix(addr, ":") {
		addr = "127.0.0.1" + addr
	}
	ctx, cancel := context.WithTimeout(ctx, 4*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, "http://"+addr+"/readyz", nil)
	if err != nil {
		return err
	}
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		return err
	}
	defer res.Body.Close()
	if res.StatusCode != http.StatusOK {
		return fmt.Errorf("readyz answered %d", res.StatusCode)
	}
	return nil
}
