-- Profile and personal settings.
ALTER TABLE users ADD COLUMN fake_email   TEXT    NOT NULL DEFAULT ''; -- shown to everybody
ALTER TABLE users ADD COLUMN icq          TEXT    NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN aim          TEXT    NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN yim          TEXT    NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN msnm         TEXT    NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN location     TEXT    NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN occupation   TEXT    NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN interests    TEXT    NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN signature    TEXT    NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN bio          TEXT    NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN avatar       TEXT    NOT NULL DEFAULT ''; -- gallery file, or 'upload:<time>'
ALTER TABLE users ADD COLUMN newsletter   BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN show_email   BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN hide_online  BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN broadcast    BOOLEAN NOT NULL DEFAULT 1;  -- wants to see public messages
ALTER TABLE users ADD COLUMN news_num     INTEGER NOT NULL DEFAULT 10;
-- 0 good, 1 regular (watched), 2 bad (comments wait for approval), 3 devil (comments are dropped)
ALTER TABLE users ADD COLUMN karma        INTEGER NOT NULL DEFAULT 0 CHECK (karma BETWEEN 0 AND 3);
ALTER TABLE users ADD COLUMN last_ip      TEXT    NOT NULL DEFAULT '';
-- Forum
ALTER TABLE users ADD COLUMN notify_reply BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN notify_pm    BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN popup_pm     BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN attach_sig   BOOLEAN NOT NULL DEFAULT 1;
ALTER TABLE users ADD COLUMN allow_bbcode BOOLEAN NOT NULL DEFAULT 1;
ALTER TABLE users ADD COLUMN allow_html   BOOLEAN NOT NULL DEFAULT 1;
ALTER TABLE users ADD COLUMN allow_smile  BOOLEAN NOT NULL DEFAULT 1;
ALTER TABLE users ADD COLUMN timezone     INTEGER NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN date_format  TEXT    NOT NULL DEFAULT 'D M d, Y g:i a';
-- Comments
ALTER TABLE users ADD COLUMN comment_mode  TEXT    NOT NULL DEFAULT 'thread';
ALTER TABLE users ADD COLUMN comment_order INTEGER NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN threshold     INTEGER NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN hide_scores   BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN comment_max   INTEGER NOT NULL DEFAULT 4096;

CREATE INDEX users_email ON users(email);

-- Uploaded avatars live here, so the database stays the only file to back up.
CREATE TABLE avatars (
  user_id INTEGER PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  mime    TEXT    NOT NULL,
  image   BLOB    NOT NULL
);

-- Registrations. Until `mailed` is set the visitor is still on the confirmation page and the
-- nickname is not taken; afterwards the token in the e-mail turns the row into a member.
CREATE TABLE pending_users (
  id            INTEGER PRIMARY KEY NOT NULL,
  username      TEXT    NOT NULL COLLATE NOCASE,
  email         TEXT    NOT NULL COLLATE NOCASE,
  password_hash TEXT    NOT NULL,             -- empty: generate one and send it along
  token_hash    TEXT    NOT NULL UNIQUE,
  mailed        BOOLEAN NOT NULL DEFAULT 0,
  created_at    INTEGER NOT NULL
);
CREATE UNIQUE INDEX pending_name ON pending_users(username) WHERE mailed;

CREATE TABLE password_codes (
  user_id    INTEGER PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  code_hash  TEXT    NOT NULL,
  created_at INTEGER NOT NULL
);

-- Points a member earns per activity. Activities are listed in src/members.rs.
CREATE TABLE activity_points (activity TEXT PRIMARY KEY NOT NULL, points INTEGER NOT NULL);

CREATE TABLE broadcasts (
  id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  message    TEXT    NOT NULL,
  created_at INTEGER NOT NULL
);
ALTER TABLE online ADD COLUMN broadcast_seen INTEGER NOT NULL DEFAULT 0;
