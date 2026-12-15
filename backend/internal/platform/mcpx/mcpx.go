// Package mcpx carries the actor of an MCP call from the bearer check to the
// tools, and turns errors into tool results.
package mcpx

import (
	"context"
	"errors"
	"log/slog"

	"github.com/modelcontextprotocol/go-sdk/auth"

	"mailgate/internal/kernel"
)

// ActorKey is where the bearer check puts the actor in TokenInfo.Extra.
const ActorKey = "actor"

// Actor returns the actor of an MCP call. Without one the call did not pass
// the bearer check, which the wiring does not allow.
func Actor(ctx context.Context) (kernel.Actor, error) {
	if ti := auth.TokenInfoFromContext(ctx); ti != nil {
		if a, ok := ti.Extra[ActorKey].(kernel.Actor); ok {
			return a, nil
		}
	}
	return kernel.Actor{}, kernel.Fail(kernel.Unauthenticated, "no valid access token")
}

// Error keeps a refusal's text for the agent and hides faults.
func Error(tool string, err error) error {
	if err == nil {
		return nil
	}
	var ke *kernel.Error
	if errors.As(err, &ke) {
		return ke
	}
	slog.Error("tool failed", "tool", tool, "err", err)
	return errors.New("internal error; try again later")
}
