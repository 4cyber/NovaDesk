import { useEffect, useRef, useState, useCallback } from 'react';
import type { DragEvent, FC, FormEvent, MouseEvent, WheelEvent, TouchEvent, KeyboardEvent as ReactKeyboardEvent } from 'react';
import {
  Maximize2, Minimize2, X, MousePointer2, Hand, ShieldAlert, Command,
  Pin, PinOff, LoaderCircle, Keyboard, FolderOpen, ClipboardCopy
} from 'lucide-react';
import { TouchMode } from '../types';
import { createDecoders } from '../frameDecoder';
import { kbDiff, KB_SENTINEL } from '../softKeyboard';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { SecureChannel } from '../secure/channel';
import type { SavedCredential } from '../secure/channel';
import { TransferClient, baseName, droppedFiles, filesSource, formatSize, joinPath } from '../transfers';
import type { UploadSource } from '../transfers';
import { localSink, localSource } from '../localFiles';
import { FileManager } from './FileManager';

interface RemoteViewerProps {
  host: string;
  port: number;
  password?: string;
  /** Remembered fixed password, used when `password` is empty. */
  credential?: SavedCredential;
  onCredential?: (credential: SavedCredential | null) => void;
  onDisconnect: () => void;
  onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void;
}

type Phase = 'connecting' | 'authenticating' | 'waiting' | 'live';
type Quality = 'high' | 'balanced' | 'fast';

const QUALITY: Record<Quality, { label: string; scale: number; quality: number }> = {
  high: { label: 'Alta', scale: 1.0, quality: 85 },
  balanced: { label: 'Bilanciata', scale: 0.75, quality: 65 },
  fast: { label: 'Veloce', scale: 0.5, quality: 45 },
};

/** Desktop app: has the clipboard commands of the Rust side. */
const DESKTOP_APP = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
  && !/Android|iPhone|iPad/i.test(navigator.userAgent);
const CLIPBOARD_POLL_MS = 500;
/** Files copied on the remote PC up to this size are fetched right away, ready to paste here. */
const AUTO_FETCH_BYTES = 20 * 1024 * 1024;

/** Files copied on the remote PC (`clipboard_files` message). */
interface RemoteCopy {
  files: { path: string; name: string; dir: boolean }[];
  count: number;
  total: number;
}

const copyLabel = (c: RemoteCopy) => (c.files.length === 1 ? c.files[0].name : `${c.files.length} elementi`);

const IS_TOUCH = typeof window !== 'undefined' && ('ontouchstart' in window || navigator.maxTouchPoints > 0);

