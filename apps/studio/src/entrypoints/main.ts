// SPDX-License-Identifier: GPL-3.0-or-later
// Electron main process for Selisik.
// Adapted from Beekeeper Studio's GPLv3 src/background.ts (v4.6.2),
// Copyright (C) Beekeeper Studio, Inc. Modified by Selisik contributors, 2026.
import * as fs from 'fs'
import path from 'path'
import os from 'os'
import _ from 'lodash'
import * as electron from 'electron'
import { app, clipboard, ClipboardItem, ipcMain, nativeImage, nativeTheme, protocol } from 'electron'
import log from '@bksLogger'

// eslint-disable-next-line
require('@electron/remote/main').initialize()

import platformInfo from '@/common/platform_info'
import bksConfig from '@/common/bksConfig'
import Connection from '@/common/appdb/Connection'
import Migration from '@/migration/index'
import { IGroupedUserSettings, UserSetting } from '@/common/appdb/models/user_setting'
import NativeMenuBuilder from '@/background/NativeMenuBuilder'
import {
  buildWindow, getActiveWindows, getCurrentWindow, setConfirmWindowClose,
} from '@/background/WindowBuilder'
import { ProtocolBuilder } from '@/background/lib/electron/ProtocolBuilder'
import { safeOpenExternal } from '@/background/lib/electron/safeOpenExternal'
import { initializeSecurity } from '@/backend/lib/security'
import { initializeFileHelpers } from '@/backend/lib/FileHelpers'
import { AppEvent } from '@/common/AppEvent'
import { uuidv4 } from '@/lib/uuid'
import type { UtilProcMessage } from '@/types'

const levels = platformInfo.isDevelopment || platformInfo.debugEnabled ? 'silly' : 'warn'
const logLevel = platformInfo.logLevel || levels
const rawLog: any = log
if (rawLog.transports) {
  rawLog.initialize?.()
  rawLog.transports.console.level = logLevel
  rawLog.transports.file.level = logLevel
}
const mainLog = log.scope('main')
mainLog.info('starting Selisik', platformInfo.appVersion)

// Schemes must be registered before the app is ready.
protocol.registerSchemesAsPrivileged([
  { scheme: 'app', privileges: { secure: true, standard: true, supportFetchAPI: true } },
  { scheme: 'plugin', privileges: { secure: true, standard: true, supportFetchAPI: true } },
  { scheme: 'theme', privileges: { secure: true, standard: true, supportFetchAPI: true } },
])

if (!fs.existsSync(platformInfo.userDirectory)) {
  fs.mkdirSync(platformInfo.userDirectory, { recursive: true })
}

const ormConnection = new Connection(platformInfo.appDbPath, false)
let settings: IGroupedUserSettings
let initPromise: Promise<IGroupedUserSettings> | null = null

// ---------------------------------------------------------------------------
// Utility process: runs database drivers, the app db, plugins and themes.
// Each window gets its own MessagePort into it, tagged with a session id.
// ---------------------------------------------------------------------------
let utilityProcess: Electron.UtilityProcess | null = null
let utilityReady: Promise<void> | null = null
let newWindows: number[] = []

function createUtilityProcess(): Promise<void> {
  if (utilityProcess && utilityReady) return utilityReady

  const proc = electron.utilityProcess.fork(path.join(__dirname, 'utility.js'), [], {
    env: {
      ...process.env,
      bksPlatformInfo: JSON.stringify(platformInfo),
      bksConfigSource: JSON.stringify(bksConfig.source),
    },
    stdio: ['ignore', 'pipe', 'pipe'],
    serviceName: 'Selisik utility',
  })
  utilityProcess = proc

  const utilLog = log.scope('UTILITY')
  proc.stdout?.on('data', (chunk) => utilLog.info(chunk.toString()))
  proc.stderr?.on('data', (chunk) => utilLog.error(chunk.toString()))

  proc.on('exit', async (code) => {
    utilLog.warn('utility process exited', code)
    if (utilityProcess !== proc) return
    utilityProcess = null
    utilityReady = null
    if (code) {
      await createUtilityProcess()
      createAndSendPorts(false, true)
    }
  })

  proc.on('message', (msg: UtilProcMessage) => {
    switch (msg.type) {
      case 'openExternal':
        safeOpenExternal(msg.url)
        break
      case 'configChanged':
        bksConfig.reload(msg.source)
        getActiveWindows().forEach((w) => w.send('bksConfigChanged', msg.source))
        break
    }
  })

  utilityReady = new Promise<void>((resolve) => {
    proc.on('message', (msg: UtilProcMessage) => {
      if (msg.type === 'ready') resolve()
    })
  })
  proc.postMessage({ type: 'init' })
  return utilityReady
}

const closeHooked = new Set<number>()

function createAndSendPorts(onlyNew: boolean, utilDied = false, only?: Electron.WebContents) {
  if (!utilityProcess) return
  getActiveWindows().forEach((w) => {
    if (onlyNew && !newWindows.includes(w.winId)) return
    if (only && w.webContents !== only) return
    const { port1, port2 } = new electron.MessageChannelMain()
    const sId = uuidv4()
    w.sId = sId
    mainLog.info('sending port to renderer', sId)
    utilityProcess.postMessage({ type: 'init', sId }, [port1])
    w.webContents.postMessage('port', { sId, utilDied }, [port2])

    const winId = w.winId
    if (!closeHooked.has(winId)) {
      closeHooked.add(winId)
      w.onClose(() => {
        closeHooked.delete(winId)
        utilityProcess?.postMessage({ type: 'close', sId: w.sId })
      })
    }
    newWindows = _.without(newWindows, winId)
  })
}

