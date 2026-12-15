# Deployment

Planned, not done yet: one container on `public` through edgegate,
PostgreSQL next to it, public under a `jeanavril.com` name through the horus
relay, because claude.ai calls the connector from Anthropic's servers.
Playbooks: `E:\code\context\playbooks\neues-repo.md`,
`ci-und-image.md`, `edgegate-deployment.md`.

## What the container needs

- `MAILGATE_DATABASE_URL`, `MAILGATE_PUBLIC_URL`, `MAILGATE_TRUST_PROXY=true`.
- Files, mounted read-only: the secret key (`MAILGATE_SECRET_KEY_FILE`),
  the VAPID keys (`MAILGATE_VAPID_KEY_FILE`), optionally the Google client
  secret.
- Outgoing: the mail servers (993, 465, 587), Google, the browsers' push
  services, `autoconfig.thunderbird.net`.

## First start

1. Create the database and its user, set `MAILGATE_DATABASE_URL`.
2. Make the secret key and the VAPID keys once and keep copies; without the
   secret key every app password must be entered again.
3. Start the image; it migrates by itself.
4. `docker exec <container> /mailgate create-admin --email … --name …`, sign
   in and change the password.
5. Invite people under **Accounts → Invitations**.
