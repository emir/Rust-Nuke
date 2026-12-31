-- Downloads and Web Links are one catalog, told apart by `kind`.
CREATE TABLE catalog_categories (
  id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  kind        TEXT    NOT NULL CHECK (kind IN ('downloads', 'links')),
  parent_id   INTEGER REFERENCES catalog_categories(id) ON DELETE CASCADE,
  title       TEXT    NOT NULL,
  description TEXT    NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX catalog_categories_title ON catalog_categories(kind, COALESCE(parent_id, 0), title COLLATE NOCASE);
CREATE INDEX catalog_categories_parent ON catalog_categories(parent_id);

CREATE TABLE catalog_items (
  id           INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  kind         TEXT    NOT NULL CHECK (kind IN ('downloads', 'links')),
  category_id  INTEGER NOT NULL REFERENCES catalog_categories(id) ON DELETE CASCADE,
  title        TEXT    NOT NULL,
  url          TEXT    NOT NULL,
  description  TEXT    NOT NULL,
  author       TEXT    NOT NULL DEFAULT '',
  email        TEXT    NOT NULL DEFAULT '',
  file_size    INTEGER NOT NULL DEFAULT 0,   -- bytes; this and the next two: only downloads
  version      TEXT    NOT NULL DEFAULT '',
  homepage     TEXT    NOT NULL DEFAULT '',
  submitter_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
  submitter    TEXT    NOT NULL DEFAULT '',  -- the name stays when the account is gone
  hits         INTEGER NOT NULL DEFAULT 0,
  rating       REAL    NOT NULL DEFAULT 0,   -- weighted average, kept up to date with the votes
  votes        INTEGER NOT NULL DEFAULT 0,
  comments     INTEGER NOT NULL DEFAULT 0,
  approved     BOOLEAN NOT NULL,             -- 0: sent by a member, waits for an administrator
  created_at   INTEGER NOT NULL
);
CREATE INDEX catalog_items_category ON catalog_items(category_id);
CREATE INDEX catalog_items_date ON catalog_items(kind, created_at);
CREATE INDEX catalog_items_url ON catalog_items(kind, url);
CREATE INDEX catalog_items_submitter ON catalog_items(submitter_id);

CREATE TABLE catalog_votes (
  id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  item_id    INTEGER NOT NULL REFERENCES catalog_items(id) ON DELETE CASCADE,
  voter      TEXT    NOT NULL CHECK (voter IN ('member', 'guest', 'outside')),  -- outside: a form on another site
  user_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
  name       TEXT    NOT NULL DEFAULT '',
  ip         TEXT    NOT NULL,
  rating     INTEGER NOT NULL CHECK (rating BETWEEN 1 AND 10),
  comment    TEXT    NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX catalog_votes_member ON catalog_votes(item_id, user_id) WHERE user_id IS NOT NULL;
CREATE INDEX catalog_votes_item ON catalog_votes(item_id);
CREATE INDEX catalog_votes_user ON catalog_votes(user_id);

CREATE TABLE catalog_editorials (
  item_id    INTEGER PRIMARY KEY NOT NULL REFERENCES catalog_items(id) ON DELETE CASCADE,
  admin      TEXT    NOT NULL,
  title      TEXT    NOT NULL,
  body       TEXT    NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE TABLE catalog_reports (               -- "this link is broken"
  item_id INTEGER NOT NULL REFERENCES catalog_items(id) ON DELETE CASCADE,
  user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  PRIMARY KEY (item_id, user_id)
) WITHOUT ROWID;

CREATE TABLE catalog_changes (               -- modifications proposed by members
  id          INTEGER PRIMARY KEY NOT NULL,
  item_id     INTEGER NOT NULL REFERENCES catalog_items(id) ON DELETE CASCADE,
  user_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  category_id INTEGER NOT NULL REFERENCES catalog_categories(id) ON DELETE CASCADE,
  title       TEXT    NOT NULL,
  url         TEXT    NOT NULL,
  description TEXT    NOT NULL,
  author      TEXT    NOT NULL,
  email       TEXT    NOT NULL,
  file_size   INTEGER NOT NULL,
  version     TEXT    NOT NULL,
  homepage    TEXT    NOT NULL
);
CREATE INDEX catalog_changes_item ON catalog_changes(item_id);

CREATE TABLE reviews (
  id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  title      TEXT    NOT NULL,
  body       TEXT    NOT NULL,
  reviewer   TEXT    NOT NULL,
  email      TEXT    NOT NULL,
  score      INTEGER NOT NULL CHECK (score BETWEEN 1 AND 10),
  url        TEXT    NOT NULL DEFAULT '',
  url_title  TEXT    NOT NULL DEFAULT '',
  hits       INTEGER NOT NULL DEFAULT 0,
  approved   BOOLEAN NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE TABLE review_covers (
  review_id INTEGER PRIMARY KEY NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
  mime      TEXT    NOT NULL,
  image     BLOB    NOT NULL,
  changed_at INTEGER NOT NULL
);
CREATE INDEX reviews_title ON reviews(title COLLATE NOCASE);
-- Unlike `comments`: no answers and no subjects, but a score for the product.
CREATE TABLE review_comments (
  id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  review_id  INTEGER NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
  user_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
  name       TEXT    NOT NULL,               -- empty: anonymous
  ip         TEXT    NOT NULL,
  body       TEXT    NOT NULL,
  score      INTEGER NOT NULL CHECK (score BETWEEN 1 AND 10),
  approved   BOOLEAN NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL
);
CREATE INDEX review_comments_review ON review_comments(review_id);
CREATE INDEX review_comments_user ON review_comments(user_id);

CREATE TABLE page_categories (
  id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  title       TEXT    NOT NULL,
  description TEXT    NOT NULL DEFAULT ''
);
CREATE TABLE pages (                         -- the Content module
  id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  category_id INTEGER REFERENCES page_categories(id) ON DELETE SET NULL,
  title       TEXT    NOT NULL,
  subtitle    TEXT    NOT NULL DEFAULT '',
  header      TEXT    NOT NULL DEFAULT '',
  body        TEXT    NOT NULL DEFAULT '',
  footer      TEXT    NOT NULL DEFAULT '',
  signature   TEXT    NOT NULL DEFAULT '',
  active      BOOLEAN NOT NULL DEFAULT 1,
  reads       INTEGER NOT NULL DEFAULT 0,
  created_at  INTEGER NOT NULL
);
CREATE INDEX pages_category ON pages(category_id);

CREATE TABLE encyclopedias (
  id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  title       TEXT    NOT NULL,
  description TEXT    NOT NULL DEFAULT '',
  active      BOOLEAN NOT NULL DEFAULT 1
);
CREATE TABLE encyclopedia_terms (
  id              INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  encyclopedia_id INTEGER NOT NULL REFERENCES encyclopedias(id) ON DELETE CASCADE,
  title           TEXT    NOT NULL,
  body            TEXT    NOT NULL,
  reads           INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX encyclopedia_terms_title ON encyclopedia_terms(encyclopedia_id, title COLLATE NOCASE);

CREATE TABLE faq_categories (
  id       INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  title    TEXT    NOT NULL
);
CREATE TABLE faq_questions (
  id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  category_id INTEGER NOT NULL REFERENCES faq_categories(id) ON DELETE CASCADE,
  question    TEXT    NOT NULL,
  answer      TEXT    NOT NULL
);
CREATE INDEX faq_questions_category ON faq_questions(category_id);

CREATE TABLE journal_entries (
  id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  title      TEXT    NOT NULL,
  body       TEXT    NOT NULL,
  mood       TEXT    NOT NULL DEFAULT '',    -- file in static/modules/Journal/images/moods
  public     BOOLEAN NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX journal_entries_user ON journal_entries(user_id);
CREATE TABLE journal_comments (
  id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  entry_id   INTEGER NOT NULL REFERENCES journal_entries(id) ON DELETE CASCADE,
  user_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
  name       TEXT    NOT NULL,
  body       TEXT    NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE INDEX journal_comments_entry ON journal_comments(entry_id);
CREATE INDEX journal_comments_user ON journal_comments(user_id);
