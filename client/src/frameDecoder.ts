/**
 * Pool of JPEG decoders. Each one decodes a frame at a time; with Web Workers
 * frames decode in parallel and off the main thread (one core of WebKitGTK's
 * main thread was the client-side limit at ~25 fps for 1620x1080 frames).
 * Falls back to createImageBitmap on the main thread without workers.
 */
export interface FrameDecoder {
  decode(data: ArrayBuffer): Promise<ImageBitmap | null>;
  dispose(): void;
}

class WorkerDecoder implements FrameDecoder {
  private worker: Worker;
  private nextId = 0;
  private waiting = new Map<number, (b: ImageBitmap | null) => void>();

  constructor() {
    this.worker = new Worker(new URL('./decodeWorker.ts', import.meta.url), { type: 'module' });
    this.worker.onmessage = (e: MessageEvent<{ id: number; bitmap: ImageBitmap | null }>) => {
      const resolve = this.waiting.get(e.data.id);
      this.waiting.delete(e.data.id);
      resolve?.(e.data.bitmap);
    };
  }

  decode(data: ArrayBuffer): Promise<ImageBitmap | null> {
    const id = this.nextId++;
    return new Promise(resolve => {
      this.waiting.set(id, resolve);
      this.worker.postMessage({ id, data }, [data]);
    });
  }

  dispose() {
    this.worker.terminate();
    this.waiting.forEach(resolve => resolve(null));
    this.waiting.clear();
  }
}

class MainThreadDecoder implements FrameDecoder {
  async decode(data: ArrayBuffer): Promise<ImageBitmap | null> {
    try {
      return await createImageBitmap(new Blob([data], { type: 'image/jpeg' }));
    } catch {
      return null;
    }
  }

  dispose() {}
}

export function createDecoders(count: number): FrameDecoder[] {
  try {
    return Array.from({ length: count }, () => new WorkerDecoder());
  } catch {
    return [new MainThreadDecoder()];
  }
}
