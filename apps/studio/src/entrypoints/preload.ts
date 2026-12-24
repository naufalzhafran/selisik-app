// SPDX-License-Identifier: GPL-3.0-or-later
// Preload bridge for Selisik: the only way the renderer reaches Electron and Node.
// Adapted from Beekeeper Studio's GPLv3 src/preload.ts (v4.6.2),
// Copyright (C) Beekeeper Studio, Inc. Modified by Selisik contributors, 2026.
import { contextBridge, ipcRenderer, shell, webUtils } from 'electron'
import path from 'path'
import { execSync } from 'child_process'
import { osUsername } from '@/lib/osUsername'
import { AppEvent } from '@/common/AppEvent'
import type { SaveFileOptions } from '@/backend/lib/FileHelpers'

// eslint-disable-next-line
const remote = require('@electron/remote')

const { platformInfo, bksConfigSource } = ipcRenderer.sendSync('bootstrapSync')

const appEvents = Object.values<string>(AppEvent)

// Window state events are sent on a per-session channel (e.g. `maximize-<sId>`).
// The session id only arrives with the utility port, so remember the callbacks
// and subscribe whenever a new session id comes in.
let sessionId: string | null = null
const sessionListeners: Array<{ name: string, callback: () => void }> = []
const sessionSubscriptions: Array<{ channel: string, fn: (...args: any[]) => void }> = []

function subscribeSessionListeners() {
  sessionSubscriptions.forEach(({ channel, fn }) => ipcRenderer.removeListener(channel, fn))
  sessionSubscriptions.length = 0
  if (!sessionId) return
  sessionListeners.forEach(({ name, callback }) => {
    const channel = `${name}-${sessionId}`
    const fn = () => callback()
    ipcRenderer.on(channel, fn)
    sessionSubscriptions.push({ channel, fn })
  })
}

function onSessionEvent(name: string, callback: () => void) {
  sessionListeners.push({ name, callback })
  subscribeSessionListeners()
}

// Hand each utility-process port to the page, which owns the connection.
ipcRenderer.on('port', (event, { sId, utilDied }) => {
  sessionId = sId
  subscribeSessionListeners()
  window.postMessage({ type: 'port', sId }, '*', event.ports)
  if (utilDied) ipcRenderer.emit('utilDied')
})

export const api = {
  isReady() {
    ipcRenderer.send('ready')
  },
  requestPorts() {
    ipcRenderer.invoke('requestPorts')
  },
  send(event: AppEvent, name: string, arg?: any) {
    if (!appEvents.includes(event)) return
    ipcRenderer.send(event, name, arg)
  },
  on(event: AppEvent, bind: (...args: any[]) => void) {
    if (!appEvents.includes(event)) return
    ipcRenderer.on(event, bind)
  },
  onUtilDied(bind: (...args: any[]) => void) {
    ipcRenderer.on('utilDied', bind)
  },
  triggerRestart() {
    ipcRenderer.send('restartApp')
  },
  onBksConfigChanged(callback: (source: any) => void) {
    ipcRenderer.on('bksConfigChanged', (_e, source) => callback(source))
  },
  onSystemUsesDarkColors(callback: (dark: boolean) => void) {
    ipcRenderer.on('systemUsesDarkColors', (_e, dark) => callback(dark))
  },
  onWindowFocused(callback: (focused: boolean) => void) {
    ipcRenderer.on('windowFocused', (_e, focused) => callback(focused))
  },
  onMaximize(callback: () => void) {
    onSessionEvent('maximize', callback)
  },
  onUnmaximize(callback: () => void) {
    onSessionEvent('unmaximize', callback)
  },
  onEnterFullscreen(callback: () => void) {
    onSessionEvent('enter-full-screen', callback)
  },
  onLeaveFullscreen(callback: () => void) {
    onSessionEvent('leave-full-screen', callback)
  },

  // Window
  async isMaximized(): Promise<boolean> {
    return await ipcRenderer.invoke('isMaximized')
  },
  async isFullscreen(): Promise<boolean> {
    return await ipcRenderer.invoke('isFullscreen')
  },
  async setFullScreen(value: boolean) {
    await ipcRenderer.invoke('setFullscreen', value)
  },
  async minimizeWindow() {
    await ipcRenderer.invoke('minimizeWindow')
  },
  async unmaximizeWindow() {
    await ipcRenderer.invoke('unmaximizeWindow')
  },
  async maximizeWindow() {
    await ipcRenderer.invoke('maximizeWindow')
  },
  async closeWindow() {
    await ipcRenderer.invoke('closeWindow')
  },
  setWindowTitle(title: string) {
    ipcRenderer.send('setWindowTitle', title)
  },
  setWindowListenerCount(type: string, count: number) {
    ipcRenderer.send(AppEvent.windowListenerCount, type, count)
  },
  respondWindowClose(prevented: boolean) {
    ipcRenderer.send(AppEvent.windowCloseResponse, prevented)
  },
  async setConfirmWindowClose(enabled: boolean) {
    await ipcRenderer.invoke('setConfirmWindowClose', enabled)
  },
  sendUserActive() {
    ipcRenderer.send('userActive')
  },

  // Native menu
  enableConnectionMenuItems() {
    ipcRenderer.send('enable-connection-menu-items')
  },
  disableConnectionMenuItems() {
    ipcRenderer.send('disable-connection-menu-items')
  },
  addNativeMenuItem(item: any) {
    ipcRenderer.send('add-native-menu-item', item)
  },
  removeNativeMenuItem(id: string) {
    ipcRenderer.send('remove-native-menu-item', id)
  },

  // Links, files and dialogs
  openExternally(link: string) {
    ipcRenderer.send(AppEvent.openExternally, [link])
  },
  openLink(link: string) {
    ipcRenderer.send(AppEvent.openExternally, [link])
  },
  showItemInFolder(p: string) {
    shell.showItemInFolder(p)
  },
  showOpenDialogSync(args: any) {
    return remote.dialog.showOpenDialogSync(args)
  },
  showSaveDialogSync(args: any) {
    return remote.dialog.showSaveDialogSync(args)
  },
  getPathForFile(file: File): string {
    return webUtils.getPathForFile(file)
  },
  async defaultExportPath(fileName?: string): Promise<string> {
    return await ipcRenderer.invoke('defaultExportPath', fileName)
  },
  fileHelpers: {
    async save(options: SaveFileOptions): Promise<boolean> {
      return await ipcRenderer.invoke('fileHelpers:save', options)
    },
  },
  join(...paths: string[]): string {
    return path.join(...paths)
  },
  basename(p: string, ext?: string): string {
    return path.basename(p, ext)
  },

  // Clipboard
  // Electron's clipboard API only exists in the main process; these forward
  // to the handlers in main.ts.
  async writeTextToClipboard(text: string): Promise<void> {
    await ipcRenderer.invoke('clipboard:writeText', text)
  },
  async readTextFromClipboard(): Promise<string> {
    return await ipcRenderer.invoke('clipboard:readText')
  },
  /** Copies an image, given as a data URL or base64, to the clipboard as PNG. */
  async writeImageToClipboard(data: string): Promise<boolean> {
    return await ipcRenderer.invoke('clipboard:writeImage', data)
  },

  // System
  async fetchUsername(): Promise<string> {
    return osUsername()
  },
  hasSshKeysPlug() {
    return execSync('snapctl is-connected ssh-keys')
  },
}

contextBridge.exposeInMainWorld('main', api)
contextBridge.exposeInMainWorld('platformInfo', platformInfo)
contextBridge.exposeInMainWorld('bksConfigSource', bksConfigSource)
