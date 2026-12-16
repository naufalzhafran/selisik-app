// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2020-2024 Beekeeper Studio, Inc. (GPLv3 Community Edition), 2026 Selisik contributors
//
// Handlers for every `conn/*` request the renderer sends to the utility
// process. Most of them forward to the active database client.
import { UserSetting } from "@/common/appdb/models/user_setting";
import { IConnection } from "@/common/interfaces/IConnection";
import { TokenCache } from "@/common/appdb/models/token_cache";
import { SavedConnection } from "@/common/appdb/models/saved_connection";
import { UsedConnection } from "@/common/appdb/models/used_connection";
import { UserPin } from "@/common/appdb/models/UserPin";
import { AzureAuthService } from "@/lib/db/authentication/azure";
import { BasicDatabaseClient } from "@/lib/db/clients/BasicDatabaseClient";
import { uuidv4 } from "@/lib/uuid";
import bksConfig from "@/common/bksConfig";
import { dialectFor } from "@shared/lib/dialects/models";
import { SqlGenerator } from "@shared/lib/sql/SqlGenerator";
import { checkConnection, errorMessages, getDriverHandler, state } from "@/handlers/handlerState";
import { isValidConnectionId } from "@/handlers/utils";
import ConnectionProvider from "../lib/connection-provider";
import rawLog from "@bksLogger";

const log = rawLog.scope("connHandlers");

type Args<T = Record<string, any>> = T & { sId: string };
type Handler = (args: Args<any>) => Promise<any>;

// ---------------------------------------------------------------------------
// Connection-lost forwarding
// ---------------------------------------------------------------------------

/** The connector a session is listening to, and the listener, so it can be removed. */
const lostListeners = new Map<string, { connector: any, listener: () => void }>();

function watchConnectionLost(sId: string, connection: BasicDatabaseClient<any, any>) {
  unwatchConnectionLost(sId);
  const connector = (connection as any)?.connector;
  if (!connector?.on) return;
  const listener = () => state(sId)?.port?.postMessage({ type: 'conn/connection-lost' });
  connector.on('connection-lost', listener);
  lostListeners.set(sId, { connector, listener });
}

function unwatchConnectionLost(sId: string) {
  const entry = lostListeners.get(sId);
  if (!entry) return;
  entry.connector.removeListener?.('connection-lost', entry.listener);
  entry.connector.off?.('connection-lost', entry.listener);
  lostListeners.delete(sId);
}

// ---------------------------------------------------------------------------
// Manual transactions: auto-rollback after a period of inactivity
// ---------------------------------------------------------------------------

function dbConfigFor(sId: string) {
  const type = state(sId).connection?.connectionType ?? state(sId).usedConfig?.connectionType;
  const key = type === 'postgresql' ? 'postgres' : type;
  return { ...(bksConfig.db?.default ?? {}), ...(bksConfig.db?.[key] ?? {}) };
}

function disarmTransactionTimeout(sId: string, tabId: number) {
  const timer = state(sId).transactionTimeouts.get(tabId);
  if (timer) clearTimeout(timer);
  state(sId).transactionTimeouts.delete(tabId);
}

function armTransactionTimeout(sId: string, tabId: number) {
  disarmTransactionTimeout(sId, tabId);
  const { manualTransactionTimeout, autoRollbackWarningWindow } = dbConfigFor(sId);
  const total = Number(manualTransactionTimeout) || 600000;
  const warning = Math.min(Number(autoRollbackWarningWindow) || 0, total);

  const rollback = async () => {
    state(sId)?.transactionTimeouts.delete(tabId);
    try {
      await state(sId).connection.rollbackTransaction(tabId);
      await state(sId).connection.releaseConnection(tabId);
    } catch (e) {
      log.warn("Automatic rollback failed", e);
    }
    state(sId)?.port?.postMessage({ type: `transactionTimedOut/${tabId}` });
  };

  const warn = () => {
    state(sId)?.port?.postMessage({ type: `transactionTimeoutWarning/${tabId}` });
    state(sId).transactionTimeouts.set(tabId, setTimeout(rollback, warning));
  };

  state(sId).transactionTimeouts.set(
    tabId,
    warning > 0 ? setTimeout(warn, total - warning) : setTimeout(rollback, total)
  );
}

// ---------------------------------------------------------------------------
// Azure token caches
// ---------------------------------------------------------------------------

/** Workspace (shared) connections have a positive workspace id; local ones don't. */
function isWorkspaceConnection(config: IConnection) {
  return isValidConnectionId(config.workspaceId);
}

async function existingCache(id: Nullable<number>) {
  return id ? await TokenCache.findOneBy({ id }) : null;
}

