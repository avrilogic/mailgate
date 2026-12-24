// Package recheck cuts a running call when the right to it has ended. It
// asks again every few seconds instead of being told: so it covers every way
// to end, a session that runs out included, and nobody has to keep a list of
// running calls.
package recheck

import (
	"context"
	"time"

	"mailgate/internal/kernel"
)

// Every is how often a running call is checked again. Most calls are over
// before the first time.
const Every = 2 * time.Second

// Run calls fn with a context that ends when check refuses with
// kernel.Unauthenticated; Run then returns that refusal, whatever fn made of
// it. A check that cannot tell, because the database is away, ends nothing.
func Run(ctx context.Context, check, fn func(context.Context) error) error {
	ctx, cancel := context.WithCancelCause(ctx)
	defer cancel(nil)
	go func() {
		tick := time.NewTicker(Every)
		defer tick.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-tick.C:
				if err := check(ctx); kernel.Is(err, kernel.Unauthenticated) {
					cancel(err)
					return
				}
			}
		}
	}()
	err := fn(ctx)
	if cause := context.Cause(ctx); kernel.Is(cause, kernel.Unauthenticated) {
		return cause
	}
	return err
}
