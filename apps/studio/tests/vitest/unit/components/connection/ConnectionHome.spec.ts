import { describe, expect, it } from "vitest";
import { createLocalVue, shallowMount } from "@vue/test-utils";
import Vuex from "vuex";
import ConnectionHome from "@/components/connection/ConnectionHome.vue";

const demo = { id: 1, workspaceId: -1, name: "Demo Database", connectionType: "redis" };

function mountHome({ saved = [], used = [], pinned = [] }: Record<string, any[]>) {
  const localVue = createLocalVue();
  localVue.use(Vuex);
  const store = new Vuex.Store({
    modules: {
      "data/connections": { namespaced: true, state: { items: saved } },
      "data/usedconnections": { namespaced: true, getters: { orderedUsedConfigs: () => used } },
      pinnedConnections: { namespaced: true, getters: { pinnedConnections: () => pinned } },
      settings: { namespaced: true, getters: { privacyMode: () => false } },
    },
  });
  return shallowMount(ConnectionHome, {
    localVue,
    store,
    propsData: { blankConfig: {} },
    mocks: {
      $bks: {
        simpleConnectionString: () => "localhost",
        buildConnectionString: (c) => `localhost/${c.name}`,
        timeAgo: () => "just now",
      },
    },
  });
}

const titles = (wrapper) =>
  wrapper.findAll(".connection-home-section-title").wrappers.map((w) => w.text().split(/\s/)[0]);

describe("ConnectionHome", () => {
  it("lists saved connections before anything was used, as on first launch", async () => {
    const wrapper = mountHome({ saved: [demo] });

    expect(titles(wrapper)).toEqual(["Saved"]);
    expect(wrapper.text()).not.toContain("No connections yet");

    await wrapper.find('[data-testid="connection-card-saved"]').trigger("click");
    expect(wrapper.emitted("connect")[0]).toEqual([demo]);
  });

  it("only lists recent connections once there are any", () => {
    const wrapper = mountHome({ saved: [demo], used: [{ ...demo, id: 9, connectionId: 1, updatedAt: new Date() }] });
    expect(titles(wrapper)).toEqual(["Recent"]);
  });

  it("says so when there are no connections at all", () => {
    expect(mountHome({}).text()).toContain("No connections yet");
  });
});
