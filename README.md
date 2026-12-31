# Rust-Nuke

The classic PHP-Nuke 7.9 portal, reimagined in today's Rust. One program, one data file.

Page layout with blocks, module access rules, membership (registration, profiles, points, groups,
subscriptions, karma), news with topics, submissions, archive and comments, surveys, forums in the style of
phpBB 2 with private messages and usergroups, downloads, web links, reviews, content pages, encyclopedias,
FAQ, journals, search, Top 10, members list, statistics, feedback, advertising with banners and client
accounts, newsletter, IP bans, referers, backup and optimization, and the administration of all that.

## Screenshots

| Home page | Forums |
| --- | --- |
| [![Home page with news, blocks and a survey](docs/screenshots/home.png)](docs/screenshots/home.png) | [![Forum index](docs/screenshots/forums.png)](docs/screenshots/forums.png) |
| **Forum topic** | **Administration** |
| [![Forum topic with avatars and a quote](docs/screenshots/topic.png)](docs/screenshots/topic.png) | [![Administration menu](docs/screenshots/admin.png)](docs/screenshots/admin.png) |

## Install

You need Docker with Compose. The first start builds the program, which takes a few minutes.

    cp .env.example .env
    docker compose up -d

Then, in this order:

1. Open <http://localhost:8080/admin> **right away** and create the Super User. Until that is done, whoever
   opens the page first can do it: on a public server, let the site be reachable only afterwards.
2. In *Administration → Preferences* set the site's name, its address and the administrator's e-mail, which is
   the sender of all mails.
3. Set up a mail server (see below). Registration needs it.
4. The modules Forums, Content, Encyclopedia, Reviews and Members List are switched off at first. For the forums, create a category
   and a forum in *Administration → Forums → Management*, then activate the module in *Modules*.

News can be read as RSS at `/backend.xml`. All times are UTC; in the forums every member has a time zone.

### Settings

They are in the file `.env`. After a change run `docker compose up -d` again.

| Variable | Default | |
|---|---|---|
| `RUSTNUKE_PORT` | `8080` | Port, or address and port, where Docker offers the site |
| `RUSTNUKE_TRUST_PROXY` | `0` | `1` behind a reverse proxy that sets `X-Forwarded-For` and `X-Forwarded-Proto` |
| `RUSTNUKE_SMTP` | | Mail server, such as `smtp://user:password@mail.example.com:587?tls=required` or `smtps://...:465` |

Without a mail server nothing is sent: mails are written to the `mail` folder next to the data file, where you
can read them:

    docker compose exec rust-nuke sh -c 'cat /data/mail/*'

### HTTPS

Put a reverse proxy in front and set in `.env`:

    RUSTNUKE_PORT=127.0.0.1:8080
    RUSTNUKE_TRUST_PROXY=1

Both matter: without the second line every visitor seems to come from the proxy, and one IP ban or too many
wrong passwords lock everybody out. Without the first, visitors can get around the proxy and make up their address.
The proxy has to pass on the `Host` header. [Caddy](https://caddyserver.com) does all of it by itself and
also gets the certificate; this is its whole `Caddyfile`:

    nuke.example.com {
        reverse_proxy 127.0.0.1:8080
    }

### Backup and restore

*Administration → Backup DB* downloads the whole site as one file. Keep it private: it holds the members'
addresses and password hashes. To put a backup back:

    docker compose stop
    docker compose run --rm -T rust-nuke sh -c 'cat > /data/new.db && rm -f /data/rustnuke.db-* && mv /data/new.db /data/rustnuke.db' < rustnuke-2026-12-31.db
    docker compose up -d

`docker compose down -v` deletes the site with all its data. Without `-v` the data stays.

### Update

Download a backup first, then get the new source and run:

    docker compose up -d --build

The data file is brought up to date at the start. An older version cannot open it afterwards.

### Without Docker

With a current Rust toolchain: `cargo build --release`, then start `target/release/rust-nuke`. It is one file with
everything in it. `RUSTNUKE_TRUST_PROXY` and `RUSTNUKE_SMTP` are environment variables here, and so are:

| Variable | Default | |
|---|---|---|
| `RUSTNUKE_ADDR` | `127.0.0.1:8080` | Address to listen on |
| `RUSTNUKE_DATA` | `data` | Folder of the data file `rustnuke.db` |

## Work on it

SQL is checked while compiling, against the saved answers in `.sqlx`. To change a query or the schema:

    sqlite3 dev.db < migrations/0001_core.sql      # and any later migrations, in order
    echo 'DATABASE_URL=sqlite:dev.db' >> .env
    rm -rf .sqlx && mkdir .sqlx && touch src/lib.rs && SQLX_OFFLINE_DIR=$PWD/.sqlx cargo check

- `cargo test` drives the whole site, each test with its own empty database.
- `frontend/` holds the page designs; `static/theme.css` is their stylesheet. Only classes in it (or in
  `static/app.css`) work. The forums have their own, `static/forums.css`.
- Texts are in English and translatable; see [locales/README.md](locales/README.md).

## Thanks and license

Rust-Nuke follows PHP-Nuke 7.9 by Francisco Burzi, with forums in the style of phpBB 2 by the phpBB Group. The
program is written from scratch; most icons, avatars, smilies and theme pictures in `static/` and many of the
texts come from those two projects, which are under the GNU General Public License as well. Thank you!

Rust-Nuke is free software: you can redistribute it and/or modify it under the terms of the GNU General Public
License as published by the Free Software Foundation, either version 2 of the License, or (at your option) any
later version. It comes without any warranty. See [LICENSE](LICENSE).
