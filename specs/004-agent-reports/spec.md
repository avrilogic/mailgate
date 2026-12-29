# Feature Specification: Agents report trouble with mailgate

**Feature Branch**: `master`

**Created**: 2026-12-29

**Status**: Implemented

**Input**: "Activate the bug tracker's MCP endpoint for postgate." When a tool
of mailgate fails, the agent sees it first; so far only the person could
report it, in the web app.

## User Scenarios & Testing

### User Story 1 - An agent reports a failing tool (Priority: P1)

**Why this priority**: it is the whole feature.

**Independent Test**: call `report_issue` and find the ticket in postgate and
under My reports.

**Acceptance Scenarios**:

1. **Given** an operator with a postgate, **When** an agent calls
   `report_issue`, **Then** a ticket is made and the answer names its number.
2. **Given** the same `request_id` again, **Then** there is no second ticket.
3. **Given** an e-mail address or something that looks like a token in the
   text, **Then** it is removed before anything leaves mailgate.
4. **Given** no postgate, **Then** the tool is not offered.

### Edge Cases

- An agent in a loop: at most 10 reports per connection and hour. The person
  can still report in the web app.

## Requirements

### Functional Requirements

- **FR-001**: Kinds are bug, idea and note. Title and text are required, the
  tool it is about is optional.
- **FR-002**: Reports of agents MUST go to the operator only, never to the
  author of mailgate.
- **FR-003**: The person MUST see them under My reports and in Activity.
- **FR-004**: The description MUST tell agents to leave out mail content,
  names, addresses and tokens.

## Success Criteria

- **SC-001**: A failing tool is a ticket without the person doing anything.

## Assumptions

- Masking finds addresses and long random strings, not names. The description
  is the first guard, masking the second.
