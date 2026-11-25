/**
 * Worker that opens the host's messages off the main thread: ChaCha20-Poly1305
 * in pure JavaScript took ~2.5 ms per 224 KB frame in WebKitGTK, several times
 * that on Android, time taken from input and drawing. See `SecureChannel.useWorker` in
 * channel.ts for the protocol; messages are answered in the order they came.
 */
import { CipherState } from './cipher.ts';

declare const self: {
  onmessage: ((e: MessageEvent) => void) | null;
  postMessage(message: unknown, transfer?: Transferable[]): void;
};

let rx: CipherState | null = null;
let failed = false;

self.onmessage = (e: MessageEvent<{ key: Uint8Array; counter: bigint } | ArrayBuffer>) => {
  const data = e.data;
  if (!(data instanceof ArrayBuffer)) {
    rx = new CipherState(data.key, data.counter);
    return;
  }
  if (failed || !rx) return;
  const opened = rx.open(new Uint8Array(data));
  if (!opened) {
    // The counter is now out of step: nothing after this can be opened
    failed = true;
    self.postMessage(null);
    return;
  }
  // Its own buffer, to hand over without copying
  const payload = opened[1].slice().buffer;
  self.postMessage({ kind: opened[0], payload }, [payload]);
};

self.postMessage('up');
