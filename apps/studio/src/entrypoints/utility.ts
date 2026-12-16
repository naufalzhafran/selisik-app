// SPDX-License-Identifier: GPL-3.0-or-later
// Electron utility process for Selisik: database drivers, app db, plugins, themes.
// Adapted from Beekeeper Studio's GPLv3 src/utility.ts (v4.6.2),
// Copyright (C) Beekeeper Studio, Inc. Modified by Selisik contributors, 2026.
import { MessagePortMain } from 'electron'
import rawLog from '@bksLogger'
import ORMConnection from '@/common/appdb/Connection'
import platformInfo from '@/common/platform_info'
import bksConfig from '@/common/bksConfig'
import globals from '@/common/globals'
import { newState, removeState, state } from '@/handlers/handlerState'
import { context } from '@/handlers/handlerContext'
import ExtensionFileManager from '@/services/extension/ExtensionFileManager'
import PluginManager from '@/services/plugin/PluginManager'
import { BundledPluginModule, ConfigurationModule, RegistryModule } from '@/services/plugin/modules'
import { ThemeManager } from '@/services/theme/ThemeManager'
import { ThemeAutoUpdateModule } from '@/services/theme/modules/ThemeAutoUpdateModule'
import { ThemeConfigurationModule } from '@/services/theme/modules/ThemeConfigurationModule'
import { ThemeFileChangedModule } from '@/services/theme/modules/ThemeFileChangedModule'
import { handlers } from '@/backend/handlers'

const log = rawLog.scope('UtilityProcess')

interface Reply {
  id: string
  type: 'reply' | 'error'
  data?: any
  error?: string
  stack?: string
  errorName?: string
  errorCode?: string
  errorDetail?: string
  errorHint?: string
}

let ormConnection: ORMConnection

process.parentPort.on('message', async ({ data, ports }) => {
  const { type, sId } = data
  switch (type) {
    case 'init':
      if (ports && ports.length > 0) {
        initState(sId, ports[0])
      } else {
        await init()
      }
      break
    case 'close':
      log.info('closing session', sId)
      try {
        state(sId)?.port?.close()
      } catch (e) {
        log.debug('port already closed', e)
      }
      await removeState(sId)
      break
    default:
      log.error('unrecognized message from main process', type)
  }
})

async function runHandler(id: string, name: string, args: any) {
  const reply: Reply = { id, type: 'reply' }
  const handler = handlers[name]

  if (handler) {
    try {
      reply.data = await handler(args)
    } catch (e) {
      reply.type = 'error'
      reply.stack = e?.stack
      reply.error = e?.message ?? String(e)
      reply.errorName = e?.name
      reply.errorCode = e?.code
      reply.errorDetail = e?.detail
      reply.errorHint = e?.hint
    }
  } else {
    reply.type = 'error'
    reply.error = `Invalid handler name: ${name}`
  }

  state(args?.sId)?.port?.postMessage(reply)
}

function initState(sId: string, port: MessagePortMain) {
  newState(sId)
  state(sId).port = port
  port.on('message', ({ data }) => {
    const { id, name, args } = data
    runHandler(id, name, args)
  })
  port.start()
}

async function initPlugins() {
  const pluginManager = new PluginManager({
    appVersion: platformInfo.appVersion,
    fileManager: new ExtensionFileManager({ root: platformInfo.pluginsDirectory }),
  })
  pluginManager.registerModules([
    RegistryModule.with({ config: bksConfig }),
    ConfigurationModule.with({ config: bksConfig }),
    BundledPluginModule,
  ])
  context.pluginManager = pluginManager

  const themeManager = new ThemeManager({
    fileManager: new ExtensionFileManager({ root: platformInfo.themesDirectory }),
  })
  themeManager.registerModules([
    ThemeConfigurationModule.with({ config: bksConfig }),
    ThemeAutoUpdateModule.with({ config: bksConfig }),
    ThemeFileChangedModule,
  ])
  context.themeManager = themeManager

  // Plugin and theme failures must never stop the app from starting.
  await Promise.all([
    pluginManager.initialize().catch((e) => log.error('plugin manager failed to start', e)),
    themeManager.initialize().catch((e) => log.error('theme manager failed to start', e)),
  ])
}

async function init() {
  ormConnection = new ORMConnection(platformInfo.appDbPath, false)
  await ormConnection.connect()

  // Tell main we're ready before plugins load: windows can open meanwhile,
  // and `plugin/waitForInit` lets the renderer wait for plugins when it needs them.
  process.parentPort.postMessage({ type: 'ready' })

  log.info(`loading plugins (${globals.plugins.ensureInstalled.length} bundled)`)
  await initPlugins()
}
