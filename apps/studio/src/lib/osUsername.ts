import os from "os";

/** The name of the user running the app, used as the default database user. */
export function osUsername(): string {
  const { env } = process;
  const fromEnv =
    env.SUDO_USER || env.LOGNAME || env.USER || env.LNAME || env.USERNAME;
  if (fromEnv) return fromEnv;

  try {
    return os.userInfo().username;
  } catch (_e) {
    // Containers can run as a user id that has no name
    return `no-username-${process.getuid?.() ?? "unknown"}`;
  }
}
