import { describe, it, expect, vi } from 'vitest'
import { createLocalVue, shallowMount } from '@vue/test-utils'
import Vuex from 'vuex'
import { AppEvent } from '@/common/AppEvent'
import ConfigModal from '@/components/common/modals/ConfigModal.vue'

// The dialog mounts with the app, before the plugin manager is created, so
// there is deliberately no $plugin here.
function mountModal() {
  const localVue = createLocalVue()
  localVue.use(Vuex)
  const store = new Vuex.Store({
    state: { pluginManagerStatus: 'initializing' },
    mutations: {
      status(state: any, value: string) { state.pluginManagerStatus = value },
    },
  })
  const handlers: Record<string, () => void> = {}
  const $modal = { show: vi.fn(), hide: vi.fn() }
  const $noty = { error: vi.fn() }
  const wrapper = shallowMount(ConfigModal as any, {
    localVue,
    store,
    mocks: {
      $modal,
      $noty,
      registerHandlers: (bindings: any[]) => bindings.forEach((b) => { handlers[b.event] = b.handler }),
      unregisterHandlers: vi.fn(),
    },
  })
  return { wrapper, store, handlers, $modal, $noty }
}

describe('ConfigModal', () => {
  it.each([
    ['Appearance', AppEvent.openAppearanceModal, 'themes'],
    ['Manage Plugins', AppEvent.openPluginManager, 'plugins'],
  ])('%s opens the dialog when mounted before the plugin manager exists', (_label, event, page) => {
    const { wrapper, handlers, $modal } = mountModal()

    handlers[event]()

    expect($modal.show).toHaveBeenCalledWith('config-modal')
    expect((wrapper.vm as any).activeId).toBe(page)
  })

  it('reports a plugin system that fails after the dialog is mounted', async () => {
    const { wrapper, store, $noty } = mountModal()
    expect($noty.error).not.toHaveBeenCalled()

    store.commit('status', 'failed-to-initialize')
    await wrapper.vm.$nextTick()

    expect($noty.error).toHaveBeenCalledTimes(1)
  })
})
