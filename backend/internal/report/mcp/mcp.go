// Package mcp lets agents report trouble with mailgate to its operator.
package mcp

import (
	"context"
	"fmt"
	"strings"

	"github.com/modelcontextprotocol/go-sdk/mcp"

	"mailgate/internal/platform/mcpx"
	"mailgate/internal/report"
)

// Instruction is said to agents when the tool is there.
const Instruction = "If a tool fails, answers something you did not expect, or something is missing that would help, tell the operator with report_issue."

// Register adds report_issue, if the operator takes reports.
func Register(s *mcp.Server, svc *report.Service) {
	if !svc.FromAgents() {
		return
	}
	no, yes := false, true
	mcp.AddTool(s, &mcp.Tool{
		Name: "report_issue",
		Description: "Tell the people who run this mailgate that a tool failed or answered something odd, or what would help. It becomes a ticket; the answer names its number, and the user sees it under My reports. " +
			"Describe what you called, what happened and what you expected. Never include content of messages, names, addresses, passwords or tokens.",
		Annotations: &mcp.ToolAnnotations{DestructiveHint: &no, IdempotentHint: true, OpenWorldHint: &yes},
	}, tools{svc}.reportIssue)
}

type tools struct{ svc *report.Service }

type reportIn struct {
	Kind      string `json:"kind" jsonschema:"bug: a tool failed or answered wrong; idea: something missing that would help; note: anything else, e.g. an unclear description"`
	Title     string `json:"title" jsonschema:"one line, at most 200 characters"`
	Text      string `json:"text" jsonschema:"what happened and what you expected, at most 20000 characters; no mail content"`
	Tool      string `json:"tool,omitempty" jsonschema:"the tool it is about, e.g. search_messages"`
	RequestID string `json:"request_id,omitempty" jsonschema:"an id of your choice, at most 64 characters; the same id again sends nothing twice"`
}

type reportOut struct {
	Number  int    `json:"number"`
	Message string `json:"message"`
}

func (t tools) reportIssue(ctx context.Context, _ *mcp.CallToolRequest, in reportIn) (*mcp.CallToolResult, reportOut, error) {
	actor, err := mcpx.Actor(ctx)
	if err != nil {
		return nil, reportOut{}, err
	}
	n, err := t.svc.SubmitFromAgent(ctx, actor, report.Report{
		Kind: report.Kind(strings.ToLower(strings.TrimSpace(in.Kind))), Title: in.Title, Text: in.Text, Tool: in.Tool,
	}, in.RequestID)
	if err != nil {
		return nil, reportOut{}, mcpx.Error("report_issue", err)
	}
	return nil, reportOut{Number: n, Message: fmt.Sprintf("Reported as #%d. The user finds it, and any answer, under My reports in mailgate.", n)}, nil
}
