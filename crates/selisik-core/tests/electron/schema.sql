-- The Electron app's schema, after all its migrations, without the tables of
-- removed features.
CREATE TABLE connection_folder (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        name VARCHAR(255) NOT NULL,
        description VARCHAR(255),
        expanded BOOLEAN NOT NULL DEFAULT 1,
        parentId INTEGER REFERENCES connection_folder(id) ON DELETE SET NULL,
        createdAt DATETIME NOT NULL DEFAULT (datetime('now')),
        updatedAt DATETIME NOT NULL DEFAULT (datetime('now')),
        version INTEGER NOT NULL DEFAULT 0
      );
CREATE TABLE "saved_connection" ("id" integer PRIMARY KEY AUTOINCREMENT NOT NULL, "createdAt" datetime NOT NULL DEFAULT (datetime('now')), "updatedAt" datetime NOT NULL DEFAULT (datetime('now')), "version" integer NOT NULL, "connectionType" varchar NOT NULL, "host" varchar, "port" integer, "username" varchar, "defaultDatabase" varchar, "path" varchar, "url" varchar, "uniqueHash" varchar(500) NOT NULL, "name" varchar NOT NULL, "password" varchar, "sshEnabled" boolean NOT NULL DEFAULT (0), "sshHost" varchar, "sshPort" integer, "sshMode" varchar(8) NOT NULL DEFAULT ('keyfile'), "sshKeyfile" varchar, "sshUsername" varchar, "rememberPassword" boolean NOT NULL DEFAULT (1), "rememberSshPassword" boolean NOT NULL DEFAULT (1), "rememberSshKeyfilePassword" boolean NOT NULL DEFAULT (1), "sshKeyfilePassword" varchar, "sshPassword" varchar, ssl boolean not null default false, sshBastionHost varchar(255) default null, labelColor varchar(255) default 'default', serviceName varchar(255) null default null, domain varchar(255) default null, sslCaFile varchar, sslCertFile varchar, sslKeyFile varchar, sslRejectUnauthorized boolean not null default true, workspaceId integer not null default -1, trustServerCertificate boolean not null default false, socketPathEnabled boolean not null default false, socketPath varchar(255) null, options text not null default '{}', sshKeepaliveInterval int(11) null DEFAULT 60, redshiftOptions text not null default '{}', cassandraOptions text not null default '{}', readOnlyMode boolean not null default false, bigQueryOptions text not null default '{}', azureAuthOptions TEXT NOT NULL DEFAULT '{}', authId INTEGER NULL, libsqlOptions text not null default '{}', sqlAnywhereOptions text not null default '{}', surrealDbOptions text not null default '{}', iamAuthOptions TEXT NOT NULL DEFAULT '{}', connectionFolderId INTEGER REFERENCES connection_folder(id) ON DELETE SET NULL, position FLOAT NOT NULL DEFAULT 0, sshBastionHostPort int(11) null DEFAULT null, sshBastionMode varchar(8) not null DEFAULT 'agent', sshBastionUsername varchar(255) null DEFAULT null, sshBastionKeyfile varchar(255) null DEFAULT null, sshBastionPassword varchar(255) null DEFAULT null, sshBastionKeyfilePassword varchar(255) null DEFAULT null, dynamoDbOptions TEXT NOT NULL DEFAULT '{}', snowflakeOptions text not null default '{}', windowsAuthEnabled boolean not null default false, sqlServerOptions text not null default '{}');
CREATE TABLE "used_connection" ("id" integer PRIMARY KEY AUTOINCREMENT NOT NULL, "createdAt" datetime NOT NULL DEFAULT (datetime('now')), "updatedAt" datetime NOT NULL DEFAULT (datetime('now')), "version" integer NOT NULL, "connectionType" varchar NOT NULL, "host" varchar, "port" integer, "username" varchar, "defaultDatabase" varchar, "path" varchar, "url" varchar, "uniqueHash" varchar(500) NOT NULL, "sshEnabled" boolean NOT NULL DEFAULT (0), "sshHost" varchar, "sshPort" integer, "sshMode" varchar(8) NOT NULL DEFAULT ('keyfile'), "sshKeyfile" varchar, "sshUsername" varchar, ssl boolean not null default false, sshBastionHost varchar(255) default null, serviceName varchar(255) null default null, domain varchar(255) default null, savedConnectionId integer REFERENCES saved_connection(id) ON DELETE SET NULL, sslCaFile varchar, sslCertFile varchar, sslKeyFile varchar, sslRejectUnauthorized boolean not null default true, workspaceId integer not null default -1, connectionId integer null, trustServerCertificate boolean not null default false, socketPathEnabled boolean not null default false, socketPath varchar(255) null, options text not null default '{}', sshKeepaliveInterval int(11) null DEFAULT 60, redshiftOptions text not null default '{}', cassandraOptions text not null default '{}', readOnlyMode boolean not null default false, bigQueryOptions text not null default '{}', azureAuthOptions TEXT NOT NULL DEFAULT '{}', authId INTEGER NULL, libsqlOptions text not null default '{}', sqlAnywhereOptions text not null default '{}', surrealDbOptions text not null default '{}', iamAuthOptions TEXT NOT NULL DEFAULT '{}', sshBastionHostPort int(11) null DEFAULT null, sshBastionMode varchar(8) not null DEFAULT 'agent', sshBastionUsername varchar(255) null DEFAULT null, sshBastionKeyfile varchar(255) null DEFAULT null, dynamoDbOptions TEXT NOT NULL DEFAULT '{}', snowflakeOptions text not null default '{}', windowsAuthEnabled boolean not null default false, sqlServerOptions text not null default '{}');
CREATE INDEX used_connection_workspace_connection on used_connection(workspaceId, connectionId);
CREATE TABLE connection_pins (
        "id" INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
        "position" FLOAT NOT NULL DEFAULT 99,
        "connectionId" INTEGER,
        "workspaceId" INTEGER NOT NULL DEFAULT -1,
        "createdAt" datetime NOT NULL DEFAULT (datetime('now')),
        "updatedAt" datetime NOT NULL DEFAULT (datetime('now')),
        "version" integer NOT NULL DEFAULT 0
      );
