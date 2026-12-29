# User guide

What you see in mailgate and how to use it. The pictures come from the demo
(`backend/internal/server/demo_test.go`); `scripts/screenshots.mjs` takes
them again.

## Sign in

![Sign-in page](images/login.png)

With your e-mail address and password, or with Google if the installation
offers it. New accounts come by invitation unless the operator opened
sign-up. Under **Account** (user menu) you change your password, link
Google, pick theme and brightness, and turn on push notifications.

A new password signs out every other browser. Agents keep their access
unless you tick **Also end connections of apps**; then each has to connect
again.

## Add a mailbox

![Mailboxes](images/mailboxes.png)

**Add mailbox**, then the address and an **app password**: Gmail, Outlook
and most providers make one in the account's security settings, mailcow
under Settings → App passwords. mailgate finds the servers from the address
(autoconfig) and checks the login before it saves. The password is stored
sealed and never shown again.

## Decide what agents may do

![Settings of a mailbox](images/mailbox-settings.png)

Each mailbox has its own rule:

| Rule | Agents may |
|---|---|
| Read only | read and search; write nothing |
| Drafts | also write drafts; nothing is sent |
| Send after approval | ask to send; every mail waits for you |
| Allowlist | send to the addresses and `@domains` you list; anything else waits |
| Send directly | send without asking |

Mail sent without your approval (allowlist and send directly) counts
against **at most this many per 24 hours**; beyond it, drafts wait for you
again. 0 means no limit.

## Connect an agent

![Agents](images/agents.png)

The page shows the address to give your agent:

- **claude.ai:** Settings → Connectors → Add custom connector, the address
  and nothing else.
- **Claude Code:** `claude mcp add --transport http mailgate <address>`,
  then `/mcp`.

The agent sends you to mailgate; you sign in and tick the mailboxes it may
use. Here you change that later, or disconnect it: its access ends at once.

## Let an agent attach files

Ask for it ("send me the PDF"). An agent with a shell, like Claude, sends the
file to mailgate itself, up to 15 MB unless an admin set another limit under
**Administration → Attachments**.

- **claude.ai** may only reach hosts you allow: **Settings → Capabilities**,
  add the host of your mailgate to the allowed domains.
- Otherwise the agent gives you a link. Open it, on the phone too, pick the
  file, and go on in the chat. The link works once, for 30 minutes.

Nothing is sent by that; the file lands on the draft.

### Larger files

If an admin switched it on, a file over the limit goes out as a download
link. mailgate keeps the file; the mail names it, its size and how long it can
be downloaded. You see the same on the draft in the **Outbox**.

- Whoever has the mail can download the file, without signing in.
- It is there for 30 days after sending, but only for 7 days after somebody
  downloaded it completely. An admin can change both.
- In the history of the **Outbox** you see how often it was downloaded.
  **Stop sharing** ends the link at once and deletes the file.
- As long as the link works, the sent draft cannot be deleted from the
  history: stop sharing first.

## Approve or reject

![Outbox](images/outbox.png)

What an agent wants to send waits in the **Outbox**, marked *NOT SENT*,
with the number in the menu bar. You see exactly what goes out: sender,
recipients, text, HTML (shown without loading anything from outside) and
attachments.

- **Approve and send** sends this version. If the agent changed the draft
  in the meantime, mailgate refuses and shows you the new one.
- **Reject** with a note; the agent reads it with the draft.

With push notifications on, the same two choices come to your phone or
desktop. Below the waiting drafts is the history: sent, rejected, failed
(with **Retry**).

## Follow what happened

![Activity](images/activity.png)

Every search, read, draft, send and change, by you or by an agent, with its
result. Entries are kept for a year.

## Shut somebody out

Admins only, under **Administration → Accounts**. **Disable** signs the person
out everywhere, cuts off their agents at once and refuses every new sign-in.
Nothing is deleted. **Enable** lets them in again; their agents then have to
connect again. The last admin cannot be disabled.

## Dark mode and themes

![Outbox in dark mode](images/outbox-dark.png)

mailgate follows your system's light or dark setting; the sun or moon in
the menu bar switches at one click. Theme and brightness are under
**Account → Appearance**, kept in each browser; *Postal* is mailgate's own.

## Report a problem

In the user menu, if the operator set it up. **My reports** lists what you
sent, with its state and the answers you got. Agents can report a tool that
fails, too; their reports are in the same list.
