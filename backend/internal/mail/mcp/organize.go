package mcp

import (
	"context"

	"github.com/modelcontextprotocol/go-sdk/mcp"

	"mailgate/internal/platform/mcpx"
)

func registerOrganize(s *mcp.Server, t tools) {
	no := false
	mcp.AddTool(s, &mcp.Tool{
		Name:        "move_message",
		Description: "Move a message to another folder of the same mailbox (names from list_folders). Not on send level read.",
		Annotations: &mcp.ToolAnnotations{DestructiveHint: &no},
	}, t.move)
	mcp.AddTool(s, &mcp.Tool{
		Name:        "mark_message",
		Description: "Set or clear flags of a message: seen (read), flagged (starred), answered. Not on send level read.",
		Annotations: &mcp.ToolAnnotations{DestructiveHint: &no},
	}, t.mark)
	mcp.AddTool(s, &mcp.Tool{
		Name:        "delete_message",
		Description: "Move a message to the Trash folder. mailgate never deletes for good; the owner empties the Trash. Not on send level read.",
	}, t.trash)
}

type messageIn struct {
	MailboxID string `json:"mailbox_id"`
	Folder    string `json:"folder,omitempty" jsonschema:"default INBOX"`
	UID       uint32 `json:"uid"`
}

type moveIn struct {
	MailboxID string `json:"mailbox_id"`
	Folder    string `json:"folder,omitempty" jsonschema:"default INBOX"`
	UID       uint32 `json:"uid"`
	ToFolder  string `json:"to_folder"`
}

type markIn struct {
	MailboxID string   `json:"mailbox_id"`
	Folder    string   `json:"folder,omitempty" jsonschema:"default INBOX"`
	UID       uint32   `json:"uid"`
	Set       []string `json:"set,omitempty" jsonschema:"flags to set: seen, flagged, answered"`
	Clear     []string `json:"clear,omitempty" jsonschema:"flags to clear"`
}

type doneOut struct {
	Done bool `json:"done"`
}

func (t tools) move(ctx context.Context, _ *mcp.CallToolRequest, in moveIn) (*mcp.CallToolResult, doneOut, error) {
	actor, err := mcpx.Actor(ctx)
	if err != nil {
		return nil, doneOut{}, err
	}
	id, err := mailbox(in.MailboxID)
	if err != nil {
		return nil, doneOut{}, err
	}
	if err := t.svc.MoveMessage(ctx, actor, id, in.Folder, in.UID, in.ToFolder); err != nil {
		return nil, doneOut{}, mcpx.Error("move_message", err)
	}
	return nil, doneOut{Done: true}, nil
}

func (t tools) mark(ctx context.Context, _ *mcp.CallToolRequest, in markIn) (*mcp.CallToolResult, doneOut, error) {
	actor, err := mcpx.Actor(ctx)
	if err != nil {
		return nil, doneOut{}, err
	}
	id, err := mailbox(in.MailboxID)
	if err != nil {
		return nil, doneOut{}, err
	}
	if err := t.svc.MarkMessage(ctx, actor, id, in.Folder, in.UID, in.Set, in.Clear); err != nil {
		return nil, doneOut{}, mcpx.Error("mark_message", err)
	}
	return nil, doneOut{Done: true}, nil
}

func (t tools) trash(ctx context.Context, _ *mcp.CallToolRequest, in messageIn) (*mcp.CallToolResult, doneOut, error) {
	actor, err := mcpx.Actor(ctx)
	if err != nil {
		return nil, doneOut{}, err
	}
	id, err := mailbox(in.MailboxID)
	if err != nil {
		return nil, doneOut{}, err
	}
	if err := t.svc.TrashMessage(ctx, actor, id, in.Folder, in.UID); err != nil {
		return nil, doneOut{}, mcpx.Error("delete_message", err)
	}
	return nil, doneOut{Done: true}, nil
}