CREATE INDEX saved_connection_pins_index ON connection_pins(connectionId);
CREATE TABLE pins (
        "id" integer PRIMARY KEY AUTOINCREMENT NOT NULL,
        "databaseName" varchar(255) NOT NULL,
        "schemaName" varchar(255) NULL,
        "entityName" varchar(255) NOT NULL,
        "entityType" varchar(50) NOT NULL,
        "open" boolean NOT NULL DEFAULT false,
        "position" float NOT NULL DEFAULT 99,
        "savedConnectionId" integer REFERENCES saved_connection(id) ON DELETE SET NULL,
        "createdAt" datetime NOT NULL DEFAULT (datetime('now')),
        "updatedAt" datetime NOT NULL DEFAULT (datetime('now')),
        "version" integer NOT NULL DEFAULT 0, connectionId integer, workspaceId integer not null default -1,
        UNIQUE(savedConnectionId, databaseName, entityType, schemaName, entityName)
      );
CREATE INDEX saved_connection_index on pins(savedConnectionId);
CREATE INDEX pins_workspace_connection on pins(workspaceId, connectionId);
CREATE TABLE hidden_entities (
        "id" integer PRIMARY KEY AUTOINCREMENT NOT NULL,
        "databaseName" varchar(255) NOT NULL,
        "schemaName" varchar(255) NULL,
        "entityName" varchar(255) NOT NULL,
        "entityType" varchar(50) NOT NULL,
        "createdAt" datetime NOT NULL DEFAULT (datetime('now')),
        "updatedAt" datetime NOT NULL DEFAULT (datetime('now')),
        "version" integer NOT NULL DEFAULT 0,
        "connectionId" integer,
        "workspaceId" integer NOT NULL DEFAULT -1,
        UNIQUE(workspaceId, connectionId, schemaName, entityType, entityName)
      );
