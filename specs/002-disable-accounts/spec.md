# Feature Specification: Disable an account, and end what has ended

**Feature Branch**: `claude/disable-accounts-c54515`

**Created**: 2026-12-24

**Status**: Implemented

**Input**: "Make it possible to disable an account in mailgate, and make
'ended' mean ended." Jean plans an identity provider of his own; every
service must be able to disable a local account so that its sessions, keys
and streams end at once.

## User Scenarios & Testing

### User Story 1 - An admin disables an account (Priority: P1)

An admin disables an account under Administration → Accounts and may enable
it again later. Nothing of it is deleted.

**Why this priority**: without it nobody can be shut out.

**Independent Test**: disable an account with an open browser and a connected
agent; both are out, and a new sign-in is refused.

**Acceptance Scenarios**:

1. **Given** an account with sessions and agents, **When** an admin disables
   it, **Then** the next call of each session and the next call, access token
   and refresh token of each agent are refused.
2. **Given** a disabled account, **When** somebody signs in with the right
   password or its linked Google account, **Then** they learn that it is
   disabled; with a wrong password they read the same as for an unknown
   e-mail address.
3. **Given** a consent that was given but not yet exchanged for tokens,
   **When** the account is disabled, **Then** the code is worth nothing.
4. **Given** a disabled account, **When** an admin enables it, **Then**
   signing in works again, mailboxes, drafts and grants are there, and old
   sessions and tokens stay ended.
5. **Given** the last active admin, **When** they disable themself, **Then**
   it is refused with the reason. Nobody but an admin disables or enables.
6. **Given** a disabled account with a subscribed device, **When** something
   would notify it, **Then** no push message leaves; after enabling they do.

### User Story 2 - What has ended stops running (Priority: P1)

**Why this priority**: a stream that goes on after the session ended still
hands out data.

**Independent Test**: keep a stream and a slow agent call open, end their
session or connection, and see both stop within a few seconds.

**Acceptance Scenarios**:

1. **Given** an open live stream, **When** its session ends (account
   disabled, signed out, password changed elsewhere, expired), **Then** the
   stream ends within a few seconds with "please sign in".
2. **Given** a running call of an agent, **When** its connection is revoked
   or the account disabled, **Then** the call is cut within a few seconds.

### User Story 3 - Change the password (Priority: P2)

**Independent Test**: change it with a second browser and an agent open, once
without and once with the choice.

**Acceptance Scenarios**:

1. **When** a person changes the password, **Then** every other session and
   its stream end; the current one and the agents go on.
2. **When** they also tick "Also end connections of apps" (off by default),
   **Then** every connection is disconnected as if by hand on the Agents page.

### Edge Cases

- A sign-in that checked the old password or the old state while the account
  changed is refused; it leaves no session behind.
- Two admins disabling each other or themselves at the same moment: at least
  one admin stays active.
- A mail that is already on its way to the mail server is sent to the end:
  cutting it would leave nobody knowing whether it left.
- An access token that merely runs out does not cut a call that began in time.

## Requirements

### Functional Requirements

- **FR-001**: Admins MUST be able to disable and enable accounts; the list
  shows who is disabled since when.
- **FR-002**: Disabling MUST end all sessions, access tokens, refresh tokens
  and authorization codes in one transaction.
- **FR-003**: Password sign-in, Google sign-in and OAuth MUST be refused for
  a disabled account. Only somebody who proved to be its owner is told why.
- **FR-004**: The last active admin MUST NOT be disabled.
- **FR-005**: Running calls of an ended session or connection MUST be cut
  within 5 seconds.
- **FR-006**: No push message goes to a disabled account.
- **FR-007**: The password form MUST offer to end the connections of apps,
  switched off.

### Key Entities

- **Account**: gains "disabled since" and a version.

## Success Criteria

- **SC-001**: After disabling, no request with an old session or token
  succeeds, and nothing opened before is still running 5 seconds later.

## Assumptions

- mailgate has no password reset, so there is nothing to refuse there.
- mailgate never fetches mail on its own, only when an agent or a person
  asks. Push messages are the only background work for an account. Answers to
  reports are still collected (one feed for the whole installation) and wait
  on the page.

## Later

- An unused invitation keeps working when the admin who made it is disabled;
  another admin can revoke it under Invitations.
