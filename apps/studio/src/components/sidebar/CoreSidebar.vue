<template>
  <div class="sidebar-wrap row">
    <div class="tab-content">
      <!-- Tables: the main tree -->
      <div
        class="tab-pane active show"
        id="tab-tables"
      >
        <surreal-namespace-dropdown
          v-if="connectionType === 'surrealdb'"
          @namespaceSelected="namespaceSelected"
        />
        <database-dropdown
          @databaseSelected="databaseSelected"
        />
        <table-list />
      </div>
    </div>

    <!-- Saved queries and history: collapsible sections under the tree -->
    <div
      v-if="!minimalMode"
      class="sidebar-sections"
      :class="{ 'has-open': activeItem !== 'tables' }"
    >
      <div
        v-for="section in sections"
        :key="section.id"
        class="sidebar-section"
        :class="{ open: activeItem === section.id }"
      >
        <button
          type="button"
          class="sidebar-section-header"
          :aria-expanded="activeItem === section.id"
          :title="section.title"
          @click.prevent="toggleSection(section.id)"
        >
          <i class="material-icons chevron">{{ activeItem === section.id ? 'expand_more' : 'chevron_right' }}</i>
          <i class="material-icons">{{ section.icon }}</i>
          <span>{{ section.label }}</span>
        </button>
        <div
          v-if="activeItem === section.id"
          class="sidebar-section-body"
        >
          <favorite-list
            v-if="section.id === 'queries'"
            embedded
          />
          <history-list
            v-else
            embedded
          />
        </div>
      </div>
    </div>
  </div>
</template>

<script>
  import _ from 'lodash'
  import TableList from './core/TableList.vue'
  import HistoryList from './core/HistoryList.vue'
  import FavoriteList from './core/FavoriteList.vue'
  import DatabaseDropdown from './core/DatabaseDropdown.vue'
  import SurrealNamespaceDropdown from './core/SurrealNamespaceDropdown.vue'

  import { mapState, mapGetters, mapActions } from 'vuex'
  import rawLog from '@bksLogger'

  const log = rawLog.scope('core-sidebar')

  export default {
    components: { TableList, DatabaseDropdown, HistoryList, FavoriteList, SurrealNamespaceDropdown},
    data() {
      return {
        tableLoadError: null,
        selectedTable: null,
        filterQuery: null,
        allExpanded: null,
        allCollapsed: null,
      }
    },
    computed: {
      sections() {
        return [
          { id: 'queries', label: 'Saved queries', icon: 'code', title: 'Saved queries' },
          { id: 'history', label: 'History', icon: 'history', title: 'Run history' },
        ]
      },
      filteredTables() {
        if (!this.filterQuery) {
          return this.tables
        }
        const startsWithFilter = _(this.tables)
          .filter((item) => _.startsWith(item.name, this.filterQuery))
          .value()
        const containsFilter = _(this.tables)
          .difference(startsWithFilter)
          .filter((item) => item.name.includes(this.filterQuery))
          .value()
        return _.concat(startsWithFilter, containsFilter)
      },
      ...mapState("sidebar", {
        "activeItem": "globalSidebarActiveItem",
        "sidebarShown": "primarySidebarOpen",
      }),
      ...mapState(['tables', 'database', 'connectionType']),
      ...mapGetters(['minimalMode']),
    },
    created() {
      // Apply the configured default tab on first connect. A previously stored
      // user choice wins, so this is a no-op once the user has switched tabs.
      this.applyDefaultGlobalSidebarActiveItem(this.$bksConfig.ui.layout.defaultGlobalSidebarItem)
    },
    watch: {
      minimalMode() {
        if (this.minimalMode) {
          this.setActiveItem('tables')
        }
      },
    },
    methods: {
      toggleSection(id) {
        this.setActiveItem(this.activeItem === id ? 'tables' : id)
      },
      async databaseSelected(db) {
        log.info("Pool database selected", db)
        this.$store.dispatch('changeDatabase', db).catch((e) => {
          this.$noty.error(e.message);
        })
        this.allExpanded = false
      },
      async namespaceSelected(ns) {
        log.info("Pool namespace selected", ns);
        this.$store.dispatch('changeNamespace', ns).catch((e) => {
          this.$noty.error(e.message);
        })
      },
      async disconnect() {
        await this.$store.dispatch('disconnect')
        this.$noty.success("Successfully Disconnected")
      },
      ...mapActions({
        setActiveItem: "sidebar/setGlobalSidebarActiveItem",
        setPrimarySidebarOpen: "sidebar/setPrimarySidebarOpen",
        applyDefaultGlobalSidebarActiveItem: "sidebar/applyDefaultGlobalSidebarActiveItem",
      }),
    }
  }
</script>