/** Keys of the on-screen keyboard sent as key presses (text and Backspace go through the field). */
const SOFT_KEYS = ['Enter', 'Tab', 'Escape', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Delete', 'Home', 'End'];

export const RemoteViewer: FC<RemoteViewerProps> = ({
  host,
  port,
  password = '',
  credential,
  onCredential,
  onDisconnect,
  onToast
}) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const wsRef = useRef<WebSocket | null>(null);
  // Every message goes through the encrypted channel once authenticated
  const channelRef = useRef<SecureChannel | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  // Hidden field that opens the on-screen keyboard on touch devices
  const softKeyboardRef = useRef<HTMLInputElement | null>(null);
  const kbPrevRef = useRef(KB_SENTINEL);
  const composingRef = useRef(false);
  // The keyboard should stay up: taps on the remote screen must not dismiss it
  const wantKeyboardRef = useRef(false);
  const [keyboardOn, setKeyboardOn] = useState(false);

  const [phase, setPhase] = useState<Phase>('connecting');
  const phaseRef = useRef(phase);
  phaseRef.current = phase;
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [touchMode, setTouchMode] = useState<TouchMode>('trackpad');
  const [quality, setQuality] = useState<Quality>('balanced');
  const [fps, setFps] = useState(0);
  const [frameSize, setFrameSize] = useState<{ w: number; h: number } | null>(null);
  const [hudVisible, setHudVisible] = useState(true);
  const [hudPinned, setHudPinned] = useState(false);
  const hudTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // File transfer: one client per connection; the file manager shows over the screen
  const [transferClient, setTransferClient] = useState<TransferClient | null>(null);
  const [filesOpen, setFilesOpen] = useState(false);
  const filesOpenRef = useRef(false);
  filesOpenRef.current = filesOpen;
  // Folder open on the remote side of the file manager: dropped files go there
  const remoteDirRef = useRef<string | null>(null);
  const setRemoteDir = useCallback((dir: string | null) => { remoteDirRef.current = dir; }, []);

  // Copy and paste of files (desktop app)
  const [remoteCopy, setRemoteCopy] = useState<RemoteCopy | null>(null);
  const [fetchingCopy, setFetchingCopy] = useState(false);
  /** Files fetched from the remote PC and put on this clipboard: pasting them back needs no upload. */
  const fetchedLocalRef = useRef<string[]>([]);
  /** Last files uploaded for pasting: pasting them again reuses the remote copies. */
  const uploadedRef = useRef<{ key: string; remote: string[] } | null>(null);
  /** Ctrl+V waiting for its files to reach the remote PC. */
  const pasteRef = useRef<Promise<void> | null>(null);
  const ctrlHeldRef = useRef(false);

  // Callbacks from the parent are read through refs so that the connection
  // effect does not restart when they change identity.
  const onToastRef = useRef(onToast);
  const onDisconnectRef = useRef(onDisconnect);
  const onCredentialRef = useRef(onCredential);
  onToastRef.current = onToast;
  onDisconnectRef.current = onDisconnect;
  onCredentialRef.current = onCredential;

  const frameCountRef = useRef(0);
  const lastFpsUpdateRef = useRef(performance.now());
  const touchStateRef = useRef<{
    lastX: number;
    lastY: number;
    startX: number;
    startY: number;
    startTime: number;
    longPressTimer: ReturnType<typeof setTimeout> | null;
    isTwoFinger: boolean;
    twoFingerStartY: number;
  }>({
    lastX: 0,
    lastY: 0,
    startX: 0,
    startY: 0,
    startTime: 0,
    longPressTimer: null,
    isTwoFinger: false,
    twoFingerStartY: 0
  });

  const sendWs = useCallback((msg: object) => {
    if (wsRef.current && wsRef.current.readyState === WebSocket.OPEN) {
      channelRef.current?.sendJson(msg);
    }
  }, []);

  // Pointer motion is coalesced to one message per animation frame:
  // mouse/touch events fire far more often than the remote screen can update.
  const pendingMoveRef = useRef<{ x: number; y: number } | null>(null);
  const pendingRelRef = useRef({ dx: 0, dy: 0 });
  const moveRafRef = useRef<number | null>(null);

  const flushMoves = useCallback(() => {
    moveRafRef.current = null;
    if (pendingMoveRef.current) {
      sendWs({ type: 'mouse_move', ...pendingMoveRef.current });
      pendingMoveRef.current = null;
    }
    const rel = pendingRelRef.current;
    if (rel.dx !== 0 || rel.dy !== 0) {
      sendWs({ type: 'mouse_move_relative', dx: rel.dx, dy: rel.dy });
      pendingRelRef.current = { dx: 0, dy: 0 };
    }
  }, [sendWs]);

  const scheduleFlush = useCallback(() => {
    if (moveRafRef.current === null) {
      moveRafRef.current = requestAnimationFrame(flushMoves);
    }
  }, [flushMoves]);

  const queueMove = useCallback((x: number, y: number) => {
    pendingMoveRef.current = { x, y };
    scheduleFlush();
  }, [scheduleFlush]);

  const queueRelativeMove = useCallback((dx: number, dy: number) => {
    pendingRelRef.current.dx += dx;
    pendingRelRef.current.dy += dy;
    scheduleFlush();
  }, [scheduleFlush]);

  // Buttons must apply at the latest pointer position, so flush pending motion first
  const sendWithMoves = useCallback((msg: object) => {
    if (moveRafRef.current !== null) {
      cancelAnimationFrame(moveRafRef.current);
    }
    flushMoves();
    sendWs(msg);
  }, [flushMoves, sendWs]);

  useEffect(() => () => {
    if (moveRafRef.current !== null) cancelAnimationFrame(moveRafRef.current);
  }, []);

  /** Client point -> normalized (0..1) position on the remote screen.
   *  Accounts for letterboxing in case the canvas box and picture differ. */
  const toRemote = (clientX: number, clientY: number) => {
    const canvas = canvasRef.current;
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    if (rect.width === 0 || rect.height === 0) return null;
    const picture = canvas.width / canvas.height;
    let w = rect.width;
    let h = rect.height;
    if (rect.width / rect.height > picture) {
      w = rect.height * picture;
    } else {
      h = rect.width / picture;
    }
    const left = rect.left + (rect.width - w) / 2;
    const top = rect.top + (rect.height - h) / 2;
    return {
      x: Math.max(0, Math.min(1, (clientX - left) / w)),
      y: Math.max(0, Math.min(1, (clientY - top) / h)),
    };
  };

  const changeQuality = (profile: Quality) => {
    if (profile === quality) return;
    setQuality(profile);
    const { scale, quality: q } = QUALITY[profile];
    sendWs({ type: 'set_quality', scale, quality: q });
  };

  const sendSpecialKey = (key: string, label: string) => {
    sendWs({ type: 'special_key', key });
    onToast(`Inviato ${label}`, 'info');
  };

  const toggleFullscreen = () => {
    if (!document.fullscreenElement) {
      containerRef.current?.requestFullscreen().catch(() => {});
    } else {
      document.exitFullscreen().catch(() => {});
    }
  };

  // Toolbar: shown on connect, hidden after a few seconds unless pinned;
  // the top edge of the window brings it back.
  const scheduleHideHud = useCallback((delay = 1200) => {
    if (hudTimerRef.current) clearTimeout(hudTimerRef.current);
    hudTimerRef.current = setTimeout(() => setHudVisible(false), delay);
  }, []);

  const keepHud = useCallback(() => {
    setHudVisible(true);
    if (hudTimerRef.current) clearTimeout(hudTimerRef.current);
  }, []);

  // Revealed from the top edge: hides again unless the pointer moves onto it
  const revealHud = useCallback(() => {
    setHudVisible(true);
    if (!hudPinned) scheduleHideHud(2500);
  }, [hudPinned, scheduleHideHud]);

  useEffect(() => {
    if (phase === 'live' && !hudPinned) scheduleHideHud(3000);
    return () => {
      if (hudTimerRef.current) clearTimeout(hudTimerRef.current);
    };
  }, [phase, hudPinned, scheduleHideHud]);

  // WebSocket lifecycle
  useEffect(() => {
    const ws = new WebSocket(`ws://${host}:${port}/ws`);
    ws.binaryType = 'arraybuffer';
    wsRef.current = ws;
    let closedByUs = false;
    let authFailed = false;
    let firstFrame = true;

    // Up to two frames decode at once (the host keeps at most two in flight);
    // a frame arriving while all decoders are busy waits, replacing any older
    // waiting one, and frames that finish after a newer one are discarded.
    const decoders = createDecoders(2);
    const idle = [...decoders];
    let pendingFrame: ArrayBuffer | null = null;
    let nextSeq = 0;
    let drawnSeq = -1;

    // Shared clipboard: text copied here goes to the host and vice versa.
    // The local clipboard is polled; `clipLast` keeps received text from echoing back.
    let clipLast: string | null = null;
    let clipTimer: ReturnType<typeof setInterval> | null = null;
    const stopClipboard = () => {
      if (clipTimer) clearInterval(clipTimer);
      clipTimer = null;
    };
    const pollClipboard = () => {
      invoke<string | null>('clipboard_get').then(text => {
        if (text && text !== clipLast && channel.ready) {
          clipLast = text;
          channel.sendJson({ type: 'clipboard', text });
        }
      }, stopClipboard);
    };

    let transfers: TransferClient | null = null;
    const channel = new SecureChannel(password, {
      send: data => {
        if (ws.readyState === WebSocket.OPEN) ws.send(data as string | Uint8Array<ArrayBuffer>);
      },
      onReady: () => {
        setPhase(p => (p === 'live' ? p : 'waiting'));
        if (DESKTOP_APP) {
          // What was copied before connecting can be pasted on the host right away
          pollClipboard();
          clipTimer = setInterval(pollClipboard, CLIPBOARD_POLL_MS);
        }
      },
      onJson: msg => {
        if (transfers?.handleJson(msg)) return;
        if (msg?.type === 'clipboard_files' && DESKTOP_APP) {
          const copy = msg as RemoteCopy;
          if (copy.total <= AUTO_FETCH_BYTES) void fetchCopyRef.current(copy, false);
          else setRemoteCopy(copy);
          return;
        }
        // auth_result / screen_info: the canvas follows the size of the frames
        if (msg?.type === 'clipboard' && typeof msg.text === 'string' && DESKTOP_APP) {
          clipLast = msg.text;
          invoke('clipboard_set', { text: msg.text }).catch(() => {});
        }
      },
      onCredential: c => onCredentialRef.current?.(c),
      onFrame: jpeg => onFrame(jpeg.slice().buffer),
      onFile: (id, data) => transfers?.handleFile(id, data),
      onFailure: message => {
        authFailed = true;
        onToastRef.current(message, 'warning');
        ws.close();
      },
    }, credential);
    channelRef.current = channel;
    transfers = new TransferClient(channel, () => ws.bufferedAmount);
    setTransferClient(transfers);
    const ack = () => {
      if (ws.readyState === WebSocket.OPEN) channel.sendJson({ type: 'ack' });
    };
    const draw = (bitmap: ImageBitmap) => {
      const canvas = canvasRef.current;
      const ctx = canvas?.getContext('2d', { alpha: false });
      if (!canvas || !ctx) return;
      // The frame size follows the host's quality profile
      if (canvas.width !== bitmap.width || canvas.height !== bitmap.height) {
        canvas.width = bitmap.width;
        canvas.height = bitmap.height;
        setFrameSize({ w: bitmap.width, h: bitmap.height });
      }
      ctx.drawImage(bitmap, 0, 0);
      if (firstFrame) {
        firstFrame = false;
        setPhase('live');
      }
    };
    const decodeFrame = (data: ArrayBuffer) => {
      const decoder = idle.pop()!;
      const seq = nextSeq++;
      decoder.decode(data).then(bitmap => {
        if (closedByUs) {
          bitmap?.close();
          return;
        }
        if (bitmap) {
          if (seq > drawnSeq) {
            drawnSeq = seq;
            draw(bitmap);
          }
          bitmap.close();
        }
        ack();
        idle.push(decoder);
        if (pendingFrame) {
          const next = pendingFrame;
          pendingFrame = null;
          decodeFrame(next);
        }
      });
    };

    // The host starts the key exchange (hello) as soon as the socket opens
    ws.onopen = () => setPhase('authenticating');
    ws.onmessage = (event) => channel.receive(event.data);

    function onFrame(data: ArrayBuffer) {
      {
        frameCountRef.current++;
        const now = performance.now();
        if (now - lastFpsUpdateRef.current >= 1000) {
          setFps(Math.round((frameCountRef.current * 1000) / (now - lastFpsUpdateRef.current)));
          frameCountRef.current = 0;
          lastFpsUpdateRef.current = now;
        }

        if (idle.length > 0) {
          decodeFrame(data);
        } else {
          // Superseded frame: acknowledge it so the host keeps streaming
          if (pendingFrame) ack();
          pendingFrame = data;
        }
      }
    }

    ws.onerror = () => {
      if (!closedByUs && firstFrame && !authFailed) {
        onToastRef.current(`Impossibile connettersi a ${host}:${port}. Verifica l'indirizzo e che NovaDesk sia aperto.`, 'warning');
      }
    };

    ws.onclose = () => {
      stopClipboard();
      if (closedByUs) return;
      if (!firstFrame && !authFailed) {
        onToastRef.current('Sessione remota terminata', 'info');
      }
      onDisconnectRef.current();
    };

    return () => {
      closedByUs = true;
      stopClipboard();
      transfers?.dispose();
      decoders.forEach(d => d.dispose());
      if (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING) {
        ws.close();
      }
    };
    // `credential` is read once per connection, like the password
  }, [host, port, password]);

  useEffect(() => {
    const handleFsChange = () => setIsFullscreen(!!document.fullscreenElement);
    document.addEventListener('fullscreenchange', handleFsChange);
    return () => document.removeEventListener('fullscreenchange', handleFsChange);
  }, []);

  // Mouse
  const handleMouseMove = (e: MouseEvent<HTMLCanvasElement>) => {
    const p = toRemote(e.clientX, e.clientY);
    if (p) queueMove(p.x, p.y);
  };

  const handleMouseDown = (e: MouseEvent<HTMLCanvasElement>) => {
    e.preventDefault();
    sendWithMoves({ type: 'mouse_down', button: e.button });
  };

  const handleMouseUp = (e: MouseEvent<HTMLCanvasElement>) => {
    e.preventDefault();
    sendWithMoves({ type: 'mouse_up', button: e.button });
  };

  const handleWheel = (e: WheelEvent<HTMLCanvasElement>) => {
    if (e.deltaY === 0) return;
    sendWs({ type: 'mouse_wheel', delta_y: e.deltaY > 0 ? -1 : 1 });
  };

  /** Brings files copied on the remote PC here and puts them on this clipboard. */
  const fetchCopy = async (copy: RemoteCopy, asked: boolean) => {
    if (!transferClient) return;
    setFetchingCopy(true);
    try {
      const dir = await invoke<string>('clipboard_paste_dir');
      const t = await transferClient.download(copyLabel(copy), copy.files.map(f => f.path), localSink(dir));
      if (t.status !== 'done') {
        if (asked) onToastRef.current(t.error ?? 'Copia non riuscita', 'warning');
        return;
      }
      const local = copy.files.map(f => joinPath(dir, f.name));
      await invoke('clipboard_set_files', { paths: local });
      fetchedLocalRef.current = local;
      setRemoteCopy(null);
      onToastRef.current(`${copyLabel(copy)} dal PC remoto: incolla con Ctrl+V`, 'success');
    } catch (e) {
      onToastRef.current(String(e), 'warning');
    } finally {
      setFetchingCopy(false);
    }
  };
  // The connection effect reads it through a ref (it needs the current transfer client)
  const fetchCopyRef = useRef(fetchCopy);
  fetchCopyRef.current = fetchCopy;

  /** Ctrl+V: files copied here are sent first and put on the remote clipboard. */
  const pasteFiles = async (): Promise<boolean> => {
    if (!transferClient) return false;
    const files = await invoke<string[]>('clipboard_files').catch(() => [] as string[]);
    const fetched = fetchedLocalRef.current;
    // Nothing to send, or files that came from there in the first place
    if (files.length === 0 || (files.length === fetched.length && files.every((f, i) => f === fetched[i]))) return true;
    const label = files.length === 1 ? baseName(files[0]) : `${files.length} elementi`;
    const key = JSON.stringify(files);
    let remote = uploadedRef.current?.key === key ? uploadedRef.current.remote : null;
    try {
      if (!remote) {
        onToastRef.current(`Copia di ${label} sul PC remoto…`, 'info');
        const dir = await transferClient.pasteDir();
        const t = await transferClient.upload(label, await localSource(files), dir);
        if (t.status !== 'done') {
          onToastRef.current(t.error ?? 'Copia non riuscita', 'warning');
          return false;
        }
        remote = files.map(f => joinPath(dir, baseName(f)));
        uploadedRef.current = { key, remote };
      }
      await transferClient.pasteSet(remote);
      return true;
    } catch (e) {
      onToastRef.current(e instanceof Error ? e.message : String(e), 'warning');
      return false;
    }
  };
  const pasteFilesRef = useRef(pasteFiles);
  pasteFilesRef.current = pasteFiles;

  // Files dropped on the window go to the folder open in the file manager,
  // or to the remote desktop when it is closed
  const uploadDropped = useCallback(async (source: UploadSource) => {
    if (!transferClient || phaseRef.current !== 'live') return;
    const count = source.files.length;
    if (count === 0 && source.dirs.length === 0) return;
    const label = count === 1 && source.dirs.length === 0 ? source.files[0].rel : `${count} file`;
    const dir = remoteDirRef.current;
    if (!dir) onToastRef.current(`Invio di ${label} sulla Scrivania del PC remoto…`, 'info');
    const t = await transferClient.upload(label, source, dir ?? '@desktop');
    if (t.status === 'done') {
      onToastRef.current(dir ? `${label}: inviato` : `${label}: inviato sulla Scrivania del PC remoto`, 'success');
    } else if (t.status === 'error') {
      onToastRef.current(t.error ?? 'Invio non riuscito', 'warning');
    }
  }, [transferClient]);

  // The desktop app receives dropped files as paths (the webview gets no File objects)
  useEffect(() => {
    if (!DESKTOP_APP) return;
    let unlisten: (() => void) | null = null;
    let disposed = false;
    getCurrentWebview()
      .onDragDropEvent(e => {
        if (e.payload.type === 'drop' && e.payload.paths.length > 0) {
          localSource(e.payload.paths).then(uploadDropped, err => onToastRef.current(String(err), 'warning'));
        }
      })
      .then(u => {
        if (disposed) u();
        else unlisten = u;
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [uploadDropped]);

  const dropOnViewer = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    // The file manager handles drops on its own panes
    if (DESKTOP_APP || filesOpenRef.current) return;
    droppedFiles(e.dataTransfer.items).then(r => uploadDropped(filesSource(r.files, r.dirs)));
  };

  // Keyboard
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (!wsRef.current || wsRef.current.readyState !== WebSocket.OPEN) return;
      // Typing on the on-screen keyboard is sent by its own handler
      if (e.target === softKeyboardRef.current) return;
      // The file manager is local: its keys stay here
      if (filesOpenRef.current) return;
      if (e.key === 'Control') ctrlHeldRef.current = true;
      if (DESKTOP_APP && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'v') {
        e.preventDefault();
        if (e.repeat || pasteRef.current) return;
        const v = { code: e.code, key: e.key };
        pasteRef.current = pasteFilesRef.current().then(ok => {
          if (!ok) return;
          // Ctrl may have been released while the files were travelling
          const pressCtrl = !ctrlHeldRef.current;
          if (pressCtrl) sendWs({ type: 'key_down', code: 'ControlLeft', key: 'Control' });
          sendWs({ type: 'key_down', ...v });
          sendWs({ type: 'key_up', ...v });
          if (pressCtrl) sendWs({ type: 'key_up', code: 'ControlLeft', key: 'Control' });
        }).finally(() => {
          pasteRef.current = null;
        });
        return;
      }
      // Keep keys that the browser/webview would otherwise act on
      if (['Tab', 'Alt', 'Meta', 'F5', 'F11', 'Backspace'].includes(e.key) || e.ctrlKey || e.altKey) {
        e.preventDefault();
      }
      sendWs({ type: 'key_down', code: e.code, key: e.key });
    };

    const handleKeyUp = (e: KeyboardEvent) => {
      if (!wsRef.current || wsRef.current.readyState !== WebSocket.OPEN) return;
      if (e.target === softKeyboardRef.current) return;
      if (filesOpenRef.current) return;
      if (e.key === 'Control') ctrlHeldRef.current = false;
      // Ctrl+V is sent as a whole once its files are on the remote PC
      if (DESKTOP_APP && e.key.toLowerCase() === 'v' && (e.ctrlKey || e.metaKey || pasteRef.current)) return;
      sendWs({ type: 'key_up', code: e.code, key: e.key });
    };

    window.addEventListener('keydown', handleKeyDown);
    window.addEventListener('keyup', handleKeyUp);
    return () => {
      window.removeEventListener('keydown', handleKeyDown);
      window.removeEventListener('keyup', handleKeyUp);
    };
  }, [sendWs]);

  // Touch (direct touch and trackpad modes)
  const handleTouchStart = (e: TouchEvent<HTMLCanvasElement>) => {
    const ts = touchStateRef.current;
    if (e.touches.length === 1) {
      ts.isTwoFinger = false;
      const t = e.touches[0];
      ts.startX = t.clientX;
      ts.startY = t.clientY;
      ts.lastX = t.clientX;
      ts.lastY = t.clientY;
      ts.startTime = performance.now();

      if (ts.longPressTimer) clearTimeout(ts.longPressTimer);
      ts.longPressTimer = setTimeout(() => {
        sendWithMoves({ type: 'mouse_click', button: 2 });
        onToast('Click destro', 'info');
      }, 500);
    } else if (e.touches.length === 2) {
      ts.isTwoFinger = true;
      ts.twoFingerStartY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      if (ts.longPressTimer) clearTimeout(ts.longPressTimer);
    }
  };

  const handleTouchMove = (e: TouchEvent<HTMLCanvasElement>) => {
    const ts = touchStateRef.current;

    if (e.touches.length === 1 && !ts.isTwoFinger) {
      const t = e.touches[0];
      const dx = t.clientX - ts.lastX;
      const dy = t.clientY - ts.lastY;
      const dist = Math.hypot(t.clientX - ts.startX, t.clientY - ts.startY);

      if (dist > 8 && ts.longPressTimer) {
        clearTimeout(ts.longPressTimer);
        ts.longPressTimer = null;
      }

      if (touchMode === 'trackpad') {
        queueRelativeMove(dx * 1.8, dy * 1.8);
      } else {
        const p = toRemote(t.clientX, t.clientY);
        if (p) queueMove(p.x, p.y);
      }

      ts.lastX = t.clientX;
      ts.lastY = t.clientY;
    } else if (e.touches.length === 2) {
      const currentY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      const deltaY = currentY - ts.twoFingerStartY;
      if (Math.abs(deltaY) > 15) {
        sendWs({ type: 'mouse_wheel', delta_y: deltaY > 0 ? 1 : -1 });
        ts.twoFingerStartY = currentY;
      }
    }
  };

  const handleTouchEnd = (e: TouchEvent<HTMLCanvasElement>) => {
    const ts = touchStateRef.current;
    if (ts.longPressTimer) {
      clearTimeout(ts.longPressTimer);
      ts.longPressTimer = null;
    }

    if (!ts.isTwoFinger && e.changedTouches.length > 0) {
      const duration = performance.now() - ts.startTime;
      const dist = Math.hypot(
        e.changedTouches[0].clientX - ts.startX,
        e.changedTouches[0].clientY - ts.startY
      );

      if (wantKeyboardRef.current) softKeyboardRef.current?.focus();

      if (duration < 350 && dist < 10) {
        // Tap -> left click
        if (touchMode === 'direct') {
          const p = toRemote(ts.startX, ts.startY);
          if (p) queueMove(p.x, p.y);
        }
        sendWithMoves({ type: 'mouse_click', button: 0 });
      }
    }
  };

  /** On-screen keyboard: text goes as text_input, editing keys as key presses. */
  const tapKey = (key: string) => {
    sendWs({ type: 'key_down', code: key, key });
    sendWs({ type: 'key_up', code: key, key });
  };

  const resetSoftKeyboard = () => {
    const el = softKeyboardRef.current;
    if (!el) return;
    el.value = KB_SENTINEL;
    el.setSelectionRange(KB_SENTINEL.length, KB_SENTINEL.length);
    kbPrevRef.current = KB_SENTINEL;
  };

  const handleSoftInput = (e: FormEvent<HTMLInputElement>) => {
    const { deleted, text } = kbDiff(kbPrevRef.current, e.currentTarget.value);
    kbPrevRef.current = e.currentTarget.value;
    for (let i = 0; i < deleted; i++) tapKey('Backspace');
    if (text) sendWs({ type: 'text_input', text });
    // Rewriting the field in the middle of a word would confuse the keyboard
    if (!composingRef.current) resetSoftKeyboard();
  };

  const handleSoftKeyDown = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    // Composing keyboards report "Unidentified"; Enter, arrows and hardware keys are real
    if (SOFT_KEYS.includes(e.key)) {
      e.preventDefault();
      tapKey(e.key);
    }
  };

  const setWantKeyboard = (on: boolean) => {
    wantKeyboardRef.current = on;
    setKeyboardOn(on);
  };

  const toggleKeyboard = () => {
    const el = softKeyboardRef.current;
    if (!el) return;
    if (wantKeyboardRef.current) {
      setWantKeyboard(false);
      el.blur();
    } else {
      setWantKeyboard(true);
      resetSoftKeyboard();
      // An already focused field (keyboard closed with Back) would not bring it up again
      el.blur();
      el.focus();
    }
  };

  // Keyboard closed by the system (Back button): the visible area grows back
  useEffect(() => {
    const vv = window.visualViewport;
    if (!IS_TOUCH || !vv) return;
    let full = vv.height;
    let shown = false;
    const update = () => {
      full = Math.max(full, vv.height);
      const visible = vv.height < full - 120;
      if (shown && !visible) setWantKeyboard(false);
      shown = visible;
    };
    const rotated = () => {
      full = 0;
      setTimeout(update, 400);
    };
    vv.addEventListener('resize', update);
    window.addEventListener('orientationchange', rotated);
    return () => {
      vv.removeEventListener('resize', update);
      window.removeEventListener('orientationchange', rotated);
    };
  }, []);

  // A tap would move the focus off the hidden field and close the keyboard.
  // React touch listeners are passive, so this one is added by hand.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!IS_TOUCH || !canvas) return;
    const keepFocus = (e: globalThis.TouchEvent) => {
      if (wantKeyboardRef.current) e.preventDefault();
    };
    canvas.addEventListener('touchstart', keepFocus, { passive: false });
    return () => canvas.removeEventListener('touchstart', keepFocus);
  }, []);

  const phaseText: Record<Exclude<Phase, 'live'>, string> = {
    connecting: 'Connessione in corso…',
    authenticating: 'Verifica della password…',
    waiting: 'In attesa del primo fotogramma…',
  };

  return (
    <div
      className="viewer"
      ref={containerRef}
      onContextMenu={(e) => e.preventDefault()}
      onDragOver={(e) => e.preventDefault()}
      onDrop={dropOnViewer}
      style={frameSize ? { ['--ar' as string]: `${frameSize.w / frameSize.h}` } : undefined}
    >
      <div className="viewer-stage">
        <canvas
          ref={canvasRef}
          className={`remote-canvas${phase === 'live' ? '' : ' hidden'}`}
          width={1920}
          height={1080}
          tabIndex={0}
          onMouseMove={handleMouseMove}
          onMouseDown={handleMouseDown}
          onMouseUp={handleMouseUp}
          onWheel={handleWheel}
          onContextMenu={(e) => e.preventDefault()}
          onTouchStart={handleTouchStart}
          onTouchMove={handleTouchMove}
          onTouchEnd={handleTouchEnd}
        />
      </div>

      <input
        ref={softKeyboardRef}
        className="soft-keyboard"
        type="text"
        autoCapitalize="off"
        autoComplete="off"
        autoCorrect="off"
        spellCheck={false}
        aria-hidden="true"
        defaultValue={KB_SENTINEL}
        onInput={handleSoftInput}
        onKeyDown={handleSoftKeyDown}
        onCompositionStart={() => { composingRef.current = true; }}
        onCompositionEnd={() => {
          composingRef.current = false;
          setTimeout(resetSoftKeyboard, 0);
        }}
      />

      {IS_TOUCH && phase === 'live' && (
        <button
          className={`kb-fab${keyboardOn ? ' active' : ''}`}
          aria-label={keyboardOn ? 'Chiudi la tastiera' : 'Apri la tastiera'}
          title={keyboardOn ? 'Chiudi la tastiera' : 'Apri la tastiera'}
          // Keeps the focus on the hidden field
          onPointerDown={(e) => e.preventDefault()}
          onClick={toggleKeyboard}
        >
          <Keyboard size={22} />
        </button>
      )}

      {!hudVisible && (
        <>
          <div className="hud-trigger" onMouseEnter={revealHud} />
          <button className="hud-handle" aria-label="Mostra barra strumenti" onMouseEnter={revealHud} onClick={revealHud} />
        </>
      )}

      <div
        className={`hud${hudVisible ? '' : ' hidden'}`}
        onMouseEnter={keepHud}
        onMouseLeave={() => { if (!hudPinned) scheduleHideHud(); }}
      >
        <div className="hud-host">
          <span className={`status-dot${phase === 'live' ? ' on' : ''}`} />
          <span className="mono">{host}</span>
        </div>

        <div className="hud-stats">
          <b>{fps}</b> fps{frameSize && <> · {frameSize.w}×{frameSize.h}</>}
        </div>

        <div className="hud-sep" />

        <div className="segmented" role="radiogroup" aria-label="Qualità">
          {(Object.keys(QUALITY) as Quality[]).map(q => (
            <button
              key={q}
              role="radio"
              aria-checked={quality === q}
              className={`hud-btn${quality === q ? ' active' : ''}`}
              onClick={() => changeQuality(q)}
            >
              {QUALITY[q].label}
            </button>
          ))}
        </div>

        <div className="hud-sep" />

        <div className="hud-group">
          {IS_TOUCH && (
            <button
              className="hud-btn"
              title={touchMode === 'trackpad' ? 'Modalità trackpad: tocca per passare al tocco diretto' : 'Tocco diretto: tocca per passare al trackpad'}
              onClick={() => setTouchMode(m => (m === 'trackpad' ? 'direct' : 'trackpad'))}
            >
              {touchMode === 'trackpad' ? <MousePointer2 size={16} /> : <Hand size={16} />}
            </button>
          )}
          <button className="hud-btn" title="Trasferimento file" aria-label="Trasferimento file" onClick={() => setFilesOpen(true)}>
            <FolderOpen size={16} />
          </button>
          <button className="hud-btn" title="Tasto Windows / Super" onClick={() => sendSpecialKey('windows', 'tasto Super')}>
            <Command size={16} />
          </button>
          <button className="hud-btn" title="Invia Ctrl+Alt+Canc" onClick={() => sendSpecialKey('ctrl_alt_del', 'Ctrl+Alt+Canc')}>
            <ShieldAlert size={16} />
          </button>
          <button className="hud-btn" title={isFullscreen ? 'Esci da schermo intero' : 'Schermo intero'} onClick={toggleFullscreen}>
            {isFullscreen ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
          </button>
          <button
            className={`hud-btn${hudPinned ? ' active' : ''}`}
            title={hudPinned ? 'Nascondi automaticamente la barra' : 'Tieni la barra sempre visibile'}
            onClick={() => setHudPinned(p => !p)}
          >
            {hudPinned ? <PinOff size={16} /> : <Pin size={16} />}
          </button>
        </div>

        <div className="hud-sep" />

        <button className="hud-btn danger" onClick={onDisconnect}>
          <X size={16} />
          <span>Disconnetti</span>
        </button>
      </div>

      {remoteCopy && (
        <div className="copy-banner" role="status">
          <ClipboardCopy size={16} />
          <span>
            {copyLabel(remoteCopy)} copiat{remoteCopy.files.length === 1 ? 'o' : 'i'} sul PC remoto ({formatSize(remoteCopy.total)})
          </span>
          <button className="btn btn-primary btn-sm" disabled={fetchingCopy} onClick={() => void fetchCopy(remoteCopy, true)}>
            {fetchingCopy ? <LoaderCircle size={14} className="spin" /> : null}
            <span>{fetchingCopy ? 'Copia in corso…' : 'Copia anche qui'}</span>
          </button>
          <button className="icon-btn" title="Ignora" aria-label="Ignora" onClick={() => setRemoteCopy(null)}><X size={15} /></button>
        </div>
      )}

      {filesOpen && transferClient && (
        <FileManager
          client={transferClient}
          hasLocal={DESKTOP_APP}
          onClose={() => setFilesOpen(false)}
          onToast={onToast}
          onRemoteDir={setRemoteDir}
        />
      )}

      {phase !== 'live' && (
        <div className="viewer-overlay">
          <div className="overlay-box">
            <LoaderCircle size={28} className="spin" />
            <h2>{phaseText[phase]}</h2>
            <span className="mono">{host}:{port}</span>
            <button className="btn btn-secondary btn-sm" onClick={onDisconnect}>Annulla</button>
          </div>
        </div>
      )}
    </div>
  );
};
