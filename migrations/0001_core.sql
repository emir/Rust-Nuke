-- One account table: administrators are members with a row in `admins`.
CREATE TABLE users (
  id            INTEGER PRIMARY KEY NOT NULL,
  username      TEXT    NOT NULL COLLATE NOCASE UNIQUE,
  email         TEXT    NOT NULL COLLATE NOCASE,
  name          TEXT    NOT NULL DEFAULT '',
  url           TEXT    NOT NULL DEFAULT '',
  password_hash TEXT    NOT NULL,
  points        INTEGER NOT NULL DEFAULT 0,
  custom_box    TEXT    NOT NULL DEFAULT '',
  custom_box_on BOOLEAN NOT NULL DEFAULT 0,
  created_at    INTEGER NOT NULL
);

CREATE TABLE admins (
  user_id  INTEGER PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  is_super BOOLEAN NOT NULL DEFAULT 0,
  is_owner BOOLEAN NOT NULL DEFAULT 0   -- the first Super User ("God"), can't be deleted
);
CREATE UNIQUE INDEX one_owner ON admins(is_owner) WHERE is_owner;

CREATE TABLE admin_modules (
  user_id INTEGER NOT NULL REFERENCES admins(user_id) ON DELETE CASCADE,
  module  TEXT    NOT NULL,
  PRIMARY KEY (user_id, module)
) WITHOUT ROWID;

-- Only the SHA-256 of the cookie is stored. admin_seen is set once the password was re-entered.
CREATE TABLE sessions (
  token_hash TEXT    PRIMARY KEY NOT NULL,
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  last_seen  INTEGER NOT NULL,
  admin_seen INTEGER
);
CREATE INDEX sessions_user ON sessions(user_id);

CREATE TABLE online (
  visitor   TEXT    PRIMARY KEY NOT NULL,   -- user id, or IP address for guests
  user_id   INTEGER REFERENCES users(id) ON DELETE CASCADE,
  last_seen INTEGER NOT NULL
);

CREATE TABLE settings (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);

CREATE TABLE groups (
  id          INTEGER PRIMARY KEY NOT NULL,
  name        TEXT    NOT NULL,
  description TEXT    NOT NULL DEFAULT '',
  points      INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE subscriptions (
  user_id    INTEGER PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  expires_at INTEGER NOT NULL
);

CREATE TABLE modules (
  name     TEXT    PRIMARY KEY NOT NULL,
  title    TEXT    NOT NULL,
  active   BOOLEAN NOT NULL,
  audience TEXT    NOT NULL CHECK (audience IN ('all','members','admins','subscribers')),
  in_menu  BOOLEAN NOT NULL DEFAULT 1,
  group_id INTEGER REFERENCES groups(id) ON DELETE SET NULL
);

CREATE TABLE blocks (
  id            INTEGER PRIMARY KEY NOT NULL,
  kind          TEXT    NOT NULL CHECK (kind IN ('system','file','html','rss')),
  file          TEXT    NOT NULL DEFAULT '',   -- built-in block name, for system and file blocks
  title         TEXT    NOT NULL,
  content       TEXT    NOT NULL DEFAULT '',
  url           TEXT    NOT NULL DEFAULT '',
  position      TEXT    NOT NULL CHECK (position IN ('left','up','down','right')),
  weight        INTEGER NOT NULL,
  active        BOOLEAN NOT NULL,
  audience      TEXT    NOT NULL DEFAULT 'all' CHECK (audience IN ('all','members','admins','guests')),
  subscribers   BOOLEAN NOT NULL DEFAULT 1,    -- also shown to subscribers?
  refresh       INTEGER NOT NULL DEFAULT 3600, -- RSS only, seconds
  fetched_at    INTEGER NOT NULL DEFAULT 0,
  expires_at    INTEGER,
  expire_delete BOOLEAN NOT NULL DEFAULT 0
);
CREATE INDEX blocks_place ON blocks(position, weight);

CREATE TABLE messages (
  id         INTEGER PRIMARY KEY NOT NULL,
  title      TEXT    NOT NULL,
  content    TEXT    NOT NULL,
  created_at INTEGER NOT NULL,
  lifetime   INTEGER NOT NULL DEFAULT 0,       -- seconds, 0 = unlimited
  active     BOOLEAN NOT NULL,
  audience   TEXT    NOT NULL CHECK (audience IN ('all','members','admins','guests','subscribers'))
);

CREATE TABLE headlines (
  id   INTEGER PRIMARY KEY NOT NULL,
  name TEXT    NOT NULL,
  url  TEXT    NOT NULL
);

INSERT INTO headlines (name, url) VALUES
  ('Rust Blog', 'https://blog.rust-lang.org/feed.xml'),
  ('This Week in Rust', 'https://this-week-in-rust.org/rss.xml'),
  ('PHP.net', 'https://www.php.net/news.rss');

INSERT INTO blocks (kind, file, title, position, weight, active, audience) VALUES
  ('file',   'modules',   'Modules',           'left',  1, 1, 'all'),
  ('system', 'admin',     'Administration',    'left',  2, 1, 'admins'),
  ('file',   'online',    'Who''s Online',     'left',  3, 1, 'all'),
  ('file',   'languages', 'Languages',         'left',  4, 1, 'all'),
  ('file',   'search',    'Search',            'left',  5, 0, 'all'),
  ('system', 'userbox',   'User''s Custom Box','right', 1, 1, 'members'),
  ('file',   'login',     'Login',             'right', 2, 1, 'guests');
INSERT INTO blocks (kind, title, content, position, weight, active) VALUES
  ('html', 'Information', '<div class="text-center">This site runs on <b>Rust-Nuke</b>, the classic portal rebuilt in Rust.</div>', 'right', 3, 1);

INSERT INTO messages (title, content, created_at, active, audience) VALUES
  ('Welcome to Rust-Nuke!', '<p>Congratulations! You now have a web portal installed. You can edit or change this message from the <a href="/admin">Administration</a> page.</p>
<p class="font-bold text-center mt-7">For security reasons the best idea is to create the Super User right NOW by clicking <a href="/admin">HERE</a></p>', unixepoch(), 1, 'all');
