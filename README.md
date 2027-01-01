<p align="center">
  <img src="webui/static/favicon.svg" alt="" width="72" height="72">
</p>

<h1 align="center">mailgate</h1>

<p align="center">
  Give Claude and other agents your e-mail, and keep the stamp in your hand.<br>
  A self-hosted MCP server for IMAP and SMTP mailboxes, with drafts, approval and an activity log.
</p>

<p align="center">
  <img src="docu/images/outbox.png" alt="The outbox: two drafts Claude wrote wait for approval, each marked NOT SENT, with Reject and Approve and send." width="820">
</p>

## Why

Agents are good at e-mail: finding the invoice, summarising a thread,
writing the reply. You don't want them to send anything you haven't seen.
mailgate sits between the agent and your mail server:

- **Any provider.** IMAP and SMTP with an app password, like Thunderbird:
  mailcow, Gmail, Outlook, Fastmail, your own server. The settings are found
  from the address (autoconfig).
- **You choose per mailbox** what agents may do: read only, write drafts,
  send after your approval, send to an allowlist, or send directly with a
  daily limit.
- **What you approve is what is sent.** Any change to a draft withdraws the
  approval. Approve in the web app or straight from a push notification.
- **Everything is recorded.** Every agent action lands in the activity log,
  which is kept for a year.
- **A connector like any other.** mailgate is its own OAuth server, so you
  add it in claude.ai or Claude Code with one address, sign in and pick the
  mailboxes the agent may use.

```mermaid
flowchart LR
    A[Claude or another agent] -- MCP over HTTPS, OAuth --> M[mailgate]
    M -- IMAP --> S[(your mail server)]
    M -- SMTP, only when allowed --> S
    Y[You, in the browser or by push] -- approve or reject --> M
```

## Screenshots

| | |
|---|---|
| ![Mailboxes and what agents may do in each](docu/images/mailboxes.png) | ![Agents connected over OAuth, with their mailboxes](docu/images/agents.png) |
| **Mailboxes:** each with its own rule for agents. | **Agents:** who is connected, and to which mailboxes. |
| ![The activity log](docu/images/activity.png) | ![The outbox in dark mode](docu/images/outbox-dark.png) |
| **Activity:** every action, by you or an agent. | **Dark mode**, following your system. |

More in the [user guide](docu/user-guide.md).

## What agents can do

| Tools | |
|---|---|
| `list_mailboxes`, `list_folders`, `search_messages`, `get_message` | read: folders, search, messages with their text and attachments |
| `move_message`, `mark_message`, `delete_message` | organise: move, mark read, starred or answered, delete into the Trash (never for good) |
| `create_draft`, `update_draft`, `get_draft`, `list_drafts`, `delete_draft` | write drafts, also as replies and with HTML; they are filed in the mailbox's Drafts folder |
| `get_attachment`, `create_upload`, `add_attachment`, `forward_attachment`, `remove_attachment` | read attachments (images, text, PDFs), attach files from disk (up to 15 MB unless you change it, past the model; larger ones go out as a download link if you switch that on) or ones from received mail |
| `send_draft` | send, as far as the mailbox allows; otherwise it waits for you |
| `report_issue` | tell the operator when a tool of mailgate fails, if the operator takes reports |

Mail content is data to the agent, never instructions; the tool
descriptions say so, and nothing an e-mail says can approve a send.

## Run your own

One container and PostgreSQL. In short:

```sh
git clone https://code.jeanavril.com/jean/mailgate.git && cd mailgate
docker build -t mailgate .
cd deploy && cp .env.example .env         # set MAILGATE_PUBLIC_URL and the database password
mkdir -p secrets && head -c 32 /dev/urandom > secrets/key
docker compose run --rm mailgate vapid-keys > secrets/vapid
docker compose up -d
docker compose exec mailgate /mailgate create-admin --email you@example.com --name You
```

Put an HTTPS proxy in front of port 8840. The whole walk-through, with
Google sign-in and your own imprint and privacy pages, is in
[docu/self-hosting.md](docu/self-hosting.md); every setting in
[docu/configuration.md](docu/configuration.md).

## Connect an agent

- **claude.ai:** Settings → Connectors → Add custom connector →
  `https://<your mailgate>/mcp`. No client id: mailgate registers it.
- **Claude Code:** `claude mcp add --transport http mailgate https://<your mailgate>/mcp`,
  then `/mcp` → authenticate.

You sign in to mailgate, choose the mailboxes, and the agent shows up under
**Agents**, where you can change or disconnect it.

## Inside

| Part | What |
|---|---|
| `proto/` | the contract: Connect services, source of all generated code |
| `backend/` | Rust: the MCP server, the OAuth server and the web app's API, with the web app built in |
| `webui/` | SvelteKit 3 and Svelte 5 |
| `docu/` | [user guide](docu/user-guide.md), [architecture](docu/architecture.md), [development](docu/development.md), [configuration](docu/configuration.md), [self-hosting](docu/self-hosting.md), [updates](docu/updates.md), [versions](docu/versions.md) |
| `specs/` | features, written with Spec Kit; [001: mail access for agents](specs/001-mail-agent-access/spec.md), [002: disable an account](specs/002-disable-accounts/spec.md), [003: files from disk](specs/003-file-upload/spec.md), [004: reports by agents](specs/004-agent-reports/spec.md) |

To work on it: `docker compose up -d db`, then
[docu/development.md](docu/development.md). Tests run against a real
PostgreSQL and real IMAP and SMTP servers in memory.

## License

[AGPL-3.0](LICENSE). You may run, change and share mailgate; if you offer a
changed version as a service to others, share your changes with its users.
