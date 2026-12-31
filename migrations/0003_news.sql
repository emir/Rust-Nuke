CREATE TABLE topics (
  id    INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  name  TEXT    NOT NULL UNIQUE COLLATE NOCASE,
  title TEXT    NOT NULL,
  image TEXT    NOT NULL                     -- file in static/images/topics, or 'upload:<time>'
);
CREATE TABLE topic_images (
  topic_id INTEGER PRIMARY KEY NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
  mime     TEXT    NOT NULL,
  image    BLOB    NOT NULL
);
CREATE TABLE topic_links (
  id       INTEGER PRIMARY KEY NOT NULL,
  topic_id INTEGER NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
  name     TEXT    NOT NULL,
  url      TEXT    NOT NULL
);

-- Stories without a category are ordinary "Articles".
CREATE TABLE categories (
  id    INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  title TEXT    NOT NULL UNIQUE COLLATE NOCASE
);

-- Names are kept next to the ids: they stay when the account is gone.
CREATE TABLE stories (
  id            INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  topic_id      INTEGER NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
  category_id   INTEGER REFERENCES categories(id) ON DELETE CASCADE,
  admin_id      INTEGER REFERENCES users(id) ON DELETE SET NULL,
  admin         TEXT    NOT NULL,            -- who published it
  author_id     INTEGER REFERENCES users(id) ON DELETE SET NULL,
  author        TEXT    NOT NULL,            -- who sent it; empty: a guest
  title         TEXT    NOT NULL,
  intro         TEXT    NOT NULL,
  body          TEXT    NOT NULL,
  notes         TEXT    NOT NULL DEFAULT '',
  on_home       BOOLEAN NOT NULL DEFAULT 1,
  comments_open BOOLEAN NOT NULL DEFAULT 1,
  live          BOOLEAN NOT NULL DEFAULT 1,  -- 0: waits until published_at
  published_at  INTEGER NOT NULL,
  reads         INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX stories_date ON stories(published_at DESC);
CREATE INDEX stories_topic ON stories(topic_id);
CREATE INDEX stories_category ON stories(category_id);
CREATE INDEX stories_author ON stories(author_id);

CREATE TABLE story_topics (                  -- associated topics
  story_id INTEGER NOT NULL REFERENCES stories(id) ON DELETE CASCADE,
  topic_id INTEGER NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
  PRIMARY KEY (story_id, topic_id)
) WITHOUT ROWID;

CREATE TABLE story_votes (
  id         INTEGER PRIMARY KEY NOT NULL,
  story_id   INTEGER NOT NULL REFERENCES stories(id) ON DELETE CASCADE,
  user_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
  ip         TEXT    NOT NULL,
  score      INTEGER NOT NULL CHECK (score BETWEEN 1 AND 5),
  created_at INTEGER NOT NULL
);
CREATE INDEX story_votes_story ON story_votes(story_id);

CREATE TABLE submissions (                   -- stories sent by visitors
  id         INTEGER PRIMARY KEY NOT NULL,
  user_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
  name       TEXT    NOT NULL,               -- empty: a guest
  topic_id   INTEGER REFERENCES topics(id) ON DELETE SET NULL,
  title      TEXT    NOT NULL,
  intro      TEXT    NOT NULL,
  body       TEXT    NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE TABLE polls (
  id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  title      TEXT    NOT NULL,
  story_id   INTEGER UNIQUE REFERENCES stories(id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL
);
CREATE TABLE poll_options (
  poll_id INTEGER NOT NULL REFERENCES polls(id) ON DELETE CASCADE,
  number  INTEGER NOT NULL CHECK (number BETWEEN 1 AND 12),
  text    TEXT    NOT NULL,
  PRIMARY KEY (poll_id, number)
) WITHOUT ROWID;
CREATE TABLE poll_votes (
  id         INTEGER PRIMARY KEY NOT NULL,
  poll_id    INTEGER NOT NULL,
  number     INTEGER NOT NULL,
  user_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
  ip         TEXT    NOT NULL,
  created_at INTEGER NOT NULL,
  FOREIGN KEY (poll_id, number) REFERENCES poll_options(poll_id, number) ON DELETE CASCADE
);
CREATE INDEX poll_votes_poll ON poll_votes(poll_id, number);

-- Comments of every module. Exactly one of the owners is set.
CREATE TABLE comments (
  id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  story_id   INTEGER REFERENCES stories(id) ON DELETE CASCADE,
  poll_id    INTEGER REFERENCES polls(id) ON DELETE CASCADE,
  parent_id  INTEGER REFERENCES comments(id) ON DELETE CASCADE,
  user_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
  name       TEXT    NOT NULL,               -- empty: anonymous
  ip         TEXT    NOT NULL,
  subject    TEXT    NOT NULL,
  body       TEXT    NOT NULL,
  score      INTEGER NOT NULL DEFAULT 0 CHECK (score BETWEEN -1 AND 5),
  reason     INTEGER NOT NULL DEFAULT 0,
  approved   BOOLEAN NOT NULL DEFAULT 1,     -- 0: waits for an administrator
  created_at INTEGER NOT NULL,
  CHECK ((story_id IS NULL) <> (poll_id IS NULL))
);
CREATE INDEX comments_story ON comments(story_id);
CREATE INDEX comments_poll ON comments(poll_id);
CREATE INDEX comments_parent ON comments(parent_id);
CREATE INDEX comments_user ON comments(user_id);
CREATE TABLE comment_moderations (           -- everybody judges a comment once
  comment_id INTEGER NOT NULL REFERENCES comments(id) ON DELETE CASCADE,
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  PRIMARY KEY (comment_id, user_id)
) WITHOUT ROWID;

INSERT INTO topics (name, title, image) VALUES ('rustnuke', 'Rust-Nuke', 'AllTopics.gif');
INSERT INTO polls (title, created_at) VALUES ('What do you think about this site?', unixepoch());
INSERT INTO poll_options (poll_id, number, text)
  SELECT id, column1, column2 FROM polls,
    (VALUES (1, 'Ummmm, not bad'), (2, 'Cool'), (3, 'Terrific'), (4, 'The best one!'), (5, 'What the hell is this?'));
INSERT INTO blocks (kind, file, title, position, weight, active, audience) VALUES ('file', 'survey', 'Survey', 'right', 4, 1, 'all');
