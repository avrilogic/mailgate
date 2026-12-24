// Package mcpx carries the actor of an MCP call from the bearer check to the
// tools, cuts a call whose right has ended, and turns errors into tool
// results.
package mcpx

import (
	"context"
	"errors"
	"log/slog"

	"github.com/modelcontextprotocol/go-sdk/auth"
	"github.com/modelcontextprotocol/go-sdk/mcp"

	"mailgate/internal/kernel"
	"mailgate/internal/platform/recheck"
)

// ActorKey is where the bearer check puts the actor in TokenInfo.Extra.
const ActorKey = "actor"

// StillKey is where it puts a func(context.Context) error that says whether
// a call it let through may go on.
const StillKey = "still"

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

// CutEnded is MCP middleware that cuts a call when StillKey's answer changes
// while it runs. It sits here and not around the HTTP handler, because the
// library does not pass the end of a request on to the tool.
func CutEnded(next mcp.MethodHandler) mcp.MethodHandler {
	return func(ctx context.Context, method string, req mcp.Request) (mcp.Result, error) {
		ti := auth.TokenInfoFromContext(ctx)
		if ti == nil {
			return next(ctx, method, req)
		}
		still, ok := ti.Extra[StillKey].(func(context.Context) error)
		if !ok {
			return next(ctx, method, req)
		}
		var res mcp.Result
		err := recheck.Run(ctx, still, func(ctx context.Context) (err error) {
			res, err = next(ctx, method, req)
			return err
		})
		if err != nil {
			return nil, err
		}
		return res, nil
	}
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