CREATE TABLE hidden_schemas (
        "id" integer PRIMARY KEY AUTOINCREMENT NOT NULL,
        "name" varchar(255) NOT NULL,
        "databaseName" varchar(255) NOT NULL,
        "createdAt" datetime NOT NULL DEFAULT (datetime('now')),
        "updatedAt" datetime NOT NULL DEFAULT (datetime('now')),
        "version" integer NOT NULL DEFAULT 0,
        "connectionId" integer,
        "workspaceId" integer NOT NULL DEFAULT -1,
        UNIQUE(workspaceId, connectionId, databaseName, name)
      );
CREATE TABLE query_folder (
        id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
        name VARCHAR(255) NOT NULL,
        description VARCHAR(255),
        expanded BOOLEAN NOT NULL DEFAULT 1,
        parentId INTEGER REFERENCES query_folder(id) ON DELETE SET NULL,
        createdAt DATETIME NOT NULL DEFAULT (datetime('now')),
        updatedAt DATETIME NOT NULL DEFAULT (datetime('now')),
        version INTEGER NOT NULL DEFAULT 0
      );
CREATE TABLE "favorite_query" ("id" integer PRIMARY KEY AUTOINCREMENT NOT NULL, "createdAt" datetime NOT NULL DEFAULT (datetime('now')), "updatedAt" datetime NOT NULL DEFAULT (datetime('now')), "version" integer NOT NULL, "title" varchar NOT NULL, "text" text NOT NULL, "database" varchar NOT NULL, "connectionHash" varchar NOT NULL, excerpt TEXT, queryFolderId INTEGER REFERENCES query_folder(id) ON DELETE SET NULL, position FLOAT NOT NULL DEFAULT 0);
CREATE INDEX "IDX_d04f9dff09d102a8457af8c330" ON "favorite_query" ("connectionHash") ;
CREATE TRIGGER query_audit_insert
      AFTER INSERT ON favorite_query
      FOR EACH ROW
      BEGIN
        INSERT INTO query_audit (favoriteQueryId, action, title, text, version, createdAt, updatedAt)
        VALUES (NEW.id, 'create', NEW.title, NEW.text, 0, NEW.createdAt, NEW.createdAt);
      END;
CREATE TRIGGER query_audit_update
      AFTER UPDATE ON favorite_query
      FOR EACH ROW
      WHEN (NEW.title IS NOT OLD.title) OR (NEW.text IS NOT OLD.text)
      BEGIN
        INSERT INTO query_audit (favoriteQueryId, previousAuditId, action, title, text, version, createdAt, updatedAt)
        VALUES (
          NEW.id,
          (SELECT id FROM query_audit WHERE favoriteQueryId = NEW.id ORDER BY createdAt DESC LIMIT 1),
          'update',
          CASE WHEN NEW.title IS NOT OLD.title  THEN NEW.title  ELSE NULL END,
          CASE WHEN NEW.text  IS NOT OLD.text   THEN NEW.text   ELSE NULL END,
          0,
          NEW.updatedAt,
          NEW.updatedAt
        );
      END;
CREATE TABLE query_audit (
        "id"                    integer   PRIMARY KEY AUTOINCREMENT NOT NULL,
        "favoriteQueryId"       integer   NOT NULL REFERENCES favorite_query (id) ON DELETE CASCADE,
        "previousAuditId"  integer   REFERENCES query_audit (id) ON DELETE SET NULL,
        "action"                varchar   NOT NULL,     -- 'create' or 'update'
        "title"                 varchar,                -- NULL if title was not changed
        "text"                  text,                   -- NULL if text was not changed
        "createdAt"             datetime  NOT NULL DEFAULT (datetime('now')),
        "updatedAt"             datetime  NOT NULL DEFAULT (datetime('now')),
        "version"               integer   NOT NULL DEFAULT 0
      );
