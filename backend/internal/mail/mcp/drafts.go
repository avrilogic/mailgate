package mcp

import (
	"context"
	"strings"
	"time"
	"uuid"

	"github.com/modelcontextprotocol/go-sdk/mcp"

	"mailgate/internal/kernel"
	"mailgate/internal/mail"
	"mailgate/internal/platform/mcpx"
)

func registerDrafts(s *mcp.Server, t tools) {
	no := false
	mcp.AddTool(s, &mcp.Tool{
		Name: "create_draft",
		Description: "Write a draft in a mailbox (send level drafts or higher). It is also filed in the mailbox's Drafts folder, so the owner can finish it in any mail program. " +
			"For a reply give reply_to with the folder and uid of the message: subject and recipient default to the original's, and the reply is threaded. Plain text only. Nothing is sent.",
		Annotations: &mcp.ToolAnnotations{DestructiveHint: &no},
	}, t.createDraft)
	mcp.AddTool(s, &mcp.Tool{
		Name:        "update_draft",
		Description: "Replace the content of a draft (all fields, as in create_draft), with the version from the last answer. A draft waiting for approval goes back to being a draft: the owner approves exactly what is sent.",
		Annotations: &mcp.ToolAnnotations{DestructiveHint: &no},
	}, t.updateDraft)
	mcp.AddTool(s, &mcp.Tool{
		Name:        "get_draft",
		Description: "Read a draft with its state: draft, waiting (for the owner's approval), approved, sending, sent, rejected (decision_note says why) or failed (last_error says why).",
		Annotations: &mcp.ToolAnnotations{ReadOnlyHint: true},
	}, t.getDraft)
	mcp.AddTool(s, &mcp.Tool{
		Name:        "list_drafts",
		Description: "List drafts, newest first; optionally of one mailbox and in one state.",
		Annotations: &mcp.ToolAnnotations{ReadOnlyHint: true},
	}, t.listDrafts)
	mcp.AddTool(s, &mcp.Tool{
		Name:        "delete_draft",
		Description: "Delete a draft and its copy in the Drafts folder.",
	}, t.deleteDraft)
	mcp.AddTool(s, &mcp.Tool{
		Name: "send_draft",
		Description: "Ask for a draft to be sent, with the version from the last answer. On send level approve the owner gets it for approval and the answer is state waiting: tell the user, and check later with get_draft. " +
			"On allowlist it goes out at once if every recipient is on the list; on direct it goes out at once. Past the mailbox's daily limit it waits for approval instead. On read or drafts it is refused.",
	}, t.sendDraft)
}

type draftOut struct {
	ID           string    `json:"id"`
	Version      int64     `json:"version"`
	MailboxID    string    `json:"mailbox_id"`
	State        string    `json:"state"`
	To           []string  `json:"to"`
	Cc           []string  `json:"cc,omitempty"`
	Bcc          []string  `json:"bcc,omitempty"`
	Subject      string    `json:"subject"`
	Text         string    `json:"text"`
	HTML         string    `json:"html,omitempty"`
	InReplyTo    string    `json:"in_reply_to,omitempty"`
	DecisionNote string    `json:"decision_note,omitempty"`
	LastError    string    `json:"last_error,omitempty"`
	CopyError    string    `json:"drafts_folder_error,omitempty" jsonschema:"why the copy in the Drafts folder failed; the draft itself is saved"`
	Attachments  []fileOut `json:"attachments,omitempty"`
	SentAt       string    `json:"sent_at,omitempty"`
	Next         string    `json:"next,omitempty" jsonschema:"what happens next, in words"`
}