// ---------------------------------------------------------------------------
// One-time setup: app db, migrations, settings, menu, protocols.
// ---------------------------------------------------------------------------
function initBasics(): Promise<IGroupedUserSettings> {
  if (!initPromise) {
    initPromise = (async () => {
      ProtocolBuilder.createAppProtocol()
      ProtocolBuilder.createPluginProtocol()
      ProtocolBuilder.createThemeProtocol()

      await ormConnection.connect()
      mainLog.info('running app db migrations')
      await new Migration(ormConnection, process.env.NODE_ENV).run()

      settings = await UserSetting.all()

      new NativeMenuBuilder(electron, settings, bksConfig).initialize()
      initializeSecurity()
      initializeFileHelpers()
      return settings
    })()
  }
  return initPromise
}

async function openWindow(options?: { url?: string }) {
  const s = await initBasics()
  await createUtilityProcess()
  buildWindow(s, options)
}

// ---------------------------------------------------------------------------
// IPC used by the preload bridge.
// ---------------------------------------------------------------------------
// The preload script reads these synchronously so they exist before any renderer code runs.
ipcMain.on('bootstrapSync', (event) => {
  event.returnValue = { platformInfo, bksConfigSource: bksConfig.source }
})

// A window that lost (or never got) its port asks for a new one; only that window is re-wired.
ipcMain.handle('requestPorts', async (event) => {
  if (!utilityProcess || !utilityProcess.pid) {
    utilityProcess = null
    utilityReady = null
  }
  await createUtilityProcess()
  createAndSendPorts(false, false, event.sender)
})

ipcMain.on('ready', () => createAndSendPorts(true))

ipcMain.on(AppEvent.openExternally, (_e, args: any[]) => {
  const url = args?.[0]
  if (url) safeOpenExternal(url)
})

ipcMain.handle('isMaximized', () => getCurrentWindow()?.isMaximized())
ipcMain.handle('isFullscreen', () => getCurrentWindow()?.isFullscreen())
ipcMain.handle('setFullscreen', (_e, value: boolean) => getCurrentWindow()?.setFullscreen(value))
ipcMain.handle('minimizeWindow', () => getCurrentWindow()?.minimizeWindow())
ipcMain.handle('unmaximizeWindow', () => getCurrentWindow()?.unmaximizeWindow())
ipcMain.handle('maximizeWindow', () => getCurrentWindow()?.maximizeWindow())
ipcMain.handle('closeWindow', () => getCurrentWindow()?.closeWindow())

ipcMain.handle('setConfirmWindowClose', async (_e, enabled: boolean) => {
  const s = await initBasics()
  await setConfirmWindowClose(s, enabled)
})

ipcMain.handle('defaultExportPath', (_e, fileName?: string) => {
  let dir: string
  try {
    dir = app.getPath('downloads')
  } catch {
    dir = os.homedir()
  }
  return fileName ? path.join(dir, fileName) : dir
})

// Clipboard: Electron only exposes `clipboard` in the main process, so the
// preload's window.main clipboard helpers forward here.
ipcMain.handle('clipboard:writeText', async (_e, text: string) => {
  await clipboard.writeText(String(text ?? ''))
})

ipcMain.handle('clipboard:readText', async () => {
  return await clipboard.readText()
})

/** Copies an image, given as a data URL or base64, to the clipboard as PNG. */
ipcMain.handle('clipboard:writeImage', async (_e, data: string) => {
  if (typeof data !== 'string' || !data) return false
  const image = data.startsWith('data:')
    ? nativeImage.createFromDataURL(data)
    : nativeImage.createFromBuffer(Buffer.from(data, 'base64'))
  if (image.isEmpty()) return false
  const png = new Blob([new Uint8Array(image.toPNG())], { type: 'image/png' })
  await clipboard.write([new ClipboardItem({ 'image/png': png })])
  return true
})

ipcMain.on('restartApp', () => {
  app.relaunch()
  app.exit(0)
})

nativeTheme.on('updated', () => {
  getActiveWindows().forEach((w) => w.send('systemUsesDarkColors', nativeTheme.shouldUseDarkColors))
})

// ---------------------------------------------------------------------------
// App lifecycle
// ---------------------------------------------------------------------------
app.on('browser-window-created', (_event, window) => {
  newWindows.push(window.id)
})

app.on('window-all-closed', () => {
  // macOS apps usually stay active until the user quits with Cmd+Q.
  if (process.platform !== 'darwin') app.quit()
})

app.on('activate', async (_event, hasVisibleWindows) => {
  if (!hasVisibleWindows) await openWindow()
})

app.on('ready', async () => {
  try {
    // Positional arguments are connection urls or database files.
    const urls: string[] = (platformInfo.parsedArgs?._ || []).map(String)
    if (urls.length > 0) {
      for (const url of urls) await openWindow({ url })
    } else if (getActiveWindows().length === 0) {
      await openWindow()
    }
  } catch (e) {
    mainLog.error('failed to start', e)
    throw e
  }
})

// Open a connection from a file (e.g. ./sqlite.db)
app.on('open-file', async (event, file) => {
  event.preventDefault()
  await app.whenReady()
  await openWindow({ url: file })
})

// Open a connection from a url (e.g. postgres://host)
app.on('open-url', async (event, url) => {
  event.preventDefault()
  await app.whenReady()
  await openWindow({ url })
})

if (platformInfo.isDevelopment) {
  process.on('message', (data) => {
    if (data === 'graceful-exit') app.quit()
  })
  process.on('SIGTERM', () => app.quit())
}