CREATE INDEX query_audit_favorite_query_id_idx ON query_audit(favoriteQueryId);
CREATE TRIGGER query_audit_no_update
      BEFORE UPDATE OF id, favoriteQueryId, action, title, text, createdAt, updatedAt, version
      ON query_audit
      FOR EACH ROW
      BEGIN
          SELECT RAISE(ABORT, 'query_audit is append-only: updates are not allowed');
      END;
CREATE TABLE "used_query" ("id" integer PRIMARY KEY AUTOINCREMENT NOT NULL, "createdAt" datetime NOT NULL DEFAULT (datetime('now')), "updatedAt" datetime NOT NULL DEFAULT (datetime('now')), "version" integer NOT NULL, "text" text NOT NULL, "database" varchar NOT NULL, "connectionHash" varchar NOT NULL, "status" varchar NOT NULL, "numberOfRecords" bigint, connectionId integer, workspaceId integer not null default -1, excerpt TEXT);
CREATE INDEX "IDX_a250dbe3d8c76ad21fb9213b6d" ON "used_query" ("connectionHash") ;
CREATE INDEX used_query_workspace_connection on used_query(workspaceId, connectionId);
CREATE TABLE tabs(
          "id" integer PRIMARY KEY AUTOINCREMENT NOT NULL,
          "tabType" varchar(64) NOT NULL DEFAULT 'query',
          "title" varchar(255) NOT NULL,
          "titleScope" varchar(255) NULL,
          "alert" boolean DEFAULT FALSE,
          "queryId" integer NULL,
          "unsavedChanges" boolean NOT NULL DEFAULT false,
          "unsavedQueryText" text NULL,
          "tableName" varchar(255) NULL,
          "schemaName" varchar(255) NULL,
          "entityType" varchar(255) NULL,
          "workspaceId" integer NOT NULL DEFAULT -1,
          "connectionId" integer NULL,
          "filters" text NULL DEFAULT '[]',
          "position" float NOT NULL default 99,
          "active" boolean NOT NULL default FALSE,
          "createdAt" datetime NOT NULL DEFAULT (datetime('now')),
          "updatedAt" datetime NOT NULL DEFAULT (datetime('now')),
          "version" integer NOT NULL DEFAULT 0
        , lastActive datetime, deletedAt datetime, "context" text NULL DEFAULT '{}', usedQueryId INTEGER NULL, "generatedPluginId" TEXT);
CREATE INDEX tabs_index on tabs(workspaceId, connectionId);
CREATE INDEX idx_tabs_deleted_at_desc ON tabs(deletedAt DESC);
CREATE INDEX idx_tabs_last_active_desc ON tabs(lastActive DESC);
CREATE INDEX idx_tabs_generated_plugin_id ON tabs(tabType, generatedPluginId);
CREATE TABLE tabulator_persistence (
        "id" integer PRIMARY KEY AUTOINCREMENT NOT NULL,
        "persistenceID" varchar(500) NOT NULL,
        "type" varchar(32) NOT NULL,
        "data" text NOT NULL,
        "createdAt" datetime NOT NULL DEFAULT (datetime('now')),
        "updatedAt" datetime NOT NULL DEFAULT (datetime('now')),
        "version" integer NOT NULL DEFAULT 0,
        UNIQUE(persistenceID, type)
      );
CREATE INDEX tabulator_persistence_pid_idx ON tabulator_persistence(persistenceID);
CREATE TABLE formatter_presets (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL,
        config TEXT NOT NULL,
        systemDefault INTEGER NOT NULL DEFAULT 0,
        createdAt DATETIME NOT NULL DEFAULT (datetime('now')),
        updatedAt DATETIME NOT NULL DEFAULT (datetime('now')),
        version INTEGER NOT NULL DEFAULT 0
      );
CREATE UNIQUE INDEX idx_formatter_presets_name on formatter_presets(name);
CREATE TABLE user_pins (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        hash TEXT NOT NULL,
        createdAt DATETIME NOT NULL DEFAULT (datetime('now')),
        updatedAt DATETIME NOT NULL DEFAULT (datetime('now')),
        version INTEGER NOT NULL DEFAULT 0
      );
