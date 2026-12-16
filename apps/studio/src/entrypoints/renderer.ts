// SPDX-License-Identifier: GPL-3.0-or-later
// Renderer (window) entrypoint for Selisik.
// Adapted from Beekeeper Studio's GPLv3 src/main.ts (v4.6.2),
// Copyright (C) Beekeeper Studio, Inc. Modified by Selisik contributors, 2026.
// Uint8Array hex/base64 methods (not in every Chromium the app ships with)
import 'core-js/actual/typed-array/from-base64'
import 'core-js/actual/typed-array/from-hex'
import 'core-js/actual/typed-array/to-base64'
import 'core-js/actual/typed-array/to-hex'
import Vue from 'vue'
import VueHotkey from 'v-hotkey'
import VModal from 'vue-js-modal'
import VTooltip from 'v-tooltip'
import 'xel/xel'
import { TabulatorFull as Tabulator } from 'tabulator-tables'
import '@/filters/pretty-bytes-filter'
import PortalVue from 'portal-vue'
import 'typeface-roboto'
import 'typeface-source-code-pro'
import '@/assets/styles/app.scss'
import $ from 'jquery'
import _ from 'lodash'
import xlsx from 'xlsx'
import TimeAgo from 'javascript-time-ago'
import en from 'javascript-time-ago/locale/en'
import VueClipboard from 'vue-clipboard2'
import { VueKeyboardTrapDirectivePlugin } from '@pdanpdan/vue-keyboard-trap'

import '@/common/initializers/big_int_initializer'
import rawLog from '@bksLogger'
import store from '@/store/index'
import ConfigPlugin from '@/plugins/ConfigPlugin'
import BeekeeperPlugin from '@/plugins/BeekeeperPlugin'
import SettingsPlugin from '@/plugins/SettingsPlugin'
import NotyPlugin from '@/plugins/NotyPlugin'
import ProductTourPlugin from '@/plugins/ProductTourPlugin'
import { VueElectronPlugin } from '@/lib/NativeWrapper'
import AppEventHandler from '@/lib/events/AppEventHandler'
import { AppEventMixin } from '@/common/AppEvent'
import { UtilityConnection } from '@/lib/utility/UtilityConnection'
import { ThemeRenderer } from '@/lib/theme/ThemeRenderer'
import { HeaderSortTabulatorModule } from '@/plugins/HeaderSortTabulatorModule'
import { KeyListenerTabulatorModule } from '@/plugins/KeyListenerTabulatorModule'
import { ForeignCacheTabulatorModule } from '@/plugins/ForeignCacheTabulatorModule'
import { PersistenceGuardTabulatorModule } from '@/plugins/PersistenceGuardTabulatorModule'
import ClipboardRangeModule from '@/plugins/ClipboardRangeModule'
import { CustomEditTriggerModule } from '@/plugins/CustomEditTriggerModule'
import WebPluginManager from '@/services/plugin/web/WebPluginManager'
import PluginStoreService from "@/services/plugin/web/PluginStoreService"
import App from '@/App.vue' // keep last

const log = rawLog.scope('renderer')

// Main hands us the resolved log level through platformInfo.
const level = window.platformInfo?.logLevel
const anyLog: any = rawLog
if (level && anyLog.transports) {
  anyLog.transports.console.level = level
  if (anyLog.transports.ipc) anyLog.transports.ipc.level = level
}

function registerLodashMixins() {
  _.mixin({
    deepMapKeys(obj, fn) {
      const x = {}
      _.forOwn(obj, (rawV, k) => {
        let v = rawV
        if (_.isPlainObject(v)) {
          v = (_ as any).deepMapKeys(v, fn)
        } else if (_.isArray(v)) {
          v = v.map((item) => (_ as any).deepMapKeys(item, fn))
        }
        x[fn(v, k)] = v
      })
      return x
    },
  })
}

function configureTabulator() {
  Tabulator.defaultOptions.layout = 'fitDataFill'
  Tabulator.defaultOptions.popupContainer = '.beekeeper-studio-wrapper'
  Tabulator.defaultOptions.headerSortClickElement = 'icon'
  Tabulator.registerModule([
    HeaderSortTabulatorModule,
    KeyListenerTabulatorModule,
    ForeignCacheTabulatorModule,
    PersistenceGuardTabulatorModule,
    ClipboardRangeModule,
    CustomEditTriggerModule,
  ] as any)
}