func toDraft(d *mail.Draft) draftOut {
	x := d.Data()
	out := draftOut{
		ID: x.ID.String(), Version: x.Version, MailboxID: x.MailboxID.String(), State: string(x.State),
		To: x.To, Cc: x.Cc, Bcc: x.Bcc, Subject: x.Subject, Text: x.Text, HTML: x.HTML, InReplyTo: x.InReplyTo,
		DecisionNote: x.DecisionNote, LastError: x.LastError, CopyError: x.CopyError,
	}
	for _, a := range x.Attachments {
		out.Attachments = append(out.Attachments, fileOut{ID: a.ID.String(), Name: a.Name, Type: a.Type, Size: a.Size, SHA256: a.SHA256, Link: a.Link})
	}
	if !x.SentAt.IsZero() {
		out.SentAt = x.SentAt.Format(time.RFC3339)
	}
	switch x.State {
	case mail.StateWaiting:
		out.Next = "The owner must approve it in mailgate; nothing has been sent yet."
	case mail.StateSent:
		out.Next = "Sent."
	case mail.StateRejected:
		out.Next = "The owner rejected it. Change it with update_draft before asking again."
	case mail.StateFailed:
		out.Next = "Sending failed; only the owner can try again."
	}
	return out
}

type fileOut struct {
	ID   string `json:"id"`
	Name string `json:"name"`
	Type string `json:"type"`
	Size int64  `json:"size"`
	// Not there for files attached before mailgate kept it.
	SHA256 string `json:"sha256,omitempty"`
	Link   bool   `json:"link,omitempty" jsonschema:"too large for a mail: mailgate adds a download link with name, size and date to the end of the mail; do not write one yourself"`
}

func draftID(s string) (uuid.UUID, error) {
	id, err := uuid.Parse(strings.TrimSpace(s))
	if err != nil {
		return id, kernel.Fail(kernel.NotFound, "there is no draft %q; list_drafts shows the ids", s)
	}
	return id, nil
}

type replyIn struct {
	Folder string `json:"folder,omitempty" jsonschema:"default INBOX"`
	UID    uint32 `json:"uid"`
}

type createDraftIn struct {
	MailboxID string   `json:"mailbox_id" jsonschema:"id from list_mailboxes"`
	To        []string `json:"to,omitempty"`
	Cc        []string `json:"cc,omitempty"`
	Bcc       []string `json:"bcc,omitempty"`
	Subject   string   `json:"subject,omitempty"`
	Text      string   `json:"text" jsonschema:"plain text; with html, the version for mail programs without HTML"`
	HTML      string   `json:"html,omitempty" jsonschema:"optional HTML body (inline styles, no scripts); text is required with it"`
	ReplyTo   *replyIn `json:"reply_to,omitempty" jsonschema:"the message this answers"`
}

func (t tools) createDraft(ctx context.Context, _ *mcp.CallToolRequest, in createDraftIn) (*mcp.CallToolResult, draftOut, error) {
	actor, err := mcpx.Actor(ctx)
	if err != nil {
		return nil, draftOut{}, err
	}
	id, err := mailbox(in.MailboxID)
	if err != nil {
		return nil, draftOut{}, err
	}
	var reply *mail.ReplyTo
	if in.ReplyTo != nil {
		folder := in.ReplyTo.Folder
		if folder == "" {
			folder = "INBOX"
		}
		reply = &mail.ReplyTo{Folder: folder, UID: in.ReplyTo.UID}
	}
	d, err := t.svc.CreateDraft(ctx, actor, id, mail.Content{To: in.To, Cc: in.Cc, Bcc: in.Bcc, Subject: in.Subject, Text: in.Text, HTML: in.HTML}, reply)
	if err != nil {
		return nil, draftOut{}, mcpx.Error("create_draft", err)
	}
	return nil, toDraft(d), nil
}

type updateDraftIn struct {
	DraftID string   `json:"draft_id"`
	Version int64    `json:"version" jsonschema:"version from the last answer about this draft"`
	To      []string `json:"to,omitempty"`
	Cc      []string `json:"cc,omitempty"`
	Bcc     []string `json:"bcc,omitempty"`
	Subject string   `json:"subject,omitempty"`
	Text    string   `json:"text"`
	HTML    string   `json:"html,omitempty" jsonschema:"optional HTML body; text is required with it"`
}

