<template>
  <div class="connection-home">
    <header class="connection-home-header">
      <div class="connection-home-heading">
        <h2>Connections</h2>
        <p>Pick up where you left off, or open a new database.</p>
      </div>
      <div class="connection-home-actions">
        <ImportButton :config="blankConfig" variant="flat">
          Import from URL
        </ImportButton>
        <button
          class="btn btn-primary new-connection-btn"
          type="button"
          @click="$emit('create')"
        >
          <i class="material-icons">add</i>
          New Connection
        </button>
      </div>
    </header>

    <section
      v-for="section in sections"
      :key="section.id"
      class="connection-home-section"
    >
      <h3 class="connection-home-section-title">
        {{ section.title }}
        <span class="count">{{ section.cards.length }}</span>
      </h3>
      <div class="connection-card-grid">
        <div
          v-for="card in section.cards"
          :key="card.key"
          class="connection-card"
          :class="card.colorClass"
          role="button"
          tabindex="0"
          :title="card.tooltip"
          :data-testid="`connection-card-${section.id}`"
          @click="$emit('connect', card.config)"
          @keydown.enter.prevent="$emit('connect', card.config)"
        >
          <div class="connection-card-top">
            <span class="connection-card-icon">
              <database-icon :type="card.type" />
            </span>
            <div class="connection-card-tools">
              <button
                class="connection-card-edit"
                type="button"
                title="Edit connection"
                @click.stop="$emit('edit', card.config)"
                @keydown.enter.stop
              >
                <i class="material-icons">edit</i>
              </button>
              <button
                v-if="section.id === 'recent'"
                class="connection-card-edit connection-card-remove"
                type="button"
                title="Remove from recent"
                @click.stop="removeRecent(card.config)"
                @keydown.enter.stop
              >
                <i class="material-icons">close</i>
              </button>
            </div>
          </div>
          <div class="connection-card-name truncate">
            {{ card.name }}
            <i
              v-if="card.readOnly"
              class="material-icons read-only"
              title="Read Only Mode"
            >lock</i>
          </div>
          <div class="connection-card-subtitle truncate">
            {{ card.subtitle }}
          </div>
          <div class="connection-card-meta">
            <span class="connection-card-type">{{ card.type }}</span>
            <span
              v-if="card.meta"
              class="truncate"
            >{{ card.meta }}</span>
          </div>
        </div>
      </div>
    </section>

    <div
      v-if="!sections.length"
      class="connection-home-empty"
    >
      <div class="connection-home-empty-icon">
        <i class="material-icons-outlined">storage</i>
      </div>
      <h3>No connections yet</h3>
      <p>Add a connection, import one from a URL, or drop a SQLite file here.</p>
    </div>
  </div>
</template>

<script lang="ts">
import Vue from 'vue'
import { mapGetters, mapState } from 'vuex'
import ImportButton from './ImportButton.vue'
import DatabaseIcon from '@/components/common/DatabaseIcon.vue'

const MAX_RECENT = 8
const MAX_SAVED = 8

export default Vue.extend({
  components: { ImportButton, DatabaseIcon },
  props: {
    blankConfig: {
      type: Object,
      required: true,
    },
  },
  computed: {
    ...mapState('data/connections', { connectionConfigs: 'items' }),
    ...mapGetters({
      usedConfigs: 'data/usedconnections/orderedUsedConfigs',
      pinnedConnections: 'pinnedConnections/pinnedConnections',
      privacyMode: 'settings/privacyMode',
    }),
    sections() {
      const result = []
      const pinned = (this.pinnedConnections || []).map((c) => this.toCard(c, null))
      if (pinned.length) {
        result.push({ id: 'pinned', title: 'Pinned', cards: pinned })
      }
      // One card per database: reconnecting to the same file or server adds a
      // new history entry, so keep only the most recent entry for each target.
      const seen = new Set<string>()
      const recent = (this.usedConfigs || [])
        .filter((used) => {
          const saved = this.savedFor(used)
          const key = saved
            ? `saved-${saved.workspaceId}-${saved.id}`
            : `${used.connectionType}-${this.$bks.buildConnectionString(used)}`
          if (seen.has(key)) return false
          seen.add(key)
          return true
        })
        .slice(0, MAX_RECENT)
        .map((used) => this.toCard(used, this.savedFor(used), used.updatedAt))
      if (recent.length) {
        result.push({ id: 'recent', title: 'Recent', cards: recent })
      }
      // Nothing pinned or used yet, e.g. on first launch: show what is saved
      if (!result.length && this.connectionConfigs?.length) {
        const saved = this.connectionConfigs.slice(0, MAX_SAVED).map((c) => this.toCard(c, null))
        result.push({ id: 'saved', title: 'Saved', cards: saved })
      }
      return result
    },
  },
  methods: {
    removeRecent(used) {
      this.$store.dispatch('data/usedconnections/remove', used)
    },
    savedFor(used) {
      if (!used.connectionId || !used.workspaceId) return null
      return this.connectionConfigs.find((c) =>
        c.id === used.connectionId && c.workspaceId === used.workspaceId
      ) || null
    },
    fileName(config) {
      if (['sqlite', 'libsql', 'duckdb'].includes(config.connectionType) && config.defaultDatabase) {
        return window.main.basename(config.defaultDatabase)
      }
      if (config.connectionType === 'sqlanywhere' && config.sqlAnywhereOptions?.mode === 'file' && config.sqlAnywhereOptions?.databaseFile) {
        return window.main.basename(config.sqlAnywhereOptions.databaseFile)
      }
      return null
    },
    fileFolder(config) {
      // Last two folders of a file database's path, so two "demo.db" cards differ
      const file = ['sqlite', 'libsql', 'duckdb'].includes(config.connectionType)
        ? config.defaultDatabase
        : null
      if (!file) return null
      const parts = String(file).split(/[\\/]/).filter(Boolean)
      parts.pop()
      if (!parts.length) return null
      return (parts.length > 2 ? '…/' : '/') + parts.slice(-2).join('/')
    },
    toCard(config, saved, usedAt?: Date) {
      // A recent entry for a saved connection shows the saved one's name and colour
      const display = saved || config
      const connection = this.$bks.simpleConnectionString(display)
      const name = (display.name && display.name.trim()) ||
        this.fileName(display) ||
        connection
      const color = display.labelColor && display.labelColor !== 'default'
        ? `connection-label-color-${display.labelColor}`
        : ''
      return {
        key: `${usedAt ? 'used' : 'saved'}-${config.workspaceId}-${config.id}`,
        config,
        name,
        type: display.connectionType,
        subtitle: this.privacyMode ? '******' : (this.fileFolder(display) || connection),
        tooltip: this.privacyMode ? name : this.$bks.buildConnectionString(display),
        meta: usedAt ? this.$bks.timeAgo(usedAt) : null,
        readOnly: !!display.readOnlyMode,
        colorClass: color,
      }
    },
  },
})
</script>
