# Tasks: Disable an account, and end what has ended

**Input**: [plan.md](plan.md), [spec.md](spec.md)

- [x] T001 Migration backend/internal/platform/db/migrations/0011_disabled.sql; proto/mailgate/v1/account.proto; `npm run gen`
- [x] T002 [US1] Aggregate, ports and service in backend/internal/account/ (+ test of every action in every state)
- [x] T003 [US1] Store: EndAccess, StartSession with version in backend/internal/account/pg/ (+ test)
- [x] T004 [US1] Port `Accounts` in backend/internal/oauth/ and backend/internal/push/
- [x] T005 [US2] backend/internal/platform/recheck/, used in backend/internal/account/rpc/rpc.go and backend/internal/platform/mcpx/mcpx.go
- [x] T006 [US3] `RevokeConnections` in backend/internal/oauth/, choice in ChangePassword
- [x] T007 [US1] Google sign-in: code `google_disabled` in backend/internal/account/google/google.go and webui/src/lib/account/google.ts
- [x] T008 Web app: accounts page, password form, live stream goes to sign-in
- [x] T009 API tests in backend/internal/server/disable_test.go and webui/tests/api/account.test.ts
- [x] T010 docu/architecture.md, docu/user-guide.md, README.md, constitution wording
