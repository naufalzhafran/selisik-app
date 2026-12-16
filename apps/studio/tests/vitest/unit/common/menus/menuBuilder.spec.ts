import { describe, it, expect, vi } from "vitest";
import MenuBuilder from "@/common/menus/MenuBuilder";
import { IMenuActionHandler } from "@/common/interfaces/IMenuActionHandler";
import { IGroupedUserSettings } from "@/common/transport/TransportUserSetting";
import { IPlatformInfo } from "@/common/IPlatformInfo";

const actionHandler = new Proxy({} as IMenuActionHandler, {
  get: () => vi.fn(),
});

function helpMenuIds(platform: Partial<IPlatformInfo>) {
  const builder = new MenuBuilder(
    {} as IGroupedUserSettings,
    actionHandler,
    platform as IPlatformInfo,
    {} as IBksConfig
  );
  const submenu = builder.helpMenu().submenu as Electron.MenuItemConstructorOptions[];
  return submenu.map((item) => item.id).filter(Boolean);
}

describe("MenuBuilder help menu", () => {
  // Selisik has no built-in updater or release channels.
  it.each([
    ["Windows", { isWindows: true, isMac: false, isLinux: false, isMsi: false }],
    ["Windows MSI", { isWindows: true, isMac: false, isLinux: false, isMsi: true }],
    ["macOS", { isWindows: false, isMac: true, isLinux: false }],
    ["Linux", { isWindows: false, isMac: false, isLinux: true }],
  ])("has no update check or release channel on %s", (_name, platform) => {
    const ids = helpMenuIds(platform);
    expect(ids).not.toContain("updatecheck");
    expect(ids).not.toContain("toggle-beta");
  });
});
