# Rust-Nuke

The classic PHP-Nuke 7.9 portal, reimagined in today's Rust. One program, one data file.

**Work in progress.** Working now: page layout and blocks, module access rules, and the administration
of preferences, modules, blocks, headlines, messages and administrators. The modules themselves (news,
members, forum, downloads...) come next; see [PLAN.md](PLAN.md).

## Run it

    docker compose up -d

Open <http://localhost:8080/admin> **right away** and create the Super User: until that is done, whoever
opens the page first can do it.

Without Docker, with a current Rust toolchain: `cargo run --release`.

| Variable | Default | |
|---|---|---|
| `RUSTNUKE_ADDR` | `127.0.0.1:8080` | Address to listen on |
| `RUSTNUKE_DATA` | `data` | Folder of `rustnuke.db`, the only file to back up |
| `RUSTNUKE_TRUST_PROXY` | `0` | `1` behind a reverse proxy that sets `X-Forwarded-For` and `X-Forwarded-Proto` |

For HTTPS, put any reverse proxy in front and let it pass the `Host` header on.

## Work on it

SQL is checked while compiling, against the saved answers in `.sqlx`. To change a query or the schema:

    sqlite3 dev.db < migrations/0001_core.sql      # and any later migrations, in order
    echo 'DATABASE_URL=sqlite:dev.db' > .env
    rm -rf .sqlx && mkdir .sqlx && touch src/lib.rs && SQLX_OFFLINE_DIR=$PWD/.sqlx cargo check

- `cargo test` drives the whole site, each test with its own empty database.
- `frontend/` holds the page designs; `static/theme.css` is their stylesheet. Only classes in it (or in
  `static/app.css`) work.
- Texts are in English and translatable; see [locales/README.md](locales/README.md).
