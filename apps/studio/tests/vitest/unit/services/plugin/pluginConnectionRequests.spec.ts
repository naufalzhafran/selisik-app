import { readFileSync } from 'fs'
import { resolve } from 'path'
import { describe, it, expect, vi } from 'vitest'
// Every db client loads through this, which fails under jsdom and isn't needed.
vi.mock('@/backend/lib/connection-provider', () => ({ default: {} }))

import { ConnHandlers } from '@/backend/handlers/connHandlers'

// WebPluginLoader reads PointerEvent when it loads, which jsdom may not have.
;(globalThis as any).PointerEvent = (globalThis as any).PointerEvent ?? (globalThis as any).MouseEvent
const { default: WebPluginLoader } = await import('@/services/plugin/web/WebPluginLoader')

const KEYS = [{ fromTable: 'film', fromColumn: 'language_id', toTable: 'language', toColumn: 'language_id' }]

function setup() {
  // Rejects unknown names the way the utility process does.
  const send = vi.fn(async (name: string, _args?: any) => {
    if (!(name in ConnHandlers)) throw new Error(`Invalid handler name: ${name}`)
    return KEYS
  })
  const loader: any = new WebPluginLoader({
    manifest: {
      id: 'erd', name: 'erd', author: 'test', description: '', version: '1.0.0',
      capabilities: { views: [], menu: [] },
    },
    store: { addTabTypeConfigs() {} },
    utility: { send },
    log: { info() {}, warn() {}, error() {}, debug() {} },
    appVersion: '6.3.5',
    fileHelpers: {},
    noty: { success() {}, error() {}, warning() {}, info() {} },
    confirm: async () => true,
  } as any)
  const postMessage = vi.fn()
  const iframe = { contentWindow: { postMessage } } as unknown as HTMLIFrameElement
  loader.registerViewInstance({ iframe, context: {} })
  return { loader, iframe, postMessage, send }
}

describe('plugin requests to the database connection', () => {
  it.each(['getOutgoingKeys', 'getTableKeys', 'getIncomingKeys'])(
    '%s returns the foreign keys (ER Diagram relationships)',
    async (name) => {
      const { loader, iframe, postMessage, send } = setup()

      await loader.handleViewRequest({ id: '1', name, args: { table: 'film', schema: 'public' } }, iframe)

      expect(send).toHaveBeenCalledWith(expect.any(String), { table: 'film', schema: 'public' })
      const [reply] = postMessage.mock.calls[0]
      expect(reply.error).toBeUndefined()
      expect(reply.result).toEqual(KEYS)
    }
  )

  it('only uses connection handlers that exist', () => {
    const source = readFileSync(resolve(process.cwd(), 'src/services/plugin/web/WebPluginLoader.ts'), 'utf8')
    const names = [...source.matchAll(/['"](conn\/\w+)['"]/g)].map((m) => m[1])

    expect(names.length).toBeGreaterThan(0)
    expect(names.filter((name) => !(name in ConnHandlers))).toEqual([])
  })
})
