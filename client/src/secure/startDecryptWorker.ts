/**
 * Starts the decryption worker (decryptWorker.ts) for `SecureChannel.useWorker`.
 * Inlined in the bundle and started from a blob: URL, like the JPEG decoders
 * (frameDecoder.ts): the browser client is a single script. Kept out of
 * channel.ts, which the Node tests import without a bundler.
 */
import DecryptWorker from './decryptWorker.ts?worker&inline';

/** `null` where workers cannot start: the channel then decrypts on the main thread. */
export function startDecryptWorker(): Worker | null {
  try {
    return typeof Worker === 'undefined' ? null : new DecryptWorker();
  } catch {
    return null;
  }
}
