# Feature Specification: Agents attach files from disk

**Feature Branch**: `master`

**Created**: 2026-12-29

**Status**: Implemented

**Input**: "Extend mailgate" with Jean's brief for uploads: an agent that has
a PDF on its disk could only attach it by writing it as base64 into a tool
call. From about 50 KB on that fails or takes minutes, and it fills the
conversation.

## User Scenarios & Testing

### User Story 1 - An agent attaches a file with its shell (Priority: P1)

The agent asks for a ticket (`create_upload`), sends the file with the curl
command from the answer, and puts it on a draft (`add_attachment` with
`upload_id`). The bytes never pass through the model.

**Why this priority**: this is the whole point.

**Independent Test**: run the command as it is with a file of 15 MB, attach
it, send the draft, and compare the SHA-256 at the recipient.

**Acceptance Scenarios**:

1. **Given** a ticket, **When** the file arrives, **Then** the answer names
   upload id, name, size and SHA-256, and the token takes no second file.
2. **Given** a ticket with size or SHA-256, **When** other bytes arrive,
   **Then** they are refused with the reason, and the same token may try
   again.
3. **Given** a file of 15 MB and one byte, **When** it is sent, with or
   without a length, **Then** it is refused and the limit is named.
4. **Given** a stored upload, **When** the draft changed in the meantime,
   **Then** attaching is refused and the upload stays usable.
5. **Given** many transfers or many drafts at the same moment, **Then** one
   file is taken and it lands on one draft.

### User Story 2 - A person picks the file (Priority: P2)

An agent without a shell, or whose shell cannot reach mailgate, gives the
person `browser_url`. They pick a file on a small page, also on a phone, and
go on in the chat.

**Independent Test**: open the link at the width of a phone and pick a photo.

**Acceptance Scenarios**:

1. **Given** the link, **When** the page opens, **Then** the token leaves the
   address bar at once.
2. **When** the person picks a file, **Then** its own name and type replace
   the ones of the ticket.
3. **When** the link is incomplete, used or expired, **Then** the page says
   so and what to do.

### Edge Cases

- A transfer that breaks off leaves the ticket usable and no bytes behind.
- mailgate stops in the middle of a transfer: after 10 minutes the ticket
  takes a new one.
- The account is disabled while a ticket is open: the token is worth nothing.
- A name with a path, control characters or characters that turn the reading
  direction (`invoice\u202Efdp.exe`) is refused.

## Requirements

### Functional Requirements

- **FR-001**: A ticket MUST take exactly one file of at most 15 MB, within
  30 minutes; a file that is there waits 24 hours for its draft.
- **FR-002**: The token MUST be stored as a hash only, and MUST NOT appear in
  an address a server sees, in a log or in the activity log.
- **FR-003**: Attaching and using up the upload MUST be one transaction. The
  limit of 20 MB per draft stays.
- **FR-004**: An upload belongs to the account that asked for it; for others
  it does not exist. At most 20 wait per account.
- **FR-005**: Expired and used uploads MUST be deleted without anybody asking.
- **FR-006**: Drafts MUST name the SHA-256 of each attachment.
- **FR-007**: The tool descriptions MUST lead an agent without prior
  knowledge to `create_upload`, not to base64.

### Key Entities

- **Upload**: open → receiving → stored → used; name, type, announced and
  real size and SHA-256, expiry.

## Success Criteria

- **SC-001**: A file of 15 MB reaches the recipient bit by bit the same.
- **SC-002**: Twenty transfers with one token at the same moment store one
  file.

## Assumptions

- The agent's shell may reach mailgate. On claude.ai the person allows the
  host under Settings → Capabilities.

## Later

- Files larger than 15 MB, and transfers that go on where they broke off.
