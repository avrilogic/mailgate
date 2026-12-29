# Self-hosting

mailgate is one container and one PostgreSQL database. Everything that
differs between installations is configuration: environment variables
([configuration](configuration.md)), secret files, and Markdown pages.

## Quick start

```sh
git clone https://code.jeanavril.com/jean/mailgate.git mailgate && cd mailgate
docker build -t mailgate .
cd deploy
cp .env.example .env                      # fill it in
mkdir -p secrets && head -c 32 /dev/urandom > secrets/key
docker compose run --rm mailgate vapid-keys > secrets/vapid
docker compose up -d
docker compose exec mailgate /mailgate create-admin --email you@example.com --name You
```

Then put an HTTPS proxy in front of `127.0.0.1:8840`, for example Caddy:

```
mailgate.example.com {
	reverse_proxy 127.0.0.1:8840
}
```

If your proxy limits the size of requests (nginx: 1 MB unless you change it),
allow the largest attachment: agents send files to `/upload`, 15 MB unless
you change `MAILGATE_MAX_ATTACHMENT_MB` or the setting under Administration →
Attachments (nginx: `client_max_body_size 24m;`, `/mcp` needs that much too).
If you send larger files as a link (below), allow the largest of those on
`/upload`: 2 GB unless you change it.

Sign in, change the password, add a mailbox, and connect Claude with
`https://mailgate.example.com/mcp`.

## Larger files as a link (optional)

Under **Administration → Attachments** an admin can switch on that files too
large for a mail go out as a download link. The switch is off at first: with
it, your server hands files to anybody who has the link.

`compose.yml` has the volume `files` for them, named to mailgate by
`MAILGATE_FILES_DIR`. If you mount a folder of the machine instead, it must
belong to the user of the image: `chown 65532:65532 <folder>`. All files
together take at most 20 GB unless you change it; make sure the disk has that
much. They need no backup: each is deleted after some weeks anyway.

## Your own pages

`deploy/pages/` is mounted as `MAILGATE_PAGES_DIR`. Every `*.md` file there
becomes a page under `/legal/<name>` with a link in the footer:

- `10-imprint.md` → `/legal/imprint`, first in the footer;
- the first `# ` line is the title; the number only sorts;
- edits show at once, without a restart; raw HTML in the files is dropped.

The two files in the repository are templates: replace them with your own
imprint and privacy policy before you invite anybody.

## Keep safe

- `secrets/key` seals the app passwords. Without it every user must enter
  their app passwords again. Back it up together with the database.
- `secrets/vapid`: losing it means every device must turn notifications on
  again.

## Who can join

By default only people with an invitation (**Accounts → Invitations**).
`MAILGATE_OPEN_SIGNUP=true` lets anybody sign up.

## Google sign-in (optional)

Create an OAuth client of type *Web application* in the Google Cloud console
with the redirect URI `https://<your host>/auth/google/callback`, put the
secret into `secrets/google-secret`, and set `MAILGATE_GOOGLE_CLIENT_ID` and
`MAILGATE_GOOGLE_CLIENT_SECRET_FILE=/run/mailgate/google-secret`.

## Updates

Pull, build the image again, `docker compose up -d`. The database is
migrated on start.
