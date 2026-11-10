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

/** Worker body: decodes JPEG frames off the main thread and transfers the bitmap back.
 *  Kept as source text so the browser client, a single bundled script, can start it too. */
const WORKER_SOURCE = `
self.onmessage = async (e) => {
  const { id, data } = e.data;
  try {
    const bitmap = await createImageBitmap(new Blob([data], { type: 'image/jpeg' }));
    self.postMessage({ id, bitmap }, [bitmap]);
  } catch {
    self.postMessage({ id, bitmap: null });
  }
};
`;

let workerUrl: string | null = null;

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

class WorkerDecoder implements FrameDecoder {
  private worker: Worker;
  private fallback: FrameDecoder | null = null;
  private nextId = 0;
  private waiting = new Map<number, (b: ImageBitmap | null) => void>();

  constructor() {
    workerUrl ??= URL.createObjectURL(new Blob([WORKER_SOURCE], { type: 'text/javascript' }));
    this.worker = new Worker(workerUrl);
    this.worker.onmessage = (e: MessageEvent<{ id: number; bitmap: ImageBitmap | null }>) => {
      const resolve = this.waiting.get(e.data.id);
      this.waiting.delete(e.data.id);
      resolve?.(e.data.bitmap);
    };
    // The worker could not start (a webview that refuses blob: workers reports it
    // here, not as an exception): the frames it took are lost, the next ones are
    // decoded on the main thread. Without this the stream never started.
    this.worker.onerror = () => {
      this.fallback = new MainThreadDecoder();
      this.waiting.forEach(resolve => resolve(null));
      this.waiting.clear();
    };
  }

  decode(data: ArrayBuffer): Promise<ImageBitmap | null> {
    if (this.fallback) return this.fallback.decode(data);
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

export function createDecoders(count: number): FrameDecoder[] {
  try {
    return Array.from({ length: count }, () => new WorkerDecoder());
  } catch {
    return [new MainThreadDecoder()];
  }
}
