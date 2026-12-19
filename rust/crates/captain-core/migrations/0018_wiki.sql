-- The wiki and artifacts (§5.6). Rust only, like 0017.
CREATE TABLE wiki_pages (
  id TEXT PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  title TEXT NOT NULL,
  kind TEXT NOT NULL
    CHECK (kind IN ('spec', 'plan', 'decision', 'evidence', 'research', 'digest', 'design')),
  author TEXT NOT NULL,
  labels TEXT NOT NULL DEFAULT '[]',
  body TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'current' CHECK (state IN ('current', 'superseded')),
  superseded_by TEXT REFERENCES wiki_pages(id),
  superseded_reason TEXT,
  version INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX wiki_pages_updated ON wiki_pages(updated_at);

-- Trigram tokens: substring search in any language (unicode61 reads a Chinese sentence as one
-- token). Not an external-content table: that keys on rowid, which VACUUM may renumber when the
-- primary key is TEXT. Superseded pages stay in it: they remain searchable.
CREATE VIRTUAL TABLE wiki_fts USING fts5(page_id UNINDEXED, title, body, tokenize = 'trigram');
CREATE TRIGGER wiki_fts_insert AFTER INSERT ON wiki_pages BEGIN
  INSERT INTO wiki_fts (page_id, title, body) VALUES (new.id, new.title, new.body);
END;
CREATE TRIGGER wiki_fts_update AFTER UPDATE OF title, body ON wiki_pages BEGIN
  DELETE FROM wiki_fts WHERE page_id = old.id;
  INSERT INTO wiki_fts (page_id, title, body) VALUES (new.id, new.title, new.body);
END;
CREATE TRIGGER wiki_fts_delete AFTER DELETE ON wiki_pages BEGIN
  DELETE FROM wiki_fts WHERE page_id = old.id;
END;

-- What tasks produced. task_id is a column, not a link row: every artifact has exactly one task,
-- and deleting the task deletes its artifacts (§5.9).
CREATE TABLE artifacts (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL CHECK (kind IN ('pr', 'plan', 'report', 'wiki', 'evidence')),
  ref TEXT NOT NULL,
  title TEXT,
  state TEXT NOT NULL DEFAULT 'final' CHECK (state IN ('draft', 'final')),
  task_id TEXT NOT NULL,
  created_by TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX artifacts_task ON artifacts(task_id);

-- Two-way links between tasks, pages and artifacts. No foreign keys: a page's link to a deleted
-- task stays, shown as "deleted task t_… (title)" from task_title.
CREATE TABLE links (
  src_kind TEXT NOT NULL CHECK (src_kind IN ('task', 'wiki', 'artifact')),
  src_id TEXT NOT NULL,
  dst_kind TEXT NOT NULL CHECK (dst_kind IN ('task', 'wiki', 'artifact')),
  dst_id TEXT NOT NULL,
  role TEXT NOT NULL CHECK (role IN ('source', 'uses', 'supersedes')),
  task_title TEXT,
  created_at TEXT NOT NULL,
  PRIMARY KEY (src_kind, src_id, dst_kind, dst_id, role)
);
CREATE INDEX links_dst ON links(dst_kind, dst_id);
