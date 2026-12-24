package recheck_test

import (
	"context"
	"errors"
	"testing"
	"testing/synctest"
	"time"

	"mailgate/internal/kernel"
	"mailgate/internal/platform/recheck"
)

func TestRun(t *testing.T) {
	refusal := kernel.Fail(kernel.Unauthenticated, "please sign in")
	untilCut := func(ctx context.Context) error { <-ctx.Done(); return nil }
	synctest.Test(t, func(t *testing.T) {
		// Not cut while the answer is yes or unknown, then at the next check.
		answers := []error{nil, errors.New("the database is away"), refusal}
		start, asked := time.Now(), 0
		err := recheck.Run(t.Context(), func(context.Context) error { asked++; return answers[asked-1] }, untilCut)
		if err != refusal || time.Since(start) != 3*recheck.Every {
			t.Errorf("cut after %v with %v", time.Since(start), err)
		}

		// A call that is over in time keeps its own error and is not asked about.
		own := errors.New("own")
		never := func(context.Context) error { t.Error("asked about a short call"); return nil }
		if err := recheck.Run(t.Context(), never, func(context.Context) error { return own }); err != own {
			t.Errorf("own error: %v", err)
		}
		time.Sleep(2 * recheck.Every)

		// The caller leaving is no refusal.
		ctx, cancel := context.WithCancel(t.Context())
		time.AfterFunc(time.Second, cancel)
		if err := recheck.Run(ctx, never, untilCut); err != nil {
			t.Errorf("the caller left: %v", err)
		}
	})
}
