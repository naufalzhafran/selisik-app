// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Selisik contributors
// Every request the renderer can send to the utility process, by name.
import { AppDbHandlers } from '@/handlers/appDbHandlers'
import { ConfigHandlers } from '@/handlers/configHandlers'
import { DriverDepHandlers } from '@/handlers/driverDepHandlers'
import { FileHandlers } from '@/handlers/fileHandlers'
import { FormatterPresetHandlers } from '@/handlers/formatterPresetHandlers'
import { GeneratorHandlers } from '@/handlers/generatorHandlers'
import { LockHandlers } from '@/handlers/lockHandlers'
import { PluginHandlers } from '@/handlers/pluginHandlers'
import { QueryHandlers } from '@/handlers/queryHandlers'
import { TabHistoryHandlers } from '@/handlers/tabHistoryHandlers'
import { TempHandlers } from '@/handlers/tempHandlers'
import { ThemeHandlers } from '@/handlers/themeHandlers'
import { WorkspaceHandlers } from '@/handlers/workspaceHandlers'
import { ConnHandlers } from './connHandlers'
import { ExportHandlers } from './exportHandlers'
import { ToolHandlers } from './toolHandlers'

export type Handler = (args: any) => Promise<any> | any

export const handlers: Record<string, Handler> = {
  ...ConnHandlers,
  ...QueryHandlers,
  ...GeneratorHandlers,
  ...ExportHandlers,
  ...AppDbHandlers,
  ...ConfigHandlers,
  ...DriverDepHandlers,
  ...FileHandlers,
  ...FormatterPresetHandlers,
  ...LockHandlers,
  ...PluginHandlers,
  ...TabHistoryHandlers,
  ...TempHandlers,
  ...ThemeHandlers,
  ...WorkspaceHandlers,
  ...ToolHandlers,
}
