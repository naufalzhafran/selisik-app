// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2020-2024 Beekeeper Studio, Inc. (GPLv3 Community Edition), 2026 Selisik contributors
import { CsvExporter, Export, JsonExporter, JsonLineExporter, SqlExporter } from "@/lib/export";
import { ExportStatus, StartExportOptions } from "@/lib/export/models";
import { uuidv4 } from "@/lib/uuid";
import { checkConnection, errorMessages, state } from "@/handlers/handlerState";
import rawLog from "@bksLogger";

const log = rawLog.scope('exportHandlers');

const exporters = {
  csv: CsvExporter,
  json: JsonExporter,
  sql: SqlExporter,
  jsonl: JsonLineExporter,
};

function getExporter(id: string, sId: string): Export {
  const exporter = state(sId).exports.get(id);
  if (!exporter) throw new Error(errorMessages.noExport);
  return exporter;
}

async function run(id: string, sId: string) {
  const exporter = getExporter(id, sId);
  exporter.onProgress((progress) => {
    state(sId)?.port?.postMessage({ type: `onExportProgress/${id}`, input: progress });
  });
  await exporter.exportToFile();
}

type Args<T = Record<string, any>> = T & { sId: string };

export const ExportHandlers: Record<string, (args: Args<any>) => Promise<any>> = {
  'export/add': async function({ options, sId }: Args<{ options: StartExportOptions & { managerNotify?: boolean } }>) {
    checkConnection(sId);
    const Exporter = exporters[options.exporter];
    if (!Exporter) throw new Error(`Unknown export format: ${options.exporter}`);

    const exporter = new Exporter(
      options.filePath,
      state(sId).connection,
      options.table,
      options.query,
      options.queryName,
      options.filters || [],
      options.options,
      options.outputOptions,
      options.managerNotify ?? true,
    );
    const id = uuidv4();
    state(sId).exports.set(id, exporter);
    return id;
  },

  'export/remove': async function({ id, sId }: Args<{ id: string }>) {
    state(sId).exports.delete(id);
  },

  'export/removeInactive': async function({ sId }: Args) {
    state(sId).exports = new Map(
      [...state(sId).exports.entries()].filter(([_id, exp]) => exp.status === ExportStatus.Exporting)
    );
    return [...state(sId).exports.keys()];
  },

  'export/status': async function({ id, sId }: Args<{ id: string }>) {
    return getExporter(id, sId).status;
  },

  'export/error': async function({ id, sId }: Args<{ id: string }>) {
    return getExporter(id, sId).error;
  },

  'export/name': async function({ id, sId }: Args<{ id: string }>) {
    const exporter = getExporter(id, sId);
    return exporter.table ? exporter.table.name : exporter.queryName;
  },

  'export/start': async function({ id, sId }: Args<{ id: string }>) {
    await run(id, sId);
  },

  /** Runs several exports one after another; a failure doesn't stop the rest. */
  'export/batch': async function({ ids, sId }: Args<{ ids: string[] }>) {
    for (const id of ids) {
      try {
        await run(id, sId);
      } catch (e) {
        log.warn(`Export ${id} failed`, e);
      }
    }
  },

  'export/retryFailed': async function({ sId }: Args) {
    const failed = [...state(sId).exports.entries()]
      .filter(([_id, exp]) => exp.status === ExportStatus.Error)
      .map(([id]) => id);
    for (const id of failed) {
      try {
        await run(id, sId);
      } catch (e) {
        log.warn(`Retrying export ${id} failed`, e);
      }
    }
  },

  'export/cancel': async function({ id, sId }: Args<{ id: string }>) {
    return getExporter(id, sId).abort();
  },
};