CREATE TRIGGER prevent_user_pin_deletion
      BEFORE DELETE ON user_pins
      BEGIN
        SELECT RAISE(ABORT, 'Cannot delete user pin record');
      END;
CREATE TABLE user_setting (
        "id" integer PRIMARY KEY AUTOINCREMENT NOT NULL,
        "section" varchar(255),
        "key" varchar(255) UNIQUE NOT NULL,
        "userValue" varchar(255),
        "defaultValue" varchar(255) NOT NULL,
        "linuxDefault" varchar(255),
        "macDefault" varchar(255),
        "windowsDefault" varchar(255),
        "valueType" integer NOT NULL DEFAULT 0,
        "createdAt" datetime NOT NULL DEFAULT (datetime('now')),
        "updatedAt" datetime NOT NULL DEFAULT (datetime('now')),
        "version" integer NOT NULL DEFAULT 0
      );
CREATE TRIGGER prevent_settings_deletion
      BEFORE DELETE ON user_setting
      BEGIN
          SELECT RAISE(ABORT, 'You cannot delete records from this table');
      END;
-- The settings every profile starts with.
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('theme', 0, 'dark', 'system', 'system', 'system');
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('menuStyle', 0, 'native', NULL, NULL, 'client');
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('zoomLevel', 2, '0', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('sortOrder', 0, 'id', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('lastExportPath', 0, '', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('windowPosition', 3, '{"width":1200,"height":800}', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('minimalMode', 5, 'false', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('lastUsedWorkspace', 0, '-1', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('keymap', 0, 'default', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('connectionsSortBy', 0, 'name', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('connectionsSortOrder', 0, 'asc', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('useBeta', 5, 'false', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('disabledAutoUpdatePlugins', 4, '[]', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('installedPreinstalledPlugins', 4, '[]', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('pluginSettings', 3, '{}', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('privacyMode', 5, 'false', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('tabDropdownAIShellHintShown', 0, '', '', '', '');
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('windowMaximized', 5, 'false', 'false', 'false', 'false');
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('editorFontSize', 1, '14', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('onboardingNotyShown', 0, '', '', '', '');
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('themeId', 0, 'default', 'default', 'default', 'default');
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('appearance', 0, 'auto', 'auto', 'auto', 'auto');
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('pluginGithubToken', 6, '', '', '', '');
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('dontConfirmWindowClose', 5, 'false', 'false', 'false', 'false');
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('pinSortField', 0, 'position', NULL, NULL, NULL);
INSERT INTO user_setting (key, valueType, defaultValue, macDefault, linuxDefault, windowsDefault) VALUES ('pinSortOrder', 0, 'asc', NULL, NULL, NULL);
INSERT INTO formatter_presets (id, name, config, systemDefault) VALUES (1, 'bk-default', '{"tabWidth":2,"useTabs":false,"keywordCase":"preserve","dataTypeCase":"preserve","functionCase":"preserve","logicalOperatorNewline":"before","expressionWidth":50,"linesBetweenQueries":1,"denseOperators":false,"newlineBeforeSemicolon":false}', 1);
INSERT INTO formatter_presets (id, name, config, systemDefault) VALUES (2, 'pgFormatter', '{"tabWidth":4,"useTabs":false,"keywordCase":"upper","dataTypeCase":"lower","functionCase":"preserve","logicalOperatorNewline":"before","expressionWidth":50,"linesBetweenQueries":1,"denseOperators":false,"newlineBeforeSemicolon":false}', 1);
INSERT INTO formatter_presets (id, name, config, systemDefault) VALUES (3, 'prettier-sql', '{"tabWidth":2,"useTabs":false,"keywordCase":"upper","dataTypeCase":"lower","functionCase":"preserve","logicalOperatorNewline":"before","expressionWidth":50,"linesBetweenQueries":2,"denseOperators":false,"newlineBeforeSemicolon":false}', 1);
