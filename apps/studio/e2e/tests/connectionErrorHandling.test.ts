import { test, expect, ElectronApplication, Page } from '@playwright/test';
import { launchElectron } from 'e2e/helpers/launchElectron';
import { userActions } from '../pageActions/index';
import * as path from 'path';
import * as os from 'os';
import * as fs from 'fs';
import * as net from 'net';

let electronApp: ElectronApplication;
let window: Page;
let userAttemptsTo: ReturnType<typeof userActions>;

const coreInterface = () => window.locator('#interface.interface');
const errorAlert = () => window.getByText('There was a problem', { exact: false });

test.describe('Connection error handling', () => {
  test.beforeEach(async () => {
    electronApp = await launchElectron();
    window = await electronApp.firstWindow();
    userAttemptsTo = userActions(window);
  });

  test.afterEach(async () => {
    if (electronApp) await electronApp.close();
  });

  test('sqlite: nonexistent file stays on the connection screen with an error', async () => {
    const dbFile = path.join(os.tmpdir(), `bks-missing-${Date.now()}.db`);
    await userAttemptsTo.selectNewConnection('sqlite');
    await window.locator('#Database').fill(dbFile);
    await window.getByRole('button', { name: 'Connect', exact: true }).click();

    await expect(errorAlert()).toBeVisible();
    await expect(window.getByText('Database file not found', { exact: false })).toBeVisible();
    expect(await coreInterface().count()).toBe(0);
    // connecting must not create the file as a side effect
    expect(fs.existsSync(dbFile)).toBe(false);
  });

  test('sqlite: Create makes the database file on connect', async () => {
    const dbFile = path.join(os.tmpdir(), `bks-created-${Date.now()}.db`);
    // The save dialog is native; answer it from the main process.
    await electronApp.evaluate(({ dialog }, file) => {
      dialog.showSaveDialogSync = () => file;
    }, dbFile);

    await userAttemptsTo.selectNewConnection('sqlite');
    await window.locator('.sqlite-form').getByText('Create', { exact: true }).click();

    // the path is locked until cleared, so a typo can't create a file
    await expect(window.locator('#Database')).toHaveValue(dbFile);
    await expect(window.locator('#Database')).toHaveAttribute('readonly');

    await window.getByRole('button', { name: 'Connect', exact: true }).click();

    await expect(coreInterface()).toBeVisible();
    expect(fs.existsSync(dbFile)).toBe(true);
  });

  test('sqlite: nonexistent directory stays on the connection screen with an error', async () => {
    const dbFile = path.join(os.tmpdir(), `bks-no-dir-${Date.now()}`, 'foo.db');
    await userAttemptsTo.selectNewConnection('sqlite');
    await window.locator('#Database').fill(dbFile);
    await window.getByRole('button', { name: 'Connect', exact: true }).click();

    await expect(errorAlert()).toBeVisible();
    expect(await coreInterface().count()).toBe(0);
  });

  test('overlapping connect attempts cannot land in the core interface', async () => {
    test.setTimeout(150000);

    // A local server that accepts TCP connections and never answers. A postgres
    // connect to it stays pending until the driver's own timeout (15s), on any
    // network. An unroutable address does not: some networks reject it at once,
    // which ended the attempt early and let the SQLite connect through.
    const sockets = new Set<net.Socket>();
    const blackHole = net.createServer((socket) => {
      sockets.add(socket);
      socket.on('close', () => sockets.delete(socket));
    });
    await new Promise<void>((resolve) => blackHole.listen(0, '127.0.0.1', resolve));
    const blackHolePort = (blackHole.address() as net.AddressInfo).port;

    try {
      // save a working sqlite connection to double-click later
      const goodDb = path.join(os.tmpdir(), `bks-good-${Date.now()}.db`);
      fs.writeFileSync(goodDb, '');
      // Unique per run: saved connections persist in the test app database
      const goodName = `goodsqlite-${Date.now()}`;
      await userAttemptsTo.selectNewConnection('sqlite');
      await window.locator('#Database').fill(goodDb);
      await window.getByPlaceholder('Connection Name').fill(goodName);
      await window.getByRole('button', { name: 'Save', exact: true }).click();
      const savedItem = window.getByText(goodName, { exact: false }).first();
      await expect(savedItem).toBeVisible();

      // start a postgres connect that hangs on the silent server
      await userAttemptsTo.selectNewConnection('postgresql');
      const field = (label: RegExp) => window.locator('.form-group:visible')
        .filter({ has: window.locator('label', { hasText: label }) }).first()
        .locator('input');
      await field(/^Host$/).fill('127.0.0.1');
      await field(/^Port$/).fill(String(blackHolePort));
      const connectButton = window.getByRole('button', { name: 'Connect', exact: true });
      await connectButton.click();

      // The attempt is pending once Connect disables and the server has a socket
      await expect(connectButton).toBeDisabled();
      await expect.poll(() => sockets.size, { timeout: 10000 }).toBeGreaterThan(0);

      // while it is pending, double-click the saved connection; the attempt
      // in progress must not be raced
      await savedItem.dblclick();
      await window.waitForTimeout(3000);
      expect(await coreInterface().count()).toBe(0);
      // and the postgres attempt is still the one pending
      await expect(connectButton).toBeDisabled();

      // the pending postgres attempt eventually times out; its error belongs on
      // the connection screen, not on top of the core interface
      await expect(errorAlert()).toBeVisible({ timeout: 60000 });
      expect(await coreInterface().count()).toBe(0);
    } finally {
      sockets.forEach((socket) => socket.destroy());
      await new Promise<void>((resolve) => blackHole.close(() => resolve()));
    }
  });
});
