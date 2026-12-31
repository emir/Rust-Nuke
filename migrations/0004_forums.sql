-- Forums, polls in topics, usergroups, private messages.
CREATE TABLE forum_categories (
  id       INTEGER PRIMARY KEY NOT NULL,
  title    TEXT    NOT NULL,
  position INTEGER NOT NULL
);

CREATE TABLE forums (
  id          INTEGER PRIMARY KEY NOT NULL,
  category_id INTEGER NOT NULL REFERENCES forum_categories(id),
  name        TEXT    NOT NULL,
  description TEXT    NOT NULL DEFAULT '',
  position    INTEGER NOT NULL,
  locked      BOOLEAN NOT NULL DEFAULT 0,
  -- Who may do what, one digit per action (see src/forums/rights.rs):
  -- 0 everybody, 1 members, 2 those given access, 3 moderators, 4 administrators
  levels      TEXT    NOT NULL CHECK (length(levels) = 10),
  prune       BOOLEAN NOT NULL DEFAULT 0,
  prune_days  INTEGER NOT NULL DEFAULT 7,      -- topics without a post for so long are removed
  prune_every INTEGER NOT NULL DEFAULT 1,      -- days
  pruned_at   INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX forums_place ON forums(category_id, position);

CREATE TABLE forum_topics (
  id         INTEGER PRIMARY KEY NOT NULL,
  forum_id   INTEGER NOT NULL REFERENCES forums(id) ON DELETE CASCADE,
  title      TEXT    NOT NULL,
  kind       INTEGER NOT NULL DEFAULT 0 CHECK (kind BETWEEN 0 AND 2),  -- normal, sticky, announcement
  locked     BOOLEAN NOT NULL DEFAULT 0,
  views      INTEGER NOT NULL DEFAULT 0,
  moved_to   INTEGER REFERENCES forum_topics(id) ON DELETE CASCADE,    -- only a sign to the topic's new place
  -- Follow from the posts, see sync() in src/forums/mod.rs
  replies    INTEGER NOT NULL DEFAULT 0,
  first_post INTEGER,
  last_post  INTEGER,
  last_at    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX forum_topics_list ON forum_topics(forum_id, kind, last_at);
CREATE INDEX forum_topics_moved ON forum_topics(moved_to) WHERE moved_to IS NOT NULL;

CREATE TABLE forum_posts (
  id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  topic_id   INTEGER NOT NULL REFERENCES forum_topics(id) ON DELETE CASCADE,
  user_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
  name       TEXT    NOT NULL DEFAULT '',       -- guests and members who are gone
  ip         TEXT    NOT NULL,
  subject    TEXT    NOT NULL,
  body       TEXT    NOT NULL,
  html       BOOLEAN NOT NULL,
  bbcode     BOOLEAN NOT NULL,
  smilies    BOOLEAN NOT NULL,
  signature  BOOLEAN NOT NULL,
  created_at INTEGER NOT NULL,
  edited_at  INTEGER,
  edits      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX forum_posts_topic ON forum_posts(topic_id, id);
CREATE INDEX forum_posts_user ON forum_posts(user_id, id);
CREATE INDEX forum_posts_ip ON forum_posts(ip);

CREATE VIRTUAL TABLE forum_search USING fts5(subject, body, content='forum_posts', content_rowid='id', tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER forum_posts_added AFTER INSERT ON forum_posts BEGIN
  INSERT INTO forum_search (rowid, subject, body) VALUES (new.id, new.subject, new.body);
END;
CREATE TRIGGER forum_posts_removed AFTER DELETE ON forum_posts BEGIN
  INSERT INTO forum_search (forum_search, rowid, subject, body) VALUES ('delete', old.id, old.subject, old.body);
END;
CREATE TRIGGER forum_posts_changed AFTER UPDATE OF subject, body ON forum_posts BEGIN
  INSERT INTO forum_search (forum_search, rowid, subject, body) VALUES ('delete', old.id, old.subject, old.body);
  INSERT INTO forum_search (rowid, subject, body) VALUES (new.id, new.subject, new.body);
END;

CREATE TABLE forum_polls (
  topic_id INTEGER PRIMARY KEY NOT NULL REFERENCES forum_topics(id) ON DELETE CASCADE,
  question TEXT    NOT NULL,
  started  INTEGER NOT NULL,
  days     INTEGER NOT NULL DEFAULT 0           -- 0 = never ends
);
CREATE TABLE forum_poll_options (
  id       INTEGER PRIMARY KEY NOT NULL,
  topic_id INTEGER NOT NULL REFERENCES forum_polls(topic_id) ON DELETE CASCADE,
  text     TEXT    NOT NULL,
  votes    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX forum_poll_options_topic ON forum_poll_options(topic_id);
CREATE TABLE forum_poll_votes (
  topic_id INTEGER NOT NULL REFERENCES forum_polls(topic_id) ON DELETE CASCADE,
  voter    TEXT    NOT NULL,                    -- user id, or IP address for guests
  PRIMARY KEY (topic_id, voter)
) WITHOUT ROWID;

-- Mails about replies. After one mail the next is only sent once the member came back.
CREATE TABLE forum_watches (
  topic_id INTEGER NOT NULL REFERENCES forum_topics(id) ON DELETE CASCADE,
  user_id  INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  mailed   BOOLEAN NOT NULL DEFAULT 0,
  PRIMARY KEY (topic_id, user_id)
) WITHOUT ROWID;
CREATE INDEX forum_watches_user ON forum_watches(user_id);

-- What a member has read: single topics, and everything up to some time in a forum.
CREATE TABLE forum_reads (
  user_id  INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  topic_id INTEGER NOT NULL REFERENCES forum_topics(id) ON DELETE CASCADE,
  read_at  INTEGER NOT NULL,
  PRIMARY KEY (user_id, topic_id)
) WITHOUT ROWID;
CREATE INDEX forum_reads_topic ON forum_reads(topic_id);
CREATE TABLE forum_marks (
  user_id  INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  forum_id INTEGER NOT NULL REFERENCES forums(id) ON DELETE CASCADE,
  read_at  INTEGER NOT NULL,
  PRIMARY KEY (user_id, forum_id)
) WITHOUT ROWID;
CREATE INDEX forum_marks_forum ON forum_marks(forum_id);

-- Usergroups. Not the groups reached with points: people join these.
CREATE TABLE usergroups (
  id           INTEGER PRIMARY KEY NOT NULL,
  name         TEXT    NOT NULL,
  description  TEXT    NOT NULL DEFAULT '',
  kind         INTEGER NOT NULL DEFAULT 0 CHECK (kind BETWEEN 0 AND 2), -- open, closed, hidden
  moderator_id INTEGER REFERENCES users(id) ON DELETE SET NULL
);
CREATE INDEX usergroups_moderator ON usergroups(moderator_id);
CREATE TABLE usergroup_members (
  group_id INTEGER NOT NULL REFERENCES usergroups(id) ON DELETE CASCADE,
  user_id  INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  pending  BOOLEAN NOT NULL DEFAULT 0,
  PRIMARY KEY (group_id, user_id)
) WITHOUT ROWID;
CREATE INDEX usergroup_members_user ON usergroup_members(user_id);

-- Access given to one usergroup or one member. `allowed` has one bit per action.
CREATE TABLE forum_access (
  forum_id  INTEGER NOT NULL REFERENCES forums(id) ON DELETE CASCADE,
  group_id  INTEGER REFERENCES usergroups(id) ON DELETE CASCADE,
  user_id   INTEGER REFERENCES users(id) ON DELETE CASCADE,
  allowed   INTEGER NOT NULL DEFAULT 0,
  moderator BOOLEAN NOT NULL DEFAULT 0,
  CHECK ((group_id IS NULL) <> (user_id IS NULL))
);
CREATE UNIQUE INDEX forum_access_group ON forum_access(group_id, forum_id) WHERE group_id IS NOT NULL;
CREATE UNIQUE INDEX forum_access_user ON forum_access(user_id, forum_id) WHERE user_id IS NOT NULL;
CREATE INDEX forum_access_forum ON forum_access(forum_id);

CREATE TABLE forum_ranks (
  id        INTEGER PRIMARY KEY NOT NULL,
  title     TEXT    NOT NULL,
  min_posts INTEGER NOT NULL DEFAULT 0,
  special   BOOLEAN NOT NULL DEFAULT 0,         -- given by an administrator, not by the number of posts
  image     TEXT    NOT NULL DEFAULT ''          -- file that comes with the program, or 'upload:<id>'
);
CREATE TABLE forum_smilies (
  id      INTEGER PRIMARY KEY NOT NULL,
  code    TEXT    NOT NULL UNIQUE,
  image   TEXT    NOT NULL,
  emotion TEXT    NOT NULL
);
-- Pictures an administrator added for ranks and smilies.
CREATE TABLE forum_images (id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, name TEXT NOT NULL, mime TEXT NOT NULL, image BLOB NOT NULL);
CREATE TABLE forum_words (id INTEGER PRIMARY KEY NOT NULL, word TEXT NOT NULL, replacement TEXT NOT NULL);
CREATE TABLE forum_disallowed (id INTEGER PRIMARY KEY NOT NULL, name TEXT NOT NULL COLLATE NOCASE UNIQUE);
CREATE TABLE forum_bans (
  id      INTEGER PRIMARY KEY NOT NULL,
  user_id INTEGER UNIQUE REFERENCES users(id) ON DELETE CASCADE,
  ip      TEXT    UNIQUE,                       -- may contain *
  email   TEXT    UNIQUE COLLATE NOCASE,        -- may contain *
  CHECK ((user_id IS NOT NULL) + (ip IS NOT NULL) + (email IS NOT NULL) = 1)
);

ALTER TABLE users ADD COLUMN rank_id     INTEGER REFERENCES forum_ranks(id) ON DELETE SET NULL;
ALTER TABLE users ADD COLUMN allow_pm    BOOLEAN NOT NULL DEFAULT 1;
ALTER TABLE users ADD COLUMN forum_seen  INTEGER NOT NULL DEFAULT 0;   -- last page opened in the forums
ALTER TABLE users ADD COLUMN forum_visit INTEGER NOT NULL DEFAULT 0;   -- end of the visit before this one
ALTER TABLE users ADD COLUMN forum_read  INTEGER NOT NULL DEFAULT 0;   -- "Mark all forums read"

-- Where in the forums somebody is, for "Who is Online".
ALTER TABLE online ADD COLUMN forum_seen  INTEGER NOT NULL DEFAULT 0;
ALTER TABLE online ADD COLUMN forum_place TEXT    NOT NULL DEFAULT '';
ALTER TABLE online ADD COLUMN forum_id    INTEGER;
ALTER TABLE online ADD COLUMN forum_from  INTEGER NOT NULL DEFAULT 0;   -- start of this visit
ALTER TABLE online ADD COLUMN forum_ip    TEXT    NOT NULL DEFAULT '';

-- Each side has its own copy. A message not read yet exists once, in the inbox of its receiver;
-- the sender sees it as "Outbox" and gets a copy in the Sentbox when it is read.
CREATE TABLE private_messages (
  id           INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
  owner_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  box          TEXT    NOT NULL CHECK (box IN ('inbox','sentbox','savebox')),
  sender_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
  receiver_id  INTEGER REFERENCES users(id) ON DELETE SET NULL,
  sender       TEXT    NOT NULL,
  receiver     TEXT    NOT NULL,
  subject      TEXT    NOT NULL,
  body         TEXT    NOT NULL,
  html         BOOLEAN NOT NULL,
  bbcode       BOOLEAN NOT NULL,
  smilies      BOOLEAN NOT NULL,
  signature    BOOLEAN NOT NULL,
  unread       BOOLEAN NOT NULL DEFAULT 0,
  announced    BOOLEAN NOT NULL DEFAULT 0,      -- the pop-up window was shown
  created_at   INTEGER NOT NULL
);
CREATE INDEX private_messages_box ON private_messages(owner_id, box, created_at);
CREATE INDEX private_messages_sender ON private_messages(sender_id, created_at);
CREATE INDEX private_messages_receiver ON private_messages(receiver_id);

-- Posts and messages stay when their writer leaves, under the old name.
CREATE TRIGGER forum_posts_writer_gone BEFORE DELETE ON users BEGIN
  UPDATE forum_posts SET name = old.username WHERE user_id = old.id;
END;

INSERT INTO forum_ranks (title, min_posts, special, image) VALUES
  ('Site Admin', 0, 1, '6stars.gif'),
  ('Newbie', 0, 0, '1star.gif');
INSERT INTO forum_smilies (code, image, emotion) VALUES
  (':D', 'icon_biggrin.gif', 'Very Happy'),
  (':-D', 'icon_biggrin.gif', 'Very Happy'),
  (':grin:', 'icon_biggrin.gif', 'Very Happy'),
  (':)', 'icon_smile.gif', 'Smile'),
  (':-)', 'icon_smile.gif', 'Smile'),
  (':smile:', 'icon_smile.gif', 'Smile'),
  (':(', 'icon_sad.gif', 'Sad'),
  (':-(', 'icon_sad.gif', 'Sad'),
  (':sad:', 'icon_sad.gif', 'Sad'),
  (':o', 'icon_surprised.gif', 'Surprised'),
  (':-o', 'icon_surprised.gif', 'Surprised'),
  (':eek:', 'icon_surprised.gif', 'Surprised'),
  ('8O', 'icon_eek.gif', 'Shocked'),
  ('8-O', 'icon_eek.gif', 'Shocked'),
  (':shock:', 'icon_eek.gif', 'Shocked'),
  (':?', 'icon_confused.gif', 'Confused'),
  (':-?', 'icon_confused.gif', 'Confused'),
  (':???:', 'icon_confused.gif', 'Confused'),
  ('8)', 'icon_cool.gif', 'Cool'),
  ('8-)', 'icon_cool.gif', 'Cool'),
  (':cool:', 'icon_cool.gif', 'Cool'),
  (':lol:', 'icon_lol.gif', 'Laughing'),
  (':x', 'icon_mad.gif', 'Mad'),
  (':-x', 'icon_mad.gif', 'Mad'),
  (':mad:', 'icon_mad.gif', 'Mad'),
  (':P', 'icon_razz.gif', 'Razz'),
  (':-P', 'icon_razz.gif', 'Razz'),
  (':razz:', 'icon_razz.gif', 'Razz'),
  (':oops:', 'icon_redface.gif', 'Embarassed'),
  (':cry:', 'icon_cry.gif', 'Crying or Very sad'),
  (':evil:', 'icon_evil.gif', 'Evil or Very Mad'),
  (':twisted:', 'icon_twisted.gif', 'Twisted Evil'),
  (':roll:', 'icon_rolleyes.gif', 'Rolling Eyes'),
  (':wink:', 'icon_wink.gif', 'Wink'),
  (';)', 'icon_wink.gif', 'Wink'),
  (';-)', 'icon_wink.gif', 'Wink'),
  (':!:', 'icon_exclaim.gif', 'Exclamation'),
  (':?:', 'icon_question.gif', 'Question'),
  (':idea:', 'icon_idea.gif', 'Idea'),
  (':arrow:', 'icon_arrow.gif', 'Arrow'),
  (':|', 'icon_neutral.gif', 'Neutral'),
  (':-|', 'icon_neutral.gif', 'Neutral'),
  (':neutral:', 'icon_neutral.gif', 'Neutral'),
  (':mrgreen:', 'icon_mrgreen.gif', 'Mr. Green');
