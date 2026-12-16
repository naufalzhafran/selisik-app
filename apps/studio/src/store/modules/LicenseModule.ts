// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Selisik contributors
//
// Selisik has no paid tiers: every feature is available, there are no
// licenses, trials or license servers. This module keeps the `licenses`
// getters the rest of the app reads, with every feature unlocked.
import { Module } from "vuex";
import { State as RootState } from '../index'

interface State {
  initialized: boolean
}

export const LicenseModule: Module<State, RootState> = {
  namespaced: true,
  state: () => ({
    initialized: true,
  }),
  getters: {
    isUltimate: () => true,
    isCommunity: () => false,
    isTrial: () => false,
    isTrialExpired: () => false,
    isValidStateExpired: () => false,
    isLifetime: () => false,
    isLifetimeVersionNotCovered: () => false,
    canAccessCloudWorkspaces: () => false,
  },
  actions: {
    async init() {
      // nothing to load
    },
  },
}
