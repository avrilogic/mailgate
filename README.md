<img src="webui/static/favicon.svg" alt="" width="56" height="56">

# mailgate

Lets agents such as Claude read and write your e-mail, while you decide what
is sent. mailgate speaks IMAP and SMTP to any mail provider (mailcow, Gmail,
Outlook, … with an app password) and offers the mailboxes as an MCP server
with its own OAuth, so it works as a custom connector in claude.ai and in
Claude Code.

- **Read:** folders, search, messages, attachments (images, text, PDFs).
- **Organize:** move, mark (read, starred, answered), delete into the Trash — never for good.
- **Write:** drafts with attachments (own files or forwarded from received mail), also filed in the mailbox's Drafts folder.
- **Send, guarded:** per mailbox *read only*, *drafts*, *send after
  approval*, *allowlist* or *send directly*, with a daily limit for sends
  without approval. Approval in the web app or from a push
  notification; what you approve is exactly what is sent.
- **Record:** every agent action in the activity log, kept for a year.
- **People:** sign-in with password or Google, sign-up by invitation.
- **Feedback:** "Report a problem" goes to the operator's postgate, if one is set.

| Part | What |
|---|---|
| `proto/` | the contract: Connect services, source of all generated code |
| `backend/` | Go service with the web app built in |
| `webui/` | SvelteKit 3 app |
| `docu/` | [architecture](docu/architecture.md), [development](docu/development.md), [configuration](docu/configuration.md), [self-hosting](docu/self-hosting.md), [deployment](docu/deployment.md), [updates](docu/updates.md), [versions](docu/versions.md) |
| `specs/` | features, written with Spec Kit; [001: mail access for agents](specs/001-mail-agent-access/spec.md) |

## Run your own

One container and PostgreSQL: `deploy/compose.yml`, step by step in
[docu/self-hosting.md](docu/self-hosting.md). Imprint, privacy policy and
other texts are Markdown files in `deploy/pages/`, so every installation
has its own.

## Develop

```sh
docker compose up -d db
cd webui && npm ci && npm run dev
```

and the backend next to it: [docu/development.md](docu/development.md).

## Connect an agent

- claude.ai: Settings → Connectors → Add custom connector →
  `https://<mailgate>/mcp`. No client id: mailgate registers it.
- Claude Code: `claude mcp add --transport http mailgate https://<mailgate>/mcp`,
  then `/mcp` → authenticate.

You sign in to mailgate, choose the mailboxes the agent may use, and see it
under **Agents**, where you can change or revoke it.

## License

[AGPL-3.0](LICENSE). You may run, change and share mailgate; if you offer a
changed version as a service to others, share your changes with its users.
