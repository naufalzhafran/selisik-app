import { describe, expect, it, vi } from "vitest";
import Vue from "vue";
import { mutationsFor, utilActionsFor } from "@/store/modules/data/DataModuleBase";

function localContext(items, send) {
  const state = { items, loading: false, error: null, pendingSaveIds: [] };
  const mutations = mutationsFor();
  const actions = utilActionsFor("connection");
  const context = {
    state,
    commit(type, payload) {
      mutations[type](state, payload);
    },
    dispatch(name, payload) {
      if (name === "mutate") {
        mutations[payload.type](state, payload.data);
      }
    },
  };
  Vue.prototype.$util = { send };
  return { state, context, actions };
}

describe("saveMany rollback", () => {
  it("restores the previous local rows when a save fails", async () => {
    const send = vi.fn().mockRejectedValue(new Error("disk full"));
    const { state, context, actions } = localContext(
      [{ id: 1, name: "old", position: 1 }],
      send
    );

    await expect(actions.saveMany(context, [{ id: 1, name: "new", position: 2 }]))
      .rejects.toThrow("disk full");

    expect(state.items).toEqual([{ id: 1, name: "old", position: 1 }]);
  });

});