/**
 * Makes sure an Azure-authenticated connection has a token cache. Local saved
 * connections keep the pointer on their saved row. Workspace connections keep
 * it on this machine's used row (written by recordUse after connecting) and
 * never trust an authId that came with the shared copy.
 */
async function ensureAzureTokenCache(config: IConnection): Promise<void> {
  if (!config.azureAuthOptions?.azureAuthEnabled) return;

  if (isWorkspaceConnection(config)) {
    const used = await UsedConnection.findOneBy({ connectionId: config.id, workspaceId: config.workspaceId });
    const cache = (await existingCache(used?.authId)) ?? await new TokenCache().save();
    config.authId = cache.id;
    return;
  }

  const current = await existingCache(config.authId);
  if (current) return;

  const cache = await new TokenCache().save();
  config.authId = cache.id;
  if (config.id) {
    const saved = await SavedConnection.findOneBy({ id: config.id });
    if (saved) {
      saved.authId = cache.id;
      await saved.save();
    }
  }
}

// ---------------------------------------------------------------------------

async function checkPin(auth?: { input: string, mode: 'pin' }) {
  if (bksConfig.security?.lockMode !== 'pin') return;
  if (!auth?.input) throw new Error("A PIN is required to connect.");
  if (!(await UserPin.verifyPin(auth.input))) throw new Error("Incorrect PIN.");
}

function forward(method: string, ...argNames: string[]): Handler {
  return async function(args: Args) {
    checkConnection(args.sId);
    const connection = state(args.sId).connection;
    return await connection[method](...argNames.map((n) => args[n]));
  };
}

function setConnection(sId: string, connection: BasicDatabaseClient<any, any>, database: string) {
  state(sId).connection = connection;
  state(sId).database = database;
  state(sId).generator = new SqlGenerator(dialectFor(connection.connectionType), {
    dbConfig: connection.server?.config,
    dbName: connection.database?.database,
  });
  watchConnectionLost(sId, connection);
}

