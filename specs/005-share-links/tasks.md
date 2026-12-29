# Tasks: Large files go out as a link

**Input**: [plan.md](plan.md), [spec.md](spec.md)

- [x] T001 Migration backend/internal/platform/db/migrations/0014_shared_files.sql
- [x] T002 [US2] Settings in backend/internal/settings/, proto/mailgate/v1/admin.proto, MAILGATE_FILES_DIR
- [x] T003 [US1] Aggregate backend/internal/mail/shared.go, limits, compose (+ tests)
- [x] T004 [US1] Folder adapter backend/internal/mail/files/ (+ test)
- [x] T005 [US1] Store and use cases in backend/internal/mail/ and backend/internal/mail/pg/
- [x] T006 [US1] Page and download in backend/internal/mail/web/
- [x] T007 [US3] DraftService: link state, *Stop sharing*; Outbox
- [x] T008 [US2] Page webui/src/routes/admin/attachments/
- [x] T009 Tests through HTTP and MCP in backend/internal/server/
- [x] T010 docu/, README.md, deploy/
