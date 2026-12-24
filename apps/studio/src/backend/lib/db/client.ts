// Copyright (c) 2015 The SQLECTRON Team, 2020 Beekeeper Studio team, 2026 Selisik contributors
// SPDX-License-Identifier: GPL-3.0-or-later
import { ConnectionType, IDbConnectionDatabase } from "@/lib/db/types";
import { IDbConnectionServer } from "@/lib/db/backendTypes";
import { BasicDatabaseClient } from "@/lib/db/clients/BasicDatabaseClient";
import { MysqlClient } from "@/lib/db/clients/mysql";
import { MariaDBClient } from "@/lib/db/clients/mariadb";
import { TiDBClient } from "@/lib/db/clients/tidb";
import { StarRocksClient } from "@/lib/db/clients/starrocks";
import { BedrockClient } from "@/lib/db/clients/bedrock";
import { PostgresClient } from "@/lib/db/clients/postgresql";
import { CockroachClient } from "@/lib/db/clients/cockroach";
import { RedshiftClient } from "@/lib/db/clients/redshift";
import { GreengageClient } from "@/lib/db/clients/greengage";
import { SqliteClient } from "@/lib/db/clients/sqlite";
import { SQLServerClient } from "@/lib/db/clients/sqlserver";
import { BigQueryClient } from "@/lib/db/clients/bigquery";
import { RedisClient } from "@/lib/db/clients/redis";

type ClientClass = new (server: IDbConnectionServer, database: IDbConnectionDatabase) => BasicDatabaseClient<any, any>;

/**
 * Database drivers that ship with Selisik. Every driver here is GPL code
 * under src/lib/db/clients.
 */
const clients = new Map<ConnectionType, ClientClass>([
  ['mysql', MysqlClient],
  ['mariadb', MariaDBClient],
  ['tidb', TiDBClient],
  ['starrocks', StarRocksClient],
  ['bedrock', BedrockClient],
  ['postgresql', PostgresClient],
  ['cockroachdb', CockroachClient],
  ['redshift', RedshiftClient],
  ['greengage', GreengageClient],
  ['sqlite', SqliteClient],
  ['sqlserver', SQLServerClient],
  ['bigquery', BigQueryClient],
  ['redis', RedisClient],
]);

export function isSupportedConnectionType(type: string): boolean {
  return clients.has(type as ConnectionType);
}

export const supportedConnectionTypes: ConnectionType[] = [...clients.keys()];

export class ClientError extends Error {
  helpLink = null
  constructor(message: string, helpLink: string = null) {
    super(message)
    this.helpLink = helpLink
  }
}

export function createConnection(server: IDbConnectionServer, database: IDbConnectionDatabase): BasicDatabaseClient<any, any> {
  const Client = clients.get(server.config.client);
  if (!Client) {
    throw new Error(`Selisik does not support "${server.config.client}" connections.`);
  }
  return new Client(server, database);
}