function registerVuePlugins() {
  Vue.config.devtools = window.platformInfo.isDevelopment
  Vue.config.productionTip = false
  Vue.mixin(AppEventMixin)
  Vue.mixin({
    methods: {
      ctrlOrCmd(key) {
        return this.$config.isMac ? `meta+${key}` : `ctrl+${key}`
      },
      // codemirror syntax
      cmCtrlOrCmd(key: string) {
        return this.$config.isMac ? `Cmd-${key}` : `Ctrl-${key}`
      },
      ctrlOrCmdShift(key) {
        return this.$config.isMac ? `meta+shift+${key}` : `ctrl+shift+${key}`
      },
      selectChildren(element) {
        window.getSelection()?.selectAllChildren(element)
      },
    },
  })

  Vue.use(VueHotkey)
  Vue.use(VTooltip, { defaultHtml: false })
  Vue.use(VModal)
  Vue.use(VueClipboard)
  Vue.use(ConfigPlugin)
  Vue.use(BeekeeperPlugin)
  Vue.use(SettingsPlugin)
  Vue.use(VueElectronPlugin)
  Vue.use(PortalVue)
  Vue.use(NotyPlugin, {
    timeout: 2300,
    progressBar: true,
    layout: 'bottomRight',
    theme: 'mint',
    closeWith: ['button', 'click'],
  })
  Vue.use(VueKeyboardTrapDirectivePlugin)
  Vue.use(ProductTourPlugin)
}

/** Receive this window's MessagePort into the utility process from the preload script. */
function connectUtility(): UtilityConnection {
  const util = new UtilityConnection()
  Vue.prototype.$util = util
  window.addEventListener('message', (event) => {
    if (event.source !== window || event.data?.type !== 'port') return
    const [port] = event.ports
    log.info('received utility port', event.data.sId)
    util.setPort(port, event.data.sId)
  })
  return util
}

async function startPlugins(app: Vue, util: UtilityConnection) {
  const pluginStore = new PluginStoreService(store, {
    emit: (event, ...args) => app.$root.$emit(event.toString(), ...args),
    on: (event, listener) => app.$root.$on(event.toString(), listener),
    off: (event, listener) => app.$root.$off(event.toString(), listener),
  })
  const manager = new WebPluginManager({
    utilityConnection: util,
    pluginStore,
    appVersion: window.platformInfo.appVersion,
    fileHelpers: window.main.fileHelpers,
    noty: app.$noty as any,
    confirm: (title, message, options) => app.$confirm(title, message, options),
  })
  Vue.prototype.$plugin = manager
  Vue.prototype.$bksPlugin = manager
  window.bksPlugin = manager

  store.commit('webPluginManagerStatus', 'initializing')
  try {
    await manager.initialize()
    store.commit('webPluginManagerStatus', 'ready')
  } catch (e) {
    log.error('plugins failed to initialize', e)
    store.commit('webPluginManagerStatus', 'failed-to-initialize')
  }
}

void (async () => {
  try {
    log.info('booting', window.platformInfo.appVersion)
    registerLodashMixins()
    TimeAgo.addLocale(en)
    configureTabulator()
    ;(window as any).$ = $
    ;(window as any).jQuery = $
    ;(window as any).XLSX = xlsx
    registerVuePlugins()

    const util = connectUtility()

    // These queue until the utility port arrives (the first send requests it).
    await store.dispatch('settings/initializeSettings')
    await store.dispatch('initRootStates').catch((e) => log.error('initRootStates failed', e))

    const app = new Vue({
      render: (h) => h(App),
      store,
    })

    new AppEventHandler(app).registerCallbacks()

    // Applies the chosen theme and light/dark appearance, and follows changes.
    const themes = new ThemeRenderer({
      store,
      utility: util,
      bus: {
        emit: (event, ...args) => app.$emit(event, ...args),
        on: (event, listener) => app.$on(event, listener),
        off: (event, listener) => app.$off(event, listener),
      },
    })
    themes.initialize().catch((e) => log.error('theme initialization failed', e))

    app.$mount('#app')

    startPlugins(app, util)
  } catch (err) {
    log.error('error initializing app', err)
    throw err
  }
})()
