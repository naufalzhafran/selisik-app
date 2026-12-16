// Copyright (c) 2015 The SQLECTRON Team, 2026 Selisik contributors
// SPDX-License-Identifier: GPL-3.0-or-later
import { IDbConnectionServerConfig } from '@/lib/db/types';
import { IDbConnectionServer } from '@/lib/db/backendTypes';
import { IDbConnectionPublicServer } from '@/lib/db/serverTypes';
import { BasicDatabaseClient } from '@/lib/db/clients/BasicDatabaseClient';
import { findClient } from '@/lib/db/clients';
import { createConnection } from './client';

export type { IDbConnectionPublicServer };

/**
 * A "server" is one set of connection settings. It can hold a connection per
 * database (for engines where switching database means a new connection) and
 * owns the SSH tunnel those connections share.
 */
export function createServer(config: IDbConnectionServerConfig): IDbConnectionPublicServer {
  if (!config) {
    throw new Error('Missing server configuration');
  }

  const client = findClient(config.client);
  if (!client) {
    throw new Error(`Unknown database type: ${config.client}`);
  }

  if (config.socketPathEnabled && !client.supportsSocketPath) {
    throw new Error(`${client.name} does not support socket path`);
  }

  const server: IDbConnectionServer = {
    db: {},
    config,
  };

  const connections = () => server.db as Record<string, BasicDatabaseClient<any, any>>;

  return {
    db(dbName: string) {
      return connections()[dbName];
    },

    disconnect() {
      return this.end();
    },

    end() {
      Object.values(connections()).forEach((db) => db.disconnect());
      server.db = {};

      if (server.sshTunnel) {
        server.sshTunnel.connection.shutdown();
        server.sshTunnel = null;
      }
    },

    destroyConnection(dbName?: string) {
      const db = connections()[dbName];
      if (db) {
        db.disconnect();
        delete server.db[dbName];
      }
    },

    createConnection(dbName?: string, _cryptoSecret?: string) {
      if (dbName === null && config.client === 'postgresql') {
        dbName = 'postgres';
      }

      if (connections()[dbName]) {
        return connections()[dbName];
      }

      const database = {
        database: dbName,
        connected: null,
        connecting: false,
        namespace: null,
      };

      const db = createConnection(server, database);
      server.db[dbName] = db;
      return db;
    },

    async versionString() {
      // Every database on one server runs the same version.
      const first = Object.values(connections())[0];
      return first ? await first.versionString() : null;
    },

    getServerConfig() {
      return server.config;
    },
  };
}
