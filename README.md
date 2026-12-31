# Rust-Nuke

The classic PHP-Nuke 7.9 portal, reimagined in today's Rust. One program, one data file.

**Work in progress.** Working now: page layout and blocks, module access rules, membership (registration,
profiles, points, groups, subscriptions, karma), news with topics, submissions, archive and comments,
surveys, forums in the style of phpBB 2 with private messages and usergroups, downloads, web links, reviews,
content pages, encyclopedias, FAQ and journals, search, Top 10, members list, statistics, feedback,
advertising with banners and client accounts, newsletter, IP bans, referers, backup and optimization, and the
administration of all that. A last check of security and speed comes next; see [PLAN.md](PLAN.md).

## Run it

    docker compose up -d

Open <http://localhost:8080/admin> **right away** and create the Super User: until that is done, whoever
opens the page first can do it.

News can be read as RSS at `/backend.xml`. All times are UTC; in the forums every member has a time zone.

The forums are switched off at first. Create a category and a forum in *Administration → Forums →
Management*, then activate the module in *Modules*. Content, Encyclopedia and Reviews are switched off at first
as well.

Without Docker, with a current Rust toolchain: `cargo run --release`.

| Variable | Default | |
|---|---|---|
| `RUSTNUKE_ADDR` | `127.0.0.1:8080` | Address to listen on |
| `RUSTNUKE_DATA` | `data` | Folder of `rustnuke.db`, the only file to back up |
| `RUSTNUKE_TRUST_PROXY` | `0` | `1` behind a reverse proxy that sets `X-Forwarded-For` and `X-Forwarded-Proto` |
| `RUSTNUKE_SMTP` | | Mail server, such as `smtp://user:password@mail.example.com:587?tls=required` or `smtps://...:465` |

Registration needs e-mail. Set the site's address and the administrator's e-mail (the sender) in
*Preferences*. Without a mail server nothing is sent: mails are written to the `mail` folder next to the
data file, where you can read them:

    docker compose exec rust-nuke sh -c 'cat /data/mail/*'

**Backup:** *Administration → Backup DB* downloads the whole site as one file. Keep it private: it holds the
members' addresses and password hashes. To restore it, stop the site, put the file in the data folder as
`rustnuke.db`, delete `rustnuke.db-wal` and `rustnuke.db-shm` there, and start the site again.

For HTTPS, put any reverse proxy in front and let it pass the `Host` header on.

## Work on it

SQL is checked while compiling, against the saved answers in `.sqlx`. To change a query or the schema:

    sqlite3 dev.db < migrations/0001_core.sql      # and any later migrations, in order
    echo 'DATABASE_URL=sqlite:dev.db' > .env
    rm -rf .sqlx && mkdir .sqlx && touch src/lib.rs && SQLX_OFFLINE_DIR=$PWD/.sqlx cargo check

- `cargo test` drives the whole site, each test with its own empty database.
- `frontend/` holds the page designs; `static/theme.css` is their stylesheet. Only classes in it (or in
  `static/app.css`) work. The forums have their own, `static/forums.css`.
- Texts are in English and translatable; see [locales/README.md](locales/README.md).
