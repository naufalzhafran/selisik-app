// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Selisik contributors
//
// Selisik has no cloud workspaces: everything lives in the local workspace.
// This module keeps the `credentials` getters the store reads, always empty.
import { Module } from "vuex";
import { State as RootState } from '../index'

interface State {
  loading: boolean
}

export const CredentialsModule: Module<State, RootState> = {
  namespaced: true,
  state: () => ({
    loading: false,
  }),
  getters: {
    workspaces: () => [],
    activeWorkspaces: () => [],
  },
  actions: {
    async load() {
      // nothing to load
    },
  },
}
