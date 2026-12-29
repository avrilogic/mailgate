# Feature Specification: Large files go out as a link

**Feature Branch**: `master`

**Created**: 2026-12-29

**Status**: In progress

**Input**: Jean: a file of 1 GB fits no mail server; mailgate is on the
internet anyway, so it can keep the file and put a download link into the
mail, like OneDrive does. An option for admins, with a threshold, how long a
file is kept, and how long after it was downloaded completely.

## User Scenarios & Testing

### User Story 1 - Send a file that is too large for a mail (Priority: P1)

The agent does what it does for any file: `create_upload`, curl,
`add_attachment`, `send_draft`. If the file is larger than the largest
attachment, mailgate keeps it and the mail carries a link instead.

**Why this priority**: it is the whole point.

**Independent Test**: upload a file over the threshold, send the draft, take
the link from the mail that arrived, download, compare the SHA-256.

**Acceptance Scenarios**:

1. **Given** links are on, **When** a file over the threshold is attached,
   **Then** the draft names it as a link, and the mail has the file's name,
   size, link and date in text and HTML, and not its bytes.
2. **Given** the link, **When** somebody opens it, **Then** a page shows name,
   size and date, and a button downloads the file. A broken download goes on
   where it stopped.
3. **Given** links are off, **Then** everything is as before: larger files are
   refused with the limit.
4. **Given** a draft of a mailbox that only allows drafts, **When** the owner
   sends the copy from their own mail program, **Then** the link works too.

### User Story 2 - An admin decides (Priority: P1)

**Independent Test**: change each value and see it count for the next file.

**Acceptance Scenarios**:

1. An admin switches links on and off, and sets under Administration →
   Attachments: the largest file behind a link, how many days a file is kept,
   how many days after its first complete download, and how much space all
   files may take together.
2. The largest attachment is the threshold: up to it a file is in the mail,
   above it a link.
3. **Given** the space is used up, **Then** a new file is refused with the
   reason, before it is transferred.
4. **Given** the server has no folder for files, **Then** the page says how to
   set one, and links cannot be switched on.

### User Story 3 - The owner keeps control (Priority: P2)

**Independent Test**: send a link, download it, see that in the Outbox, stop
sharing, and find the link dead.

**Acceptance Scenarios**:

1. The Outbox shows for each such file: until when it is there, whether and
   how often it was downloaded.
2. **When** the owner stops sharing it, **Then** the link is dead at once and
   the file is deleted.
3. **When** the file is taken off the draft or the unsent draft is deleted,
   **Then** the file is deleted too.

### Edge Cases

- Mail scanners open every link in a mail. Opening the page is no download,
  and even a complete one leaves the file there for at least a day.
- The promise in the mail holds: whoever changes the settings later changes
  nothing for files that are on a draft already.
- mailgate stops in the middle of a transfer or before a file is noted:
  files that belong to nothing are deleted.
- The draft waits longer than the file is kept: sending is refused and says
  that the file is gone.

## Requirements

### Functional Requirements

- **FR-001**: A link MUST work without signing in, and MUST NOT be guessable
  (128 random bits).
- **FR-002**: A file MUST be deleted when its time is over: the days it is
  kept, counted again from sending, or the days after the first complete
  download, whatever comes first. The mail MUST say both.
- **FR-003**: Files MUST NOT be shown by the browser on mailgate's address,
  only saved.
- **FR-004**: The space for all files together MUST have a limit that two
  transfers at the same moment cannot exceed.
- **FR-005**: An unknown, ended and expired link answer the same.
- **FR-006**: Agents MUST NOT need to know about links: the same tools, and
  the answer says that the file goes out as a link.

### Key Entities

- **Shared file**: belongs to an account and a draft; name, size, SHA-256,
  token, until when, first complete download, number of downloads.

## Success Criteria

- **SC-001**: A file of 1 GB reaches a recipient bit by bit the same, with
  constant memory in mailgate.
- **SC-002**: Ten minutes after a file's time is over, its bytes are gone.

## Assumptions

- Whoever has the mail may have the file, as with an attachment.

## Later

- A password for a link, a link on request for small files, moving
  attachments behind a link when a mail as a whole is too large.
- Uploads that go on where they broke off.
