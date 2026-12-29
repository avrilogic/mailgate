# Deployment

Jean's installation runs on the machine `public`, managed by edgegate, since
2026-12-15.

| Address | Who |
|---|---|
| <https://mailgate.jeanavril.com> | everybody (claude.ai calls the connector from the internet), through the horus relay |
| <https://mailgate.public.mgmt> | LAN and VPN |

```mermaid
flowchart LR
  push["git push master"] --> image["Gitea Actions image.yml<br/>mailgate:sha-&lt;commit&gt;"]
  image -- "package event, hook 15" --> eg["edgegate<br/>deployment mailgate"]
  eg -- "start beside the old one,<br/>switch when healthy" --> app["container mailgate-v&lt;n&gt;<br/>port 8840"]
  app -- "network edgegate" --> db[("stack mailgate-db<br/>mailgate-db-postgres-1")]
  cfg["config mailgate<br/>/etc/edgegate-config/mailgate.env"] --> app
  user["people, agents"] -- "https://mailgate.jeanavril.com" --> horus["horus"] --> eg
```

## edgegate objects

| Object | Name | Id |
|---|---|---|
| Service, configuration | `mailgate` | `svc_fpurtmxthm33k6oy`, `cfg_yznvd2woflmztz5g` |
| Deployment, container | `mailgate` | `dep_fkz6p22utximbufe` |
| Deployment, compose stack | `mailgate-db` | (PostgreSQL 19) |
| Host, public and LAN | `mailgate.jeanavril.com` | `host_qomas2sccmqv2ykd` |
| Gitea webhook (package events) | jean/mailgate hook 15 | → `/api/hooks/deployments/dep_fkz6p22utximbufe` |

Plain settings are in the deployment (`container.env`): `MAILGATE_PUBLIC_URL`,
`MAILGATE_TRUST_PROXY=true`, `MAILGATE_VAPID_SUBJECT`, `TZ`. Secrets come from
the configuration as `/etc/edgegate-config/mailgate.env`:

| Field | Variable | Copy for Claude sessions |
|---|---|---|
| `mailgate.database_url` | `MAILGATE_DATABASE_URL` | password: `claude-secrets/mailgate-db-password` |
| `mailgate.secret_key` | `MAILGATE_SECRET_KEY` | `claude-secrets/mailgate-secret-key` |
| `mailgate.vapid_keys` | `MAILGATE_VAPID_KEYS` | `claude-secrets/mailgate-vapid-keys` |
| `mailgate.postgate_url` | `MAILGATE_POSTGATE_URL` | – |
| `mailgate.postgate_key` | `MAILGATE_POSTGATE_KEY` | `claude-secrets/mailgate-postgate-key` |

Change a secret: `ConfigService/SetConfigValues` (through a secret slot),
`ReleaseConfig`, then `DeploymentService/Deploy` with the running image.

## Folder for shared files

Files that go out as a link lie on `public` in `/opt/mailgate/files`, mounted
at `/var/lib/mailgate/files` (`MAILGATE_FILES_DIR` in the deployment). The
folder belongs to user 65532 and has to be there before a deployment that
mounts it: Docker would make it for root, and mailgate would not start.

```sh
ssh jean@public.mgmt 'sudo install -d -o 65532 -g 65532 -m 700 /opt/mailgate/files'
```

It needs no backup; mailgate deletes each file after its time.

## First admin

```sh
ssh -t jean@public.mgmt 'docker exec (docker ps -q -f name=^mailgate-v) /mailgate create-admin --email <address> --name Jean'
```

(fish on `public`, hence `( … )`.)

## Not set up yet

- A backup job for the volume `mailgate-db_postgres-data` (like katalab).
- `MAILGATE_PAGES_DIR` with Jean's imprint and privacy policy.

Google sign-in: OAuth client in the Google Cloud project `mailgate`
(mailgate-517813, published), redirect URI
`https://mailgate.jeanavril.com/auth/google/callback`; client id and secret in
the edgegate configuration `mailgate` (`mailgate.google_client_id`,
`mailgate.google_client_secret`).