export const ConnHandlers: Record<string, Handler> = {
  // Connection lifecycle ******************************************************
  'conn/create': async function({ config, auth, osUser, sId }: Args<{ config: IConnection, auth?: any, osUser: string }>) {
    if (!osUser) throw new Error(errorMessages.noUsername);
    await checkPin(auth);
    await ensureAzureTokenCache(config);

    const abortController = new AbortController();
    state(sId).connectionAbortController = abortController;
    try {
      const settings = await UserSetting.all();
      const server = ConnectionProvider.for(config, osUser, settings);
      const connection = server.createConnection(config.defaultDatabase || undefined);
      await connection.connect(abortController.signal);
      connection.connectionType = config.connectionType ?? (config as any)._connectionType;

      state(sId).server = server;
      state(sId).usedConfig = config;
      state(sId).username = osUser;
      setConnection(sId, connection, config.defaultDatabase);
    } finally {
      state(sId).connectionAbortController = null;
    }

    // Only a connection that actually connected counts as used. The SQLite
    // "Create" flag has done its job once the file exists.
    const options = config.options ? { ...config.options, createDatabaseFile: false } : config.options;
    await UsedConnection.recordUse({ ...config, options });
  },

  'conn/test': async function({ config, osUser, sId }: Args<{ config: IConnection, osUser: string }>) {
    if (!osUser) throw new Error(errorMessages.noUsername);
    await ensureAzureTokenCache(config);

    const settings = await UserSetting.all();
    const server = ConnectionProvider.for(config, osUser, settings);
    const abortController = new AbortController();
    state(sId).connectionAbortController = abortController;
    try {
      await server.createConnection(config.defaultDatabase || undefined).connect(abortController.signal);
      return server.getServerConfig()?.sshConfigWarnings ?? [];
    } finally {
      server.disconnect();
      state(sId).connectionAbortController = null;
    }
  },

  'conn/changeDatabase': async function({ newDatabase, sId }: Args<{ newDatabase: string }>) {
    if (!state(sId).server) throw new Error(errorMessages.noServer);

    let connection = state(sId).server.db(newDatabase);
    if (!connection) {
      connection = state(sId).server.createConnection(newDatabase);
      try {
        await connection.connect();
      } catch (e) {
        state(sId).server.destroyConnection(newDatabase);
        throw new Error(`Could not connect to database: ${e.message}`);
      }
    }
    setConnection(sId, connection, newDatabase);
  },

  'conn/clearConnection': async function({ sId }: Args) {
    unwatchConnectionLost(sId);
    for (const tabId of [...state(sId).transactionTimeouts.keys()]) {
      disarmTransactionTimeout(sId, tabId);
    }
    state(sId).connection = null;
    state(sId).server = null;
    state(sId).usedConfig = null;
    state(sId).database = null;
    state(sId).generator = null;
  },

  'conn/getServerConfig': async function({ sId }: Args) {
    return state(sId).server?.getServerConfig() ?? null;
  },

  'conn/connect': getDriverHandler('connect'),
  'conn/disconnect': getDriverHandler('disconnect'),

  // Metadata ******************************************************************
  'conn/supportedFeatures': getDriverHandler('supportedFeatures'),
  'conn/versionString': getDriverHandler('versionString'),
  'conn/defaultSchema': getDriverHandler('defaultSchema'),
  'conn/listCharsets': getDriverHandler('listCharsets'),
  'conn/getDefaultCharset': getDriverHandler('getDefaultCharset'),
  'conn/getShellPrompt': getDriverHandler('getShellPrompt'),
  'conn/syncDatabase': getDriverHandler('syncDatabase'),
  'conn/listCollations': forward('listCollations', 'charset'),

  // Schema ********************************************************************
  'conn/listTables': forward('listTables', 'filter'),
  'conn/listViews': forward('listViews', 'filter'),
  'conn/listRoutines': forward('listRoutines', 'filter'),
  'conn/listMaterializedViews': forward('listMaterializedViews', 'filter'),
  'conn/listMaterializedViewColumns': forward('listMaterializedViewColumns', 'table', 'schema'),
  'conn/listTableColumns': forward('listTableColumns', 'table', 'schema', 'database'),
  'conn/listTableTriggers': forward('listTableTriggers', 'table', 'schema'),
  'conn/listTableIndexes': forward('listTableIndexes', 'table', 'schema'),
  'conn/listTablePartitions': forward('listTablePartitions', 'table', 'schema'),
  'conn/listSchemas': forward('listSchemas', 'filter'),
  'conn/listDatabases': forward('listDatabases', 'filter'),
  'conn/getTableReferences': forward('getTableReferences', 'table', 'schema'),
  'conn/getTableKeys': forward('getTableKeys', 'table', 'schema'),
  'conn/getIncomingKeys': forward('getIncomingKeys', 'table', 'schema'),
  'conn/getTableProperties': forward('getTableProperties', 'table', 'schema'),
  'conn/getPrimaryKey': forward('getPrimaryKey', 'table', 'schema'),
  'conn/getPrimaryKeys': forward('getPrimaryKeys', 'table', 'schema'),
  'conn/getQuerySelectTop': forward('getQuerySelectTop', 'table', 'limit', 'schema'),
  'conn/getTableCreateScript': forward('getTableCreateScript', 'table', 'schema'),
  'conn/getViewCreateScript': forward('getViewCreateScript', 'view', 'schema'),
  'conn/getMaterializedViewCreateScript': forward('getMaterializedViewCreateScript', 'view', 'schema'),
  'conn/getRoutineCreateScript': forward('getRoutineCreateScript', 'routine', 'type', 'schema', 'id'),
  'conn/getCollectionValidation': forward('getCollectionValidation', 'collection'),
  'conn/setCollectionValidation': forward('setCollectionValidation', 'params'),

  // Queries *******************************************************************
  'conn/query': async function({ queryText, options, tabId, hasActiveTransaction, sId }: Args<{ queryText: string, options?: any, tabId?: number, hasActiveTransaction?: boolean }>) {
    checkConnection(sId);
    if (hasActiveTransaction && state(sId).transactionTimeouts.has(tabId)) {
      armTransactionTimeout(sId, tabId);
    }
    const query = await state(sId).connection.query(queryText, tabId, options);
    const id = uuidv4();
    state(sId).queries.set(id, query);
    return id;
  },
  'conn/executeQuery': forward('executeQuery', 'queryText', 'options'),
  'conn/executeCommand': forward('executeCommand', 'commandText'),
  'conn/getCompletions': forward('getCompletions', 'cmd'),
  'conn/getResultEditData': forward('getResultEditData', 'queryText', 'fields'),
  'conn/getQueryForFilter': forward('getQueryForFilter', 'filter'),
  'conn/getFilteredDataCount': forward('getFilteredDataCount', 'table', 'schema', 'filter'),
  'conn/queryStream': forward('queryStream', 'query', 'chunkSize'),

  // Structure changes *********************************************************
  'conn/createDatabase': forward('createDatabase', 'databaseName', 'charset', 'collation'),
  'conn/createDatabaseSQL': forward('createDatabaseSQL'),
  'conn/createTable': forward('createTable', 'table'),
  'conn/alterTableSql': forward('alterTableSql', 'change'),
  'conn/alterTable': forward('alterTable', 'change'),
  'conn/alterIndexSql': forward('alterIndexSql', 'changes'),
  'conn/alterIndex': forward('alterIndex', 'changes'),
  'conn/alterRelationSql': forward('alterRelationSql', 'changes'),
  'conn/alterRelation': forward('alterRelation', 'changes'),
  'conn/alterPartitionSql': forward('alterPartitionSql', 'changes'),
  'conn/alterPartition': forward('alterPartition', 'changes'),
  'conn/applyChangesSql': forward('applyChangesSql', 'changes'),
  'conn/applyChanges': forward('applyChanges', 'changes', 'tabId'),
  'conn/setTableDescription': forward('setTableDescription', 'table', 'description', 'schema'),
  'conn/setElementName': forward('setElementName', 'elementName', 'newElementName', 'typeOfElement', 'schema'),
  'conn/dropElement': forward('dropElement', 'elementName', 'typeOfElement', 'schema'),
  'conn/truncateElement': forward('truncateElement', 'elementName', 'typeOfElement', 'schema'),
  'conn/truncateAllTables': forward('truncateAllTables', 'schema'),
  'conn/duplicateTable': forward('duplicateTable', 'tableName', 'duplicateTableName', 'schema'),
  'conn/duplicateTableSql': forward('duplicateTableSql', 'tableName', 'duplicateTableName', 'schema'),
  'conn/getInsertQuery': forward('getInsertQuery', 'tableInsert'),

  // Table view ****************************************************************
  'conn/getTableLength': forward('getTableLength', 'table', 'schema', 'database'),
  'conn/selectTop': forward('selectTop', 'table', 'offset', 'limit', 'orderBy', 'filters', 'schema', 'selects', 'database'),
  'conn/selectTopSql': forward('selectTopSql', 'table', 'offset', 'limit', 'orderBy', 'filters', 'schema', 'selects'),
  'conn/selectTopStream': forward('selectTopStream', 'table', 'orderBy', 'filters', 'chunkSize', 'schema'),

  // Manual transactions *******************************************************
  'conn/reserveConnection': async function({ tabId, sId }: Args<{ tabId: number }>) {
    checkConnection(sId);
    const { maxReservedConnections } = dbConfigFor(sId);
    const max = Number(maxReservedConnections) || 0;
    if (max > 0 && state(sId).transactionTimeouts.size >= max) {
      throw new Error(`You can have at most ${max} manual transactions open at once. Commit or roll back one first.`);
    }
    await state(sId).connection.reserveConnection(tabId);
  },
  'conn/releaseConnection': async function({ tabId, sId }: Args<{ tabId: number }>) {
    disarmTransactionTimeout(sId, tabId);
    checkConnection(sId);
    await state(sId).connection.releaseConnection(tabId);
  },
  'conn/startTransaction': async function({ tabId, sId }: Args<{ tabId: number }>) {
    checkConnection(sId);
    await state(sId).connection.startTransaction(tabId);
    armTransactionTimeout(sId, tabId);
  },
  'conn/commitTransaction': async function({ tabId, sId }: Args<{ tabId: number }>) {
    checkConnection(sId);
    disarmTransactionTimeout(sId, tabId);
    await state(sId).connection.commitTransaction(tabId);
  },
  'conn/rollbackTransaction': async function({ tabId, sId }: Args<{ tabId: number }>) {
    checkConnection(sId);
    disarmTransactionTimeout(sId, tabId);
    await state(sId).connection.rollbackTransaction(tabId);
  },
  'conn/resetTransactionTimeout': async function({ tabId, sId }: Args<{ tabId: number }>) {
    if (state(sId).transactionTimeouts.has(tabId)) armTransactionTimeout(sId, tabId);
  },

  // Azure *********************************************************************
  'conn/azureCancelAuth': async function({ sId }: Args) {
    state(sId).connectionAbortController?.abort();
  },

  'conn/azureGetAccountName': async function({ authId }: Args<{ authId: number }>) {
    if (!authId) throw new Error("authId is required");
    const cache = await TokenCache.findOneBy({ id: authId });
    return cache?.name ?? null;
  },

  'conn/azureSignOut': async function({ config, sId }: Args<{ config: IConnection }>) {
    if (isWorkspaceConnection(config)) {
      const used = await UsedConnection.findOneBy({ connectionId: config.id, workspaceId: config.workspaceId });
      if (!used?.authId) return;
      await AzureAuthService.ssoSignOut(used.authId);
      used.authId = null;
      await used.save();
    } else {
      if (!config.authId) return;
      await AzureAuthService.ssoSignOut(config.authId);
      if (config.id) {
        const saved = await SavedConnection.findOneBy({ id: config.id });
        if (saved) {
          saved.authId = null;
          await saved.save();
        }
      }
    }
    if (state(sId)?.usedConfig) state(sId).usedConfig.authId = null;
  },
};
