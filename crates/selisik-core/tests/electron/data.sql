-- Invented data covering every imported table, and rows that must be left out.
-- Passwords were encrypted by the Electron app's own library, with ".key".

INSERT INTO connection_folder (id, name, parentId, expanded) VALUES
  (1, 'Inside', 2, 0), (2, 'Outside', NULL, 1);

INSERT INTO saved_connection (
  id, version, connectionType, name, uniqueHash, host, port, username, defaultDatabase, password,
  rememberPassword, connectionFolderId, position, labelColor, ssl, sslCaFile, sslRejectUnauthorized,
  readOnlyMode, options
) VALUES
  (1, 1, 'postgresql', 'Shop', 'a', 'db.example.com', 5433, 'ada', 'shop',
   '08bd7fb763595b679c6faabc9d7bc881fc00b49647bd9464ffec335319a43743ea8fd1283bf4d0e7c304803ac382d2adgP0lkElQwq5WnPTw4QuNSuq8+JKjKYz7v1h67ZURXdk=',
   1, 1, 2.5, 'blue', 1, '/ca.pem', 0, 1, '{}'),
  (2, 1, 'mysql', 'Tunnel', 'b', 'localhost', 3306, 'root', NULL,
   'f8cdb960316cc28a45a8a42c9890abc4a45ba5be808939f0a6a9c10b52d351a613fa3850b44c098b27aee92bee23e8e8MR6hhvxQWfWEBYYog4vUVQ==',
   1, NULL, 0, 'default', 0, NULL, 1, 0, '{"enableClearText":true}'),
  (3, 1, 'sqlserver', 'Removed', 'c', 'localhost', 1433, 'sa', NULL, NULL,
   1, NULL, 0, 'default', 0, NULL, 1, 0, '{}'),
  (4, 1, 'sqlite', 'File', 'd', NULL, NULL, NULL, '/data/file.db', NULL,
   1, NULL, 1, 'default', 0, NULL, 1, 0, '{}'),
  (5, 1, 'redis', 'Damaged password', 'e', 'localhost', 6379, NULL, '0', 'damaged',
   1, NULL, 3, NULL, 0, NULL, 1, 0, 'not json'),
  (6, 1, 'mariadb', 'Forgotten password', 'f', 'localhost', NULL, 'root', NULL,
   '199ced5215336aad9fb1f478cdba9670b825333923692014f08bd0aece25c2c58957f89cb3e252666bcea0fe1e4857d2c20NiFKrjenfUFbhTcjprx4UGK3meacjT5NSc7pVfoU=',
   0, 99, 4, 'red', 0, NULL, 1, 0, '{}');
UPDATE saved_connection SET sshEnabled = 1 WHERE id = 2;
UPDATE saved_connection SET socketPathEnabled = 1, socketPath = '/tmp/mysql.sock' WHERE id = 6;

INSERT INTO used_connection (id, version, connectionType, uniqueHash, host, port, connectionId, updatedAt)
VALUES
  (1, 1, 'postgresql', 'a', 'db.example.com', 5433, 1, '2026-01-01 00:00:00'),
  (2, 1, 'postgresql', 'a', 'db.example.com', 5433, 1, '2026-02-01 00:00:00'),
  (3, 1, 'mysql', 'b', 'not-saved.example.com', 3306, NULL, '2026-01-01 00:00:00'),
  (4, 1, 'mysql', 'b', 'deleted.example.com', 3306, 77, '2026-01-01 00:00:00'),
  (5, 1, 'bigquery', 'c', NULL, NULL, NULL, '2026-01-01 00:00:00');

INSERT INTO connection_pins (connectionId, position) VALUES (1, 1), (3, 2), (NULL, 3);
INSERT INTO pins (databaseName, schemaName, entityName, entityType, savedConnectionId, connectionId) VALUES
  ('shop', 'public', 'orders', 'table', NULL, 1),
  ('shop', NULL, 'items', 'view', 2, NULL),
  ('master', 'dbo', 'gone', 'table', NULL, 3);
