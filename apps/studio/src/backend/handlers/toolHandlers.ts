// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Selisik contributors
//
// Small helpers the renderer asks the utility process for:
//   cli/which       - find a command-line tool (aws, az, ...) on the PATH
//   aws/getProfiles - list profiles from the AWS CLI
//   enum/init|load  - user-defined enums from <userData>/enums.json
//
// Commands are always run with execFile (no shell), so renderer-supplied
// values can never be interpreted as shell syntax.
import { execFile } from "child_process";
import fs from "fs";
import path from "path";
import { promisify } from "util";
import platformInfo from "@/common/platform_info";
import { state } from "@/handlers/handlerState";
import rawLog from "@bksLogger";

const log = rawLog.scope("toolHandlers");
const run = promisify(execFile);

type Args<T = Record<string, any>> = T & { sId?: string };

const TOOL_NAME = /^[A-Za-z0-9][A-Za-z0-9._+-]*$/;

/** GUI apps on macOS don't inherit the shell PATH, so add the usual Homebrew dirs. */
function searchEnv(): NodeJS.ProcessEnv {
  if (!platformInfo.isMac) return process.env;
  const extra = ["/opt/homebrew/bin", "/usr/local/bin"];
  return { ...process.env, PATH: [process.env.PATH, ...extra].filter(Boolean).join(path.delimiter) };
}

export async function which(toolName: string): Promise<string | null> {
  if (!toolName || !TOOL_NAME.test(toolName)) {
    throw new Error(`Invalid tool name: ${toolName}`);
  }
  const finder = platformInfo.isWindows ? "where" : "which";
  try {
    const { stdout } = await run(finder, [toolName], { env: searchEnv(), timeout: 10000 });
    const first = stdout.split(/\r?\n/).map((l) => l.trim()).find(Boolean);
    return first || null;
  } catch {
    return null;
  }
}

function enumsPath() {
  return path.join(platformInfo.userDirectory, "enums.json");
}

export const ToolHandlers: Record<string, (args: Args<any>) => Promise<any>> = {
  'cli/which': async function({ toolName }: Args<{ toolName: string }>) {
    return await which(toolName);
  },

  'aws/getProfiles': async function({ cliPath }: Args<{ cliPath?: string }>) {
    const aws = cliPath || (await which("aws"));
    if (!aws) throw new Error("AWS CLI not found");
    const { stdout } = await run(aws, ["configure", "list-profiles"], { env: searchEnv(), timeout: 15000 });
    return stdout.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  },

  'enum/init': async function({ sId }: Args) {
    const s = state(sId);
    if (!s || s.enumsInitialized) return;
    s.enumsInitialized = true;
    try {
      // Watch the directory: the file may not exist yet, and editors often
      // replace it instead of writing in place.
      s.watcher = fs.watch(platformInfo.userDirectory, (_event, filename) => {
        if (filename === "enums.json") s.port?.postMessage({ type: "enumFileChanged" });
      });
    } catch (e) {
      log.warn("Could not watch enums.json", e);
    }
  },

  'enum/load': async function() {
    const file = enumsPath();
    if (!fs.existsSync(file)) return [];
    try {
      const parsed = JSON.parse(await fs.promises.readFile(file, "utf-8"));
      return Array.isArray(parsed) ? parsed : [];
    } catch (e) {
      log.warn("enums.json could not be read", e);
      return [];
    }
  },
};
