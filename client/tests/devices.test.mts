/**
 * Saved PCs that follow their NovaDesk ID when the IP changes (src/devices.ts).
 *   node --experimental-transform-types --no-warnings --test tests/devices.test.mts
 */
import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';

import { lanAddressOf, loadDevices, moveDevice, rememberDeviceId, rememberInternetId, storeDevices } from '../src/devices.ts';
import type { SavedDevice } from '../src/types.ts';

// localStorage for Node
const store = new Map<string, string>();
(globalThis as any).localStorage = {
  getItem: (k: string) => store.get(k) ?? null,
  setItem: (k: string, v: string) => void store.set(k, v),
};
beforeEach(() => store.clear());

const cred = { salt: 's', key: 'k' };
const KEY = 'ab'.repeat(32);
const OTHER_KEY = 'ef'.repeat(32);

test('la rete da sola non sposta niente: propone il nuovo indirizzo solo per i PC con chiave', () => {
  const mine: SavedDevice = { id: '192.168.1.63:7860', host: '192.168.1.63', port: 7860, name: 'OneXPlayer', deviceId: '213-483-503', identityKey: KEY };
  const lan = [{ id: '213-483-503', host: '192.168.1.70', port: 7860 }];
  assert.deepEqual(lanAddressOf(mine, lan), { host: '192.168.1.70', port: 7860 });
  // Still announced where it was saved
  assert.equal(lanAddressOf(mine, [...lan, { id: '213-483-503', host: '192.168.1.63', port: 7860 }]), null);
  // Without a proven key the announcement is not enough
  const { identityKey: _k, ...unproven } = mine;
  assert.equal(lanAddressOf(unproven, lan), null);
  // Internet entries never move
  const net: SavedDevice = { id: `${'cd'.repeat(32)}:0`, host: 'cd'.repeat(32), port: 0, name: 'Via Internet', deviceId: '213-483-503', identityKey: KEY };
  assert.equal(lanAddressOf(net, lan), null);
});

test('la scheda si sposta solo dopo la prova della chiave salvata', () => {
  storeDevices([
    { id: '192.168.1.63:7860', host: '192.168.1.63', port: 7860, name: 'OneXPlayer', named: true, favorite: true, credential: cred, deviceId: '213-483-503', identityKey: KEY, internetId: KEY },
    { id: '192.168.1.20:7860', host: '192.168.1.20', port: 7860, name: 'Ufficio' },
  ]);
  // Another PC that announced the same NovaDesk ID: nothing moves
  assert.equal(moveDevice('192.168.1.63:7860', '192.168.1.99', 7860, OTHER_KEY), false);
  assert.equal(loadDevices()[0].host, '192.168.1.63');

  assert.equal(moveDevice('192.168.1.63:7860', '192.168.1.70', 7860, KEY), true);
  const [moved, other] = loadDevices();
  assert.equal(moved.id, '192.168.1.70:7860');
  assert.equal(moved.name, 'OneXPlayer');
  assert.ok(moved.favorite && moved.named);
  assert.deepEqual(moved.credential, cred);
  assert.equal(other.name, 'Ufficio');
});

test('un host che dichiara l\'ID di un altro PC non ne assorbe la scheda', () => {
  storeDevices([
    { id: '192.168.1.50:7860', host: '192.168.1.50', port: 7860, name: 'PC 192.168.1.50' },
    { id: '192.168.1.63:7860', host: '192.168.1.63', port: 7860, name: 'Casa', named: true, credential: cred, deviceId: '213-483-503', identityKey: KEY, internetId: KEY },
  ]);
  // No proof (older host) or a different key: the "Casa" card stays where it is
  rememberDeviceId('192.168.1.50', 7860, '213-483-503', null);
  rememberDeviceId('192.168.1.50', 7860, '213-483-503', OTHER_KEY);
  const list = loadDevices();
  assert.equal(list.length, 2);
  assert.equal(list[0].credential, undefined);
  assert.equal(list[0].internetId, undefined);
  assert.equal(list[1].name, 'Casa');
});

test('la stessa chiave a un nuovo indirizzo riunisce le voci', () => {
  storeDevices([
    { id: '192.168.1.70:7860', host: '192.168.1.70', port: 7860, name: 'PC 192.168.1.70', lastConnected: 5 },
    { id: '192.168.1.63:7860', host: '192.168.1.63', port: 7860, name: 'OneXPlayer', named: true, favorite: true, credential: cred, deviceId: '213-483-503', identityKey: KEY, internetId: KEY, lastConnected: 9 },
  ]);
  rememberDeviceId('192.168.1.70', 7860, '213-483-503', KEY);
  const [only, ...rest] = loadDevices();
  assert.equal(rest.length, 0);
  assert.equal(only.id, '192.168.1.70:7860');
  assert.equal(only.name, 'OneXPlayer');
  assert.ok(only.favorite && only.named);
  assert.deepEqual(only.credential, cred);
  assert.equal(only.internetId, KEY);
  assert.equal(only.identityKey, KEY);
  assert.equal(only.lastConnected, 9);
});

test('un altro PC al vecchio indirizzo non eredita nome e ID Internet', () => {
  storeDevices([
    { id: '192.168.1.20:7860', host: '192.168.1.20', port: 7860, name: 'Ufficio', named: true, favorite: true, deviceId: '111-222-333', identityKey: KEY, internetId: KEY },
  ]);
  rememberDeviceId('192.168.1.20', 7860, '999-888-777', OTHER_KEY);
  const [d] = loadDevices();
  assert.equal(d.name, 'PC 192.168.1.20');
  assert.equal(d.named, undefined);
  assert.equal(d.internetId, undefined);
  assert.equal(d.deviceId, '999-888-777');
  assert.equal(d.identityKey, OTHER_KEY);
});

test('una scheda ascolta solo chi prova la sua chiave, e una richiesta non prende il posto di un altro PC', () => {
  const at = ['192.168.1.63', 7860] as const;
  const saved: SavedDevice = { id: '192.168.1.63:7860', host: at[0], port: at[1], name: 'Ufficio', named: true, favorite: true, credential: cred, deviceId: '213-483-503', identityKey: KEY, internetId: KEY };
  // No proof: nothing changes, even with a right password
  storeDevices([saved]);
  rememberDeviceId(...at, '111-111-111', null, true);
  rememberInternetId(...at, OTHER_KEY, null, true);
  assert.deepEqual(loadDevices(), [saved]);
  // Another key without a password (access request): nothing either
  rememberDeviceId(...at, '111-111-111', OTHER_KEY, false);
  rememberInternetId(...at, OTHER_KEY, OTHER_KEY, false);
  assert.deepEqual(loadDevices(), [saved]);
  // A new PC reached with a request: ID, key and then Internet ID are all learned
  storeDevices([{ id: saved.id, host: at[0], port: at[1], name: 'PC nuovo' }]);
  rememberDeviceId(...at, '111-111-111', OTHER_KEY, false);
  assert.equal(rememberInternetId(...at, OTHER_KEY, OTHER_KEY, false), true);
  const [learned] = loadDevices();
  assert.equal(learned.identityKey, OTHER_KEY);
  assert.equal(learned.internetId, OTHER_KEY);
});
