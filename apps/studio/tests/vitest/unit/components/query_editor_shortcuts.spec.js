import { describe, expect, it, vi } from "vitest";
import TabQueryEditor from "@/components/TabQueryEditor.vue";

describe("query editor shortcuts", () => {
  it("have handlers before the first render", () => {
    const ctx = {
      active: true,
      primaryIsTab: false,
      queryFunctions: TabQueryEditor.data().queryFunctions,
      $vHotkeyKeymap: (keymap) => keymap,
    };
    for (const [name, method] of Object.entries(TabQueryEditor.methods)) ctx[name] = method;
    ctx.registerHandlers = vi.fn();

    TabQueryEditor.created.call(ctx);

    for (const [path, handler] of Object.entries(TabQueryEditor.computed.keymap.call(ctx))) {
      expect(handler, path).toBeTypeOf("function");
    }
  });
});