INSERT INTO hidden_entities (databaseName, schemaName, entityName, entityType, connectionId) VALUES
  ('shop', 'public', 'audit', 'table', 1), ('shop', 'public', 'gone', 'table', 77);
INSERT INTO hidden_schemas (name, databaseName, connectionId, workspaceId) VALUES
  ('internal', 'shop', 1, -1), ('cloud', 'shop', 1, 12);

INSERT INTO query_folder (id, name, parentId) VALUES (1, 'Reports', NULL), (2, 'Weekly', 1);
INSERT INTO favorite_query (id, version, title, text, database, connectionHash, queryFolderId, createdAt) VALUES
  (1, 1, 'Orders', 'select 1', 'shop', 'x', 2, '2026-01-01 00:00:00'),
  (2, 1, 'No edits', 'select 5', '[blank]', 'x', NULL, '2026-01-01 00:00:00');
UPDATE favorite_query SET text = 'select 2', updatedAt = '2026-01-02 00:00:00' WHERE id = 1;
DELETE FROM query_audit WHERE favoriteQueryId = 2;

INSERT INTO used_query (id, version, text, database, connectionHash, status, numberOfRecords, connectionId) VALUES
  (1, 1, 'select ''é''', 'shop', 'x', 'completed', 3, 1),
  (2, 1, 'select 2', '[blank]', 'x', 'failed', NULL, 3);

INSERT INTO tabs (id, tabType, title, connectionId, queryId, usedQueryId, unsavedChanges, unsavedQueryText, active, deletedAt) VALUES
  (1, 'query', 'Orders', 1, 1, 1, 1, 'select 3', 1, NULL),
  (2, 'query', 'Closed', 1, 88, NULL, 0, 'select 4', 0, '2026-01-01 00:00:00'),
  (3, 'plugin-shell', 'AI Shell', 1, NULL, NULL, 0, NULL, 0, NULL),
  (4, 'query', 'Removed', 3, NULL, NULL, 0, 'select 5', 0, NULL);
INSERT INTO tabs (id, tabType, title, connectionId, tableName, schemaName, entityType, filters) VALUES
  (5, 'table', 'orders', 1, 'orders', 'public', 'table', '[{"field":"id","type":"=","value":"1"}]');

INSERT INTO tabulator_persistence (persistenceID, type, data) VALUES
  ('workspace--1.connection-1.db-shop.schema-public.table-a.connection-9.b', 'columns', '[{"field":"id","width":80}]'),
  ('workspace-undefined.connection-1.table-orders.columns-,id', 'columns', '[]'),
  ('workspace--1.connection-3.db-master.schema-dbo.table-gone', 'columns', '[]'),
  ('theme-playground', 'columns', '[]');

INSERT INTO formatter_presets (id, name, config, systemDefault) VALUES (9, 'Mine', '{"tabWidth":8}', 0);
INSERT INTO user_pins (hash) VALUES ('$2b$12$invented');

UPDATE user_setting SET userValue = 'dracula' WHERE key = 'themeId';
UPDATE user_setting SET userValue = 'dark' WHERE key IN ('appearance', 'theme');
UPDATE user_setting SET userValue = 'vim' WHERE key = 'keymap';
UPDATE user_setting SET userValue = '1.5' WHERE key = 'zoomLevel';
UPDATE user_setting SET userValue = '16' WHERE key = 'editorFontSize';
UPDATE user_setting SET userValue = 'true' WHERE key IN ('privacyMode', 'useBeta');
UPDATE user_setting SET userValue = '{"x":10,"y":20,"width":900,"height":700}' WHERE key = 'windowPosition';
INSERT INTO user_setting (key, userValue, defaultValue, valueType) VALUES
  ('sqliteExtensionFile', '/ext/one.dylib', '', 0),
  ('hideResultsDropdown', 'true', 'not set', 5);
