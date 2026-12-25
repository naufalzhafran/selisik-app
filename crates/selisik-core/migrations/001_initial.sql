-- Times are UTC text. Booleans are 0 or 1.

CREATE TABLE setting (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL -- JSON
) STRICT, WITHOUT ROWID;

CREATE TABLE pin_lock (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  hash TEXT NOT NULL -- bcrypt
) STRICT;

CREATE TABLE connection_folder (
  id INTEGER PRIMARY KEY,
  parent_id INTEGER REFERENCES connection_folder (id) ON DELETE SET NULL,
  name TEXT NOT NULL,
  description TEXT,
  expanded INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;

CREATE TABLE connection (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  folder_id INTEGER REFERENCES connection_folder (id) ON DELETE SET NULL,
  position REAL NOT NULL DEFAULT 0,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,
  label_color TEXT NOT NULL DEFAULT 'default',
  host TEXT,
  port INTEGER,
  username TEXT,
  password TEXT, -- encrypted
  remember_password INTEGER NOT NULL DEFAULT 1,
  database TEXT,
  use_socket INTEGER NOT NULL DEFAULT 0,
  socket_path TEXT,
  ssl INTEGER NOT NULL DEFAULT 0,
  ssl_ca_file TEXT,
  ssl_cert_file TEXT,
  ssl_key_file TEXT,
  ssl_reject_unauthorized INTEGER NOT NULL DEFAULT 1,
  read_only INTEGER NOT NULL DEFAULT 0,
  options TEXT NOT NULL DEFAULT '{}', -- JSON
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;

-- Also holds connections that were used without being saved.
CREATE TABLE recent_connection (
  id INTEGER PRIMARY KEY,
  connection_id INTEGER UNIQUE REFERENCES connection (id) ON DELETE SET NULL,
  kind TEXT NOT NULL,
  host TEXT,
  port INTEGER,
  username TEXT,
  database TEXT,
  use_socket INTEGER NOT NULL DEFAULT 0,
  socket_path TEXT,
  ssl INTEGER NOT NULL DEFAULT 0,
  ssl_ca_file TEXT,
  ssl_cert_file TEXT,
  ssl_key_file TEXT,
  ssl_reject_unauthorized INTEGER NOT NULL DEFAULT 1,
  read_only INTEGER NOT NULL DEFAULT 0,
  options TEXT NOT NULL DEFAULT '{}', -- JSON
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;

CREATE TABLE pinned_connection (
  id INTEGER PRIMARY KEY,
  connection_id INTEGER NOT NULL REFERENCES connection (id) ON DELETE CASCADE,
  position REAL NOT NULL,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;

CREATE TABLE pinned_entity (
  id INTEGER PRIMARY KEY,
  connection_id INTEGER NOT NULL REFERENCES connection (id) ON DELETE CASCADE,
  database TEXT NOT NULL,
  schema TEXT,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,
  open INTEGER NOT NULL DEFAULT 0,
  position REAL NOT NULL,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;
CREATE INDEX pinned_entity_connection ON pinned_entity (connection_id);

CREATE TABLE hidden_entity (
  id INTEGER PRIMARY KEY,
  connection_id INTEGER NOT NULL REFERENCES connection (id) ON DELETE CASCADE,
  database TEXT NOT NULL,
  schema TEXT,
  name TEXT NOT NULL,
  kind TEXT NOT NULL
) STRICT;
CREATE INDEX hidden_entity_connection ON hidden_entity (connection_id);

CREATE TABLE hidden_schema (
  id INTEGER PRIMARY KEY,
  connection_id INTEGER NOT NULL REFERENCES connection (id) ON DELETE CASCADE,
  database TEXT NOT NULL,
  name TEXT NOT NULL
) STRICT;
CREATE INDEX hidden_schema_connection ON hidden_schema (connection_id);

CREATE TABLE query_folder (
  id INTEGER PRIMARY KEY,
  parent_id INTEGER REFERENCES query_folder (id) ON DELETE SET NULL,
  name TEXT NOT NULL,
  description TEXT,
  expanded INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;

CREATE TABLE saved_query (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  folder_id INTEGER REFERENCES query_folder (id) ON DELETE SET NULL,
  position REAL NOT NULL DEFAULT 0,
  title TEXT NOT NULL,
  text TEXT NOT NULL,
  excerpt TEXT,
  database TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;

-- The edit history of saved queries, written by the triggers below.
CREATE TABLE saved_query_edit (
  id INTEGER PRIMARY KEY,
  query_id INTEGER NOT NULL REFERENCES saved_query (id) ON DELETE CASCADE,
  previous_id INTEGER REFERENCES saved_query_edit (id) ON DELETE SET NULL,
  action TEXT NOT NULL, -- 'create' or 'update'
  title TEXT, -- NULL if unchanged
  text TEXT, -- NULL if unchanged
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;
CREATE INDEX saved_query_edit_query ON saved_query_edit (query_id);
CREATE INDEX saved_query_edit_previous ON saved_query_edit (previous_id);

CREATE TRIGGER saved_query_created AFTER INSERT ON saved_query BEGIN
  INSERT INTO saved_query_edit (query_id, action, title, text, created_at)
  VALUES (NEW.id, 'create', NEW.title, NEW.text, NEW.created_at);
END;

CREATE TRIGGER saved_query_updated AFTER UPDATE ON saved_query
WHEN NEW.title IS NOT OLD.title OR NEW.text IS NOT OLD.text BEGIN
  INSERT INTO saved_query_edit (query_id, previous_id, action, title, text, created_at)
  VALUES (
    NEW.id,
    (SELECT max(id) FROM saved_query_edit WHERE query_id = NEW.id),
    'update',
    CASE WHEN NEW.title IS NOT OLD.title THEN NEW.title END,
    CASE WHEN NEW.text IS NOT OLD.text THEN NEW.text END,
    NEW.updated_at
  );
END;

CREATE TABLE query_history (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  connection_id INTEGER REFERENCES connection (id) ON DELETE SET NULL,
  database TEXT,
  text TEXT NOT NULL,
  excerpt TEXT,
  status TEXT NOT NULL,
  record_count INTEGER,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;
CREATE INDEX query_history_connection ON query_history (connection_id, created_at);

CREATE TABLE tab (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  connection_id INTEGER NOT NULL REFERENCES connection (id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  title TEXT NOT NULL,
  title_scope TEXT,
  position REAL NOT NULL,
  active INTEGER NOT NULL DEFAULT 0,
  alert INTEGER NOT NULL DEFAULT 0,
  saved_query_id INTEGER REFERENCES saved_query (id) ON DELETE SET NULL,
  history_id INTEGER REFERENCES query_history (id) ON DELETE SET NULL,
  unsaved_changes INTEGER NOT NULL DEFAULT 0,
  unsaved_text TEXT,
  schema TEXT,
  entity TEXT,
  entity_kind TEXT,
  filters TEXT, -- JSON
  context TEXT, -- JSON
  last_active_at TEXT,
  closed_at TEXT, -- closed tabs stay for "reopen closed tab"
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;
CREATE INDEX tab_connection ON tab (connection_id);
CREATE INDEX tab_saved_query ON tab (saved_query_id);
CREATE INDEX tab_history ON tab (history_id);

-- Column widths, order and sorting.
CREATE TABLE grid_layout (
  connection_id INTEGER NOT NULL REFERENCES connection (id) ON DELETE CASCADE,
  grid TEXT NOT NULL, -- such as 'db-shop.schema-public.table-orders'
  kind TEXT NOT NULL,
  data TEXT NOT NULL, -- JSON
  PRIMARY KEY (connection_id, grid, kind)
) STRICT, WITHOUT ROWID;

CREATE TABLE formatter_preset (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  config TEXT NOT NULL, -- JSON
  built_in INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f', 'now'))
) STRICT;

INSERT INTO formatter_preset (name, config, built_in) VALUES
  ('bk-default', '{"tabWidth":2,"useTabs":false,"keywordCase":"preserve","dataTypeCase":"preserve","functionCase":"preserve","logicalOperatorNewline":"before","expressionWidth":50,"linesBetweenQueries":1,"denseOperators":false,"newlineBeforeSemicolon":false}', 1),
  ('pgFormatter', '{"tabWidth":4,"useTabs":false,"keywordCase":"upper","dataTypeCase":"lower","functionCase":"preserve","logicalOperatorNewline":"before","expressionWidth":50,"linesBetweenQueries":1,"denseOperators":false,"newlineBeforeSemicolon":false}', 1),
  ('prettier-sql', '{"tabWidth":2,"useTabs":false,"keywordCase":"upper","dataTypeCase":"lower","functionCase":"preserve","logicalOperatorNewline":"before","expressionWidth":50,"linesBetweenQueries":2,"denseOperators":false,"newlineBeforeSemicolon":false}', 1);
