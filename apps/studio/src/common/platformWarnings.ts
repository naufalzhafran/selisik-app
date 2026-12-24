export interface PlatformWarning {
  /** Key on $config to check (e.g. 'isSnap', 'isFlatpak') */
  configKey: string
  /** Optional $config key that must be falsy for the warning to show */
  unless?: string
  message: string
}

/**
 * Platform-specific warnings keyed by location in the UI.
 * The PlatformWarning component filters these at render time
 * based on the current platform config.
 */
export const platformWarnings: Record<string, PlatformWarning[]> = {
  'database-file': [
    {
      configKey: 'isSnap',
      message: 'Snap packages have limited file access. To use a database on an external drive you\'ll need to grant extra permissions: sudo snap connect selisik:removable-media',
    },
    {
      configKey: 'isFlatpak',
      message: 'Flatpak apps can only access files in your home directory by default. To allow other folders, run: flatpak override --user --filesystem=host io.github.naufalzhafran.selisik',
    },
  ],
  'ssh-agent': [
    {
      configKey: 'isSnap',
      message: 'SSH Agent Forwarding is not available in the Snap version of Selisik due to the Snap security model.',
    },
  ],
  'ssh-keyfile': [
    {
      configKey: 'isSnap',
      unless: 'snapSshPlug',
      message: 'Snap packages don\'t have access to your .ssh directory by default. To enable it, run: sudo snap connect selisik:ssh-keys, then restart Selisik.',
    },
  ],
}
