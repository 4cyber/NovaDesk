/**
 * H.264 stream from hosts that send the screen as video (`KIND_VIDEO`, see
 * src-tauri/src/video.rs), decoded with WebCodecs.
 *
 * Each payload is flags (bit 0 = key frame), width and height (u16 LE), then one
 * access unit in Annex B format. Frames depend on the ones before: after a
 * decoder error everything up to the next key frame is useless, so the stream
 * asks the host for one (`keyframe`) and drops what comes before it. Every frame
 * the host sent is acknowledged once, drawn or dropped, as the host counts them.
 */

/** Constrained Baseline (OpenH264's profile) at level 5.1: pictures up to 4K. */
const CODEC = 'avc1.42E033';
/** Shortest time between two key frame requests while frames keep failing. */
const KEY_REQUEST_MS = 1000;
/** Decoder errors in a row, with no picture in between, after which the viewer asks
 *  for JPEG pictures instead: the decoder said it supports the stream but cannot. */
const MAX_FAILURES = 3;

/** Whether this viewer can decode the host's video stream. WebCodecs needs a
 *  secure context: the browser client on a LAN address over http has none. */
export async function canDecodeVideo(): Promise<boolean> {
  if (typeof VideoDecoder === 'undefined') return false;
  try {
    const support = await VideoDecoder.isConfigSupported({ codec: CODEC, optimizeForLatency: true });
    return !!support.supported;
  } catch {
    return false;
  }
}

export interface VideoStreamHandlers {
  /** A decoded picture: draw it, then close it. */
  onPicture(frame: VideoFrame): void;
  /** One frame from the host is done with (drawn or dropped). */
  onDone(): void;
  /** The stream cannot go on without a key frame. */
  requestKeyframe(): void;
  /** This viewer cannot decode the stream after all: ask for JPEG pictures. */
  giveUp(): void;
}

export class VideoStream {
  private decoder: VideoDecoder | null = null;
  /** Frames handed to the decoder that have not come out yet. */
  private pending = 0;
  private needKey = true;
  private lastRequest = 0;
  private timestamp = 0;
  private closed = false;
  /** Decoder errors since the last picture. */
  private failures = 0;

  constructor(private readonly handlers: VideoStreamHandlers) {}

  push(payload: Uint8Array) {
    if (this.closed) {
      this.handlers.onDone();
      return;
    }
    if (payload.length < 6) {
      this.handlers.onDone();
      return;
    }
    const key = (payload[0] & 1) !== 0;
    if (this.needKey && !key) {
      // Cannot be decoded without the frames before it
      this.handlers.onDone();
      this.askKey();
      return;
    }
    if (!this.decoder) this.decoder = this.createDecoder();
    if (key) this.needKey = false;
    this.pending++;
    try {
      // Timestamps only need to be distinct: frames come out in the order they go in
      this.decoder.decode(new EncodedVideoChunk({ type: key ? 'key' : 'delta', timestamp: this.timestamp++, data: payload.subarray(5) }));
    } catch {
      this.fail();
    }
  }

  close() {
    this.closed = true;
    this.reset();
  }

  /** Gave up on the stream (see `giveUp`). */
  get failed(): boolean {
    return this.failures >= MAX_FAILURES;
  }

  private createDecoder(): VideoDecoder {
    const decoder = new VideoDecoder({
      output: frame => {
        if (this.closed || decoder !== this.decoder) {
          frame.close();
          return;
        }
        this.pending = Math.max(0, this.pending - 1);
        this.failures = 0;
        this.handlers.onPicture(frame);
        this.handlers.onDone();
      },
      error: () => {
        if (decoder === this.decoder) this.fail();
      },
    });
    decoder.configure({ codec: CODEC, optimizeForLatency: true, hardwareAcceleration: 'no-preference' });
    return decoder;
  }

  /** The decoder broke: what it held will never come out. */
  private fail() {
    this.reset();
    if (this.closed) return;
    if (++this.failures >= MAX_FAILURES) {
      // Whatever still comes is acknowledged and dropped until the host switches
      this.closed = true;
      this.handlers.giveUp();
      return;
    }
    this.askKey();
  }

  private reset() {
    for (; this.pending > 0; this.pending--) this.handlers.onDone();
    const decoder = this.decoder;
    this.decoder = null;
    this.needKey = true;
    try {
      if (decoder && decoder.state !== 'closed') decoder.close();
    } catch {
      // Already closed by its error
    }
  }

  private askKey() {
    const now = performance.now();
    if (now - this.lastRequest < KEY_REQUEST_MS) return;
    this.lastRequest = now;
    this.handlers.requestKeyframe();
  }
}
