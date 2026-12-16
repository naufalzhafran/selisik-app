import { defineConfig } from '@playwright/test';

// Tests that read or write the system clipboard. There is only one clipboard,
// so these must not run at the same time as each other.
const CLIPBOARD_TESTS = ['**/contextMenu.test.ts', '**/copyResults.test.ts'];

export default defineConfig({
  testDir: './e2e',
  timeout: 60000,
  expect: {
    timeout: 30000,
  },
  fullyParallel: true,
  use: {
    actionTimeout: 10000,
    trace: 'on-first-retry',
    screenshot: 'only-on-failure',
  },
  projects: [
    {
      name: 'default',
      testIgnore: CLIPBOARD_TESTS,
    },
    {
      name: 'clipboard',
      testMatch: CLIPBOARD_TESTS,
      workers: 1,
    },
  ],
});
