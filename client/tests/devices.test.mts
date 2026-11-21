/**
 * Saved PCs that follow their NovaDesk ID when the IP changes (src/devices.ts).
 *   node --experimental-transform-types --no-warnings --test tests/devices.test.mts
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { followLanDevices } from '../src/devices.ts';
import type { SavedDevice } from '../src/types.ts';

const cred = { salt: 's', key: 'k' };

test('un PC salvato che cambia IP si sposta col suo nome, la stella e la password', () => {
  const saved: SavedDevice[] = [
    { id: '192.168.1.63:7860', host: '192.168.1.63', port: 7860, name: 'OneXPlayer', named: true, favorite: true, credential: cred, deviceId: '213-483-503' },
    { id: '192.168.1.20:7860', host: '192.168.1.20', port: 7860, name: 'Ufficio' },
  ];
  const moved = followLanDevices(saved, [{ id: '213-483-503', host: '192.168.1.70', port: 7860 }])!;
  assert.equal(moved.length, 2);
  assert.deepEqual(moved[0], { ...saved[0], id: '192.168.1.70:7860', host: '192.168.1.70' });
  assert.equal(moved[1], saved[1]);
  // Already where discovery sees it: nothing to do
  assert.equal(followLanDevices(moved, [{ id: '213-483-503', host: '192.168.1.70', port: 7860 }]), null);
});

test('una voce recente al nuovo indirizzo assorbe quella vecchia', () => {
  const saved: SavedDevice[] = [
    { id: '192.168.1.70:7860', host: '192.168.1.70', port: 7860, name: 'PC 192.168.1.70', lastConnected: 5, deviceId: '213-483-503' },
    { id: '192.168.1.63:7860', host: '192.168.1.63', port: 7860, name: 'OneXPlayer', named: true, favorite: true, credential: cred, deviceId: '213-483-503', internetId: 'ab'.repeat(32), lastConnected: 9 },
  ];
  const [only, ...rest] = followLanDevices(saved, [{ id: '213-483-503', host: '192.168.1.70', port: 7860 }])!;
  assert.equal(rest.length, 0);
  assert.equal(only.id, '192.168.1.70:7860');
  assert.equal(only.name, 'OneXPlayer');
  assert.ok(only.favorite && only.named);
  assert.deepEqual(only.credential, cred);
  assert.equal(only.internetId, 'ab'.repeat(32));
  assert.equal(only.lastConnected, 9);
});

test('le voci senza ID lo imparano dalla rete; un IP passato a un altro PC non si tocca', () => {
  const old: SavedDevice = { id: '192.168.1.20:7860', host: '192.168.1.20', port: 7860, name: 'Ufficio' };
  const learned = followLanDevices([old], [{ id: '111-222-333', host: '192.168.1.20', port: 7860 }])!;
  assert.equal(learned[0].deviceId, '111-222-333');

  const other: SavedDevice = { id: '192.168.1.70:7860', host: '192.168.1.70', port: 7860, name: 'Altro', deviceId: '999-888-777' };
  const mine: SavedDevice = { id: '192.168.1.63:7860', host: '192.168.1.63', port: 7860, name: 'Mio', deviceId: '213-483-503' };
  assert.equal(followLanDevices([other, mine], [{ id: '213-483-503', host: '192.168.1.70', port: 7860 }]), null);

  // Internet entries are never moved
  const net: SavedDevice = { id: `${'cd'.repeat(32)}:0`, host: 'cd'.repeat(32), port: 0, name: 'Via Internet', deviceId: '213-483-503' };
  assert.equal(followLanDevices([net], [{ id: '213-483-503', host: '192.168.1.70', port: 7860 }]), null);
});
