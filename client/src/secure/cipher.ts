/**
 * One direction of the encrypted channel (see `secure.rs`). Kept apart from
 * channel.ts so that the decryption worker (decryptWorker.ts) bundles only this
 * and ChaCha20-Poly1305, not the key exchange.
 */
import { concatBytes } from '@noble/hashes/utils.js';
import { chacha20poly1305 } from '@noble/ciphers/chacha.js';

/** Nonce = 64-bit LE counter + 4 zero bytes: messages must be opened in the order they were sealed. */
export class CipherState {
  constructor(readonly key: Uint8Array, private counter = 0n) {}

  /** The nonce counter of the next message, to carry on elsewhere (the worker). */
  get next(): bigint {
    return this.counter;
  }

  private nextNonce(): Uint8Array {
    const nonce = new Uint8Array(12);
    new DataView(nonce.buffer).setBigUint64(0, this.counter, true);
    this.counter += 1n;
    return nonce;
  }

  seal(kind: number, payload: Uint8Array): Uint8Array {
    return chacha20poly1305(this.key, this.nextNonce()).encrypt(concatBytes(Uint8Array.of(kind), payload));
  }

  /** The kind and payload, or `null` if the message is not authentic. */
  open(sealed: Uint8Array): [number, Uint8Array] | null {
    try {
      const plain = chacha20poly1305(this.key, this.nextNonce()).decrypt(sealed);
      return plain.length > 0 ? [plain[0], plain.subarray(1)] : null;
    } catch {
      return null;
    }
  }
}