func (t tools) updateDraft(ctx context.Context, _ *mcp.CallToolRequest, in updateDraftIn) (*mcp.CallToolResult, draftOut, error) {
	actor, err := mcpx.Actor(ctx)
	if err != nil {
		return nil, draftOut{}, err
	}
	id, err := draftID(in.DraftID)
	if err != nil {
		return nil, draftOut{}, err
	}
	d, err := t.svc.UpdateDraft(ctx, actor, id, in.Version, mail.Content{To: in.To, Cc: in.Cc, Bcc: in.Bcc, Subject: in.Subject, Text: in.Text, HTML: in.HTML})
	if err != nil {
		return nil, draftOut{}, mcpx.Error("update_draft", err)
	}
	return nil, toDraft(d), nil
}

type draftIn struct {
	DraftID string `json:"draft_id"`
}

func (t tools) getDraft(ctx context.Context, _ *mcp.CallToolRequest, in draftIn) (*mcp.CallToolResult, draftOut, error) {
	actor, err := mcpx.Actor(ctx)
	if err != nil {
		return nil, draftOut{}, err
	}
	id, err := draftID(in.DraftID)
	if err != nil {
		return nil, draftOut{}, err
	}
	d, err := t.svc.GetDraft(ctx, actor, id)
	if err != nil {
		return nil, draftOut{}, mcpx.Error("get_draft", err)
	}
	return nil, toDraft(d), nil
}

type listDraftsIn struct {
	MailboxID string `json:"mailbox_id,omitempty"`
	State     string `json:"state,omitempty" jsonschema:"draft, waiting, approved, sending, sent, rejected or failed"`
	Limit     int    `json:"limit,omitempty" jsonschema:"1 to 100, default 20"`
}

type listDraftsOut struct {
	Drafts []draftOut `json:"drafts"`
}

func (t tools) listDrafts(ctx context.Context, _ *mcp.CallToolRequest, in listDraftsIn) (*mcp.CallToolResult, listDraftsOut, error) {
	actor, err := mcpx.Actor(ctx)
	if err != nil {
		return nil, listDraftsOut{}, err
	}
	f := mail.DraftFilter{Limit: in.Limit}
	if in.MailboxID != "" {
		if f.Mailbox, err = mailbox(in.MailboxID); err != nil {
			return nil, listDraftsOut{}, err
		}
	}
	if in.State != "" {
		f.States = []mail.DraftState{mail.DraftState(strings.ToLower(in.State))}
	}
	list, _, err := t.svc.ListDrafts(ctx, actor, f)
	if err != nil {
		return nil, listDraftsOut{}, mcpx.Error("list_drafts", err)
	}
	out := listDraftsOut{Drafts: make([]draftOut, len(list))}
	for i, d := range list {
		out.Drafts[i] = toDraft(d)
	}
	return nil, out, nil
}

type versionIn struct {
	DraftID string `json:"draft_id"`
	Version int64  `json:"version" jsonschema:"version from the last answer about this draft"`
}

type deletedOut struct {
	Deleted bool `json:"deleted"`
}

func (t tools) deleteDraft(ctx context.Context, _ *mcp.CallToolRequest, in versionIn) (*mcp.CallToolResult, deletedOut, error) {
	actor, err := mcpx.Actor(ctx)
	if err != nil {
		return nil, deletedOut{}, err
	}
	id, err := draftID(in.DraftID)
	if err != nil {
		return nil, deletedOut{}, err
	}
	if err := t.svc.DeleteDraft(ctx, actor, id, in.Version); err != nil {
		return nil, deletedOut{}, mcpx.Error("delete_draft", err)
	}
	return nil, deletedOut{Deleted: true}, nil
}

func (t tools) sendDraft(ctx context.Context, _ *mcp.CallToolRequest, in versionIn) (*mcp.CallToolResult, draftOut, error) {
	actor, err := mcpx.Actor(ctx)
	if err != nil {
		return nil, draftOut{}, err
	}
	id, err := draftID(in.DraftID)
	if err != nil {
		return nil, draftOut{}, err
	}
	d, err := t.svc.SendDraft(ctx, actor, id, in.Version)
	if err != nil {
		return nil, draftOut{}, mcpx.Error("send_draft", err)
	}
	return nil, toDraft(d), nil
}
