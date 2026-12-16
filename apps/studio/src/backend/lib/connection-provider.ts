// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2020-2024 Beekeeper Studio, Inc. (GPLv3 Community Edition), 2026 Selisik contributors
import fs from 'fs'
import { IGroupedUserSettings } from '@/common/appdb/models/user_setting'
import { IConnection } from '@/common/interfaces/IConnection'
import { IDbConnectionServerConfig, IDbConnectionServerSSHConfig } from '@/lib/db/types'
import { IDbConnectionPublicServer } from '@/lib/db/serverTypes'
import { readSshConfig, SshConfigResult } from '@/lib/ssh/sshConfigReader'
import { resolveHomePathToAbsolute } from '@/handlers/utils'
import bksConfig from '@/common/bksConfig'
import { createServer } from './db/server'

function trimmed(value: Nullable<string>): Nullable<string> {
  const v = value?.trim()
  return v ? v : null
}

/**
 * Resolves one SSH host (the tunnel host or the bastion) against ~/.ssh/config.
 * Values typed into the connection form always win over the ssh config.
 *
 * - keyfile: only the key the user picked is used.
 * - agent ("Automatic"): IdentityFile / IdentitiesOnly from ssh config are used.
 * - userpass: no key.
 */
function resolveHost(
  host: Nullable<string>,
  port: Nullable<number>,
  username: Nullable<string>,
  mode: Nullable<string>,
  keyfile: Nullable<string>,
  warnings: string[],
) {
  const typedHost = trimmed(host)
  const typedUser = trimmed(username)
  const fromConfig: SshConfigResult = typedHost
    ? readSshConfig(typedHost, undefined, typedUser || undefined)
    : { host: typedHost }

  fromConfig.warnings?.forEach((w) => warnings.push(w.message))

  const resolved = {
    host: fromConfig.host ?? typedHost,
    port: port || fromConfig.port || 22,
    user: typedUser || fromConfig.user || null,
    privateKey: null as Nullable<string>,
    identityFiles: undefined as string[] | undefined,
    identitiesOnly: undefined as boolean | undefined,
  }

  if (mode === 'keyfile') {
    resolved.privateKey = keyfile ? resolveHomePathToAbsolute(keyfile) : null
  } else if (mode === 'agent') {
    resolved.privateKey = fromConfig.identityFile ?? null
    resolved.identityFiles = fromConfig.identityFiles
    resolved.identitiesOnly = fromConfig.identitiesOnly ?? false
    for (const file of fromConfig.identityFiles ?? []) {
      if (!fs.existsSync(file)) {
        warnings.push(`IdentityFile ${file} from your SSH config was not found, so it was skipped.`)
      }
    }
  }

  return resolved
}

function sshConfigFor(config: IConnection, warnings: string[]): Nullable<IDbConnectionServerSSHConfig> {
  if (!config.sshEnabled) return null

  const main = resolveHost(
    config.sshHost, config.sshPort, config.sshUsername, config.sshMode, config.sshKeyfile, warnings
  )

  const hasBastion = !!trimmed(config.sshBastionHost)
  const bastion = hasBastion
    ? resolveHost(
      config.sshBastionHost, config.sshBastionHostPort, config.sshBastionUsername,
      config.sshBastionMode, config.sshBastionKeyfile, warnings
    )
    : null

  return {
    host: main.host,
    port: main.port,
    user: main.user,
    password: config.sshPassword,
    privateKey: main.privateKey,
    passphrase: config.sshKeyfilePassword,
    identityFiles: main.identityFiles,
    identitiesOnly: main.identitiesOnly,
    useAgent: config.sshMode === 'agent',
    keepaliveInterval: config.sshKeepaliveInterval,

    bastionHost: bastion?.host ?? null,
    bastionPort: bastion?.port ?? null,
    bastionUser: bastion?.user ?? null,
    bastionPassword: hasBastion ? config.sshBastionPassword : null,
    bastionPrivateKey: bastion?.privateKey ?? null,
    bastionPassphrase: hasBastion ? config.sshBastionKeyfilePassword : null,
    bastionIdentityFiles: bastion?.identityFiles,
    bastionIdentitiesOnly: bastion?.identitiesOnly,
    bastionMode: hasBastion ? config.sshBastionMode : null,
  }
}

function runtimeExtensions(settings: IGroupedUserSettings): string[] {
  if (!bksConfig.security?.allowRuntimeExtensions) return []
  const value = settings?.sqliteExtensionFile?.value
  if (Array.isArray(value)) return value.filter(Boolean)
  return value ? [value as string] : []
}

export default {
  convertConfig(config: IConnection, osUsername: string, settings: IGroupedUserSettings): IDbConnectionServerConfig {
    const warnings: string[] = []
    const ssh = sshConfigFor(config, warnings)

    return {
      client: config.connectionType ?? (config as any)._connectionType,
      url: config.url || undefined,
      host: trimmed(config.host),
      port: config.port,
      domain: config.domain || null,
      serviceName: config.serviceName || null,
      socketPath: config.socketPath,
      socketPathEnabled: config.socketPathEnabled,
      user: trimmed(config.username),
      osUser: osUsername,
      password: config.password,
      ssh,
      ssl: config.ssl,
      sslCaFile: config.sslCaFile,
      sslCertFile: config.sslCertFile,
      sslKeyFile: config.sslKeyFile,
      sslRejectUnauthorized: config.sslRejectUnauthorized,
      trustServerCertificate: config.trustServerCertificate,
      windowsAuthEnabled: config.windowsAuthEnabled,
      sqlServerOptions: config.sqlServerOptions,
      readOnlyMode: config.readOnlyMode,
      options: config.options,
      redshiftOptions: config.redshiftOptions,
      iamAuthOptions: config.iamAuthOptions,
      bigQueryOptions: config.bigQueryOptions,
      azureAuthOptions: config.azureAuthOptions,
      authId: config.authId,
      runtimeExtensions: runtimeExtensions(settings),
      sshConfigWarnings: warnings.length ? warnings : undefined,
    }
  },

  for(config: IConnection, osUsername: string, settings: IGroupedUserSettings): IDbConnectionPublicServer {
    return createServer(this.convertConfig(config, osUsername, settings))
  },
}
