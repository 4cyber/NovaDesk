import { useEffect, useRef, useState, useCallback } from 'react';
import type { DragEvent, FC, FormEvent, MouseEvent, PointerEvent as ReactPointerEvent, WheelEvent, TouchEvent, KeyboardEvent as ReactKeyboardEvent } from 'react';
import {
  Maximize2, Minimize2, X, MousePointer2, Hand, ShieldAlert, Command,
  Pin, PinOff, LoaderCircle, Keyboard, FolderOpen, ClipboardCopy, Lock, Monitor, EyeOff, MousePointer
} from 'lucide-react';

/** A screen of the host (`auth_result.monitors`). */
interface HostMonitor {
  name: string;
  width: number;
  height: number;
  primary: boolean;
}
import { TouchMode } from '../types';
import { createDecoders } from '../frameDecoder';
import { kbDiff, KB_SENTINEL } from '../softKeyboard';
import { INTERNET_PORT, shortInternetId } from '../internetId';
import { VideoStream, canDecodeVideo } from '../videoStream';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { SecureChannel } from '../secure/channel';
import { startDecryptWorker } from '../secure/startDecryptWorker';
import type { SavedCredential } from '../secure/channel';
import { TransferClient, baseName, droppedFiles, filesSource, formatSize, joinPath } from '../transfers';
import type { Transfer, UploadSource } from '../transfers';
import { localSink, localSource } from '../localFiles';
import { FileManager } from './FileManager';
import { ANDROID_APP, onBack, setViewerMode } from '../androidApp';

interface RemoteViewerProps {
  host: string;
  port: number;
  /** Overrides `ws://host:port/ws` (Internet hosts go through the app's proxy). */
  socketUrl?: string;
  password?: string;
  /** Remembered fixed password, used when `password` is empty. */
  credential?: SavedCredential;
  onCredential?: (credential: SavedCredential | null) => void;
  /** The host's Internet ID (`null`: Internet access off), told after authentication. */
  onInternetId?: (id: string | null, identityKey: string | null, verified: boolean) => void;
  /** The host's NovaDesk ID (hosts from 21/11 on) and the identity key it proved
   *  (`null`: older host, no proof). `verified`: it proved it knows the password too.
   *  Told before `onInternetId`: the card may move or start over. */
  onDeviceId?: (id: string, identityKey: string | null, verified: boolean) => void;
  /** The saved password no longer fits this host. */
  onStaleCredential?: () => void;
  /** The host must prove this identity key (a saved PC tried at the address where
   *  discovery saw it): another PC there is left at once. */
  expectedIdentity?: string;
  /** Nothing answers at this address. True: the app is trying another route, say nothing. */
  onUnreachable?: () => boolean;
  onDisconnect: () => void;
  onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void;
  /** File transfer only: the host sends no screen and takes no input. */
  filesOnly?: boolean;
}

type Phase = 'connecting' | 'authenticating' | 'approval' | 'waiting' | 'live';
type Quality = 'auto' | 'high' | 'balanced' | 'fast';

/** `adaptive`: the host lowers the picture as much as the link needs while a lot moves
 *  on the screen. The other profiles stay close to what they ask for. */
const QUALITY: Record<Quality, { label: string; hint: string; scale: number; quality: number; adaptive: boolean }> = {
  auto: {
    label: 'Auto',
    hint: 'Immagine piena quando il collegamento regge; se è lento si alleggerisce mentre lo schermo si muove e torna nitida appena si ferma',
    scale: 1.0, quality: 85, adaptive: true,
  },
  high: { label: 'Alta', hint: 'Sempre vicina alla qualità piena, anche a costo di meno fluidità sui collegamenti lenti', scale: 1.0, quality: 85, adaptive: false },
  balanced: { label: 'Bilanciata', hint: 'Immagine a tre quarti: meno banda e meno lavoro per il PC remoto', scale: 0.75, quality: 65, adaptive: false },
  fast: { label: 'Veloce', hint: 'Immagine a metà: la più leggera', scale: 0.5, quality: 45, adaptive: false },
};
/** A LAN address that does not answer within this is not there (a wrong network drops
 *  the packets and the socket would wait for a minute). */
const LAN_CONNECT_MS = 5000;

/** Desktop app: has the clipboard commands of the Rust side. */
const DESKTOP_APP = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
  && !/Android|iPhone|iPad/i.test(navigator.userAgent);
const CLIPBOARD_POLL_MS = 500;
/** Files copied on the remote PC up to this size are fetched right away on a LAN, ready to paste here. */
const AUTO_FETCH_BYTES = 20 * 1024 * 1024;
/** Pings tell the host the viewer is alive; the same timer checks the host. */
const WATCH_INTERVAL_MS = 2000;
/** Hosts send `host_status` every 2 s: this long without any message, the link is dead. */
const HOST_SILENCE_MS = 10000;
/** The same over the Internet, where frames crossing a relay arrive far apart. */
const INTERNET_SILENCE_MS = 30000;

/** Files copied on the remote PC (`clipboard_files` message). */
interface RemoteCopy {
  files: { path: string; name: string; dir: boolean }[];
  count: number;
  total: number;
}

const copyLabel = (c: RemoteCopy) => (c.files.length === 1 ? c.files[0].name : `${c.files.length} elementi`);

/** Shortest spacing (by the time of their events) between two pointer moves sent to the
 *  host: 125 per second, as many as a common mouse reports. */
const MOVE_INTERVAL_MS = 8;
/** Shortest spacing between two scroll messages, and pixels per discrete wheel step. */
const WHEEL_INTERVAL_MS = 16;
const WHEEL_STEP_PX = 120;
const WHEEL_LINE_PX = 16;
/** Pixels of scroll sent per pixel of a two-finger drag (one step every 15 px). */
const TOUCH_SCROLL_GAIN = WHEEL_STEP_PX / 15;
/** A finger held still this long is a right click; lifted sooner, a left click. */
const LONG_PRESS_MS = 500;
/** Mouse events this soon after a touch come from the browser emulating a mouse. */
const TOUCH_MOUSE_GUARD_MS = 800;
const HAS_POINTER_EVENTS = typeof window !== 'undefined' && 'PointerEvent' in window;
/** Time of an input event on the `performance.now()` clock (older webviews stamp events
 *  with the epoch time: then the time it is handled). */
const eventTime = (stamp: number) => {
  const now = performance.now();
  return stamp > 0 && stamp <= now + 1 && now - stamp < 5000 ? stamp : now;
};

/** A mouse or trackpad shows the local pointer, so the host's one is not drawn in the frames. */
const FINE_POINTER = typeof window !== 'undefined' && !!window.matchMedia?.('(pointer: fine)').matches;
/** `KeyboardEvent.metaKey` follows the Win key (not on Linux desktops' WebKitGTK). */
const META_STATE_RELIABLE = typeof navigator !== 'undefined'
  && (/Android/.test(navigator.userAgent) || !/Linux/.test(navigator.userAgent));
/** Lowest scale of "Auto" on a phone: below it text gets too rough. */
const MIN_FIT_SCALE = 0.6;
/** Shortest time between two whole pictures asked again to the host. */
const REDRAW_INTERVAL_MS = 1500;
const IS_TOUCH = typeof window !== 'undefined' && ('ontouchstart' in window || navigator.maxTouchPoints > 0);

/** Phone or tablet: the picture is small and fingers are the only pointer. */
const PHONE = IS_TOUCH && !FINE_POINTER;

/** Keys of the on-screen keyboard sent as key presses (text and Backspace go through the field). */
/** A key as the host expects it: DOM `code` and `key`. */
type ComboKey = [code: string, key: string];
const WIN: ComboKey = ['MetaLeft', 'Meta'];
const ALT: ComboKey = ['AltLeft', 'Alt'];
const CTRL: ComboKey = ['ControlLeft', 'Control'];
const SHIFT: ComboKey = ['ShiftLeft', 'Shift'];
const letter = (c: string): ComboKey => [`Key${c.toUpperCase()}`, c];

/** Combinations this computer would catch for itself: sent from the toolbar menu. */
const SHORTCUTS: { label: string; keys: string; combo: ComboKey[] }[] = [
  { label: 'Menu Start', keys: 'Win', combo: [WIN] },
  { label: 'Mostra desktop', keys: 'Win+D', combo: [WIN, letter('d')] },
  { label: 'Esplora file', keys: 'Win+E', combo: [WIN, letter('e')] },
  { label: 'Esegui', keys: 'Win+R', combo: [WIN, letter('r')] },
  { label: 'Impostazioni', keys: 'Win+I', combo: [WIN, letter('i')] },
  { label: 'Cambia finestra', keys: 'Alt+Tab', combo: [ALT, ['Tab', 'Tab']] },
  { label: 'Chiudi finestra', keys: 'Alt+F4', combo: [ALT, ['F4', 'F4']] },
  { label: 'Gestione attività', keys: 'Ctrl+Maiusc+Esc', combo: [CTRL, SHIFT, ['Escape', 'Escape']] },
  { label: 'Cattura schermata', keys: 'Win+Maiusc+S', combo: [WIN, SHIFT, letter('s')] },
];

const SOFT_KEYS = ['Enter', 'Tab', 'Escape', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Delete', 'Home', 'End'];

export const RemoteViewer: FC<RemoteViewerProps> = ({
  host,
  port,
  socketUrl,
  password = '',
  credential,
  onCredential,
  onInternetId,
  onDeviceId,
  onStaleCredential,
  expectedIdentity,
  onUnreachable,
  onDisconnect,
  onToast,
  filesOnly = false,
}) => {
  const hostLabel = port === INTERNET_PORT ? `Internet · ${shortInternetId(host)}` : host;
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
  const [quality, setQuality] = useState<Quality>('auto');
  const qualityRef = useRef(quality);
  qualityRef.current = quality;
  /** Screen being watched, in its own pixels (`null`: older host). */
  const monitorRef = useRef<HostMonitor | null>(null);
  const sentScaleRef = useRef(1);
  /** "Auto" on a phone: no more pixels than its display has for the picture. A 4K screen
   *  in a 1080 px wide one was sent, decrypted and decoded whole, then shrunk. */
  const fitScale = () => {
    const m = monitorRef.current;
    // Over the Internet the host already lowers the scale to suit the link, starting from
    // the one asked for: both together would leave text a quarter of its size
    if (!PHONE || port === INTERNET_PORT || !m || m.width <= 0 || m.height <= 0) return 1;
    // The keyboard takes half of the screen for a moment: not worth another picture size
    if (wantKeyboardRef.current) return sentScaleRef.current;
    const width = Math.min(window.innerWidth, window.innerHeight * m.width / m.height) * window.devicePixelRatio;
    return Math.min(1, Math.max(MIN_FIT_SCALE, Math.ceil(width / m.width * 20) / 20));
  };
  const qualityMessage = (profile: Quality) => {
    const { quality, adaptive } = QUALITY[profile];
    const scale = profile === 'auto' ? fitScale() : QUALITY[profile].scale;
    sentScaleRef.current = scale;
    return { type: 'set_quality', scale, quality, adaptive };
  };
  /** Picked by hand: a relayed connection no longer lowers it. */
  const qualityChosenRef = useRef(false);
  /** Host's pointer drawn in the frames (it trails behind the local one). */
  const [remoteCursor, setRemoteCursor] = useState(!FINE_POINTER);
  const remoteCursorRef = useRef(remoteCursor);
  remoteCursorRef.current = remoteCursor;
  /** Internet hosts: direct or relayed path and its round-trip time (internet.rs). */
  const [link, setLink] = useState<{ direct: boolean; rtt_ms: number } | null>(null);
  const [fps, setFps] = useState(0);
  /** How the picture arrives: H.264 video or JPEG pictures (`null`: nothing yet). */
  const [codec, setCodec] = useState<'video' | 'jpeg' | null>(null);
  /** UAC prompt or lock screen on the remote PC: the image is frozen until someone answers there. */
  const [protectedDesktop, setProtectedDesktop] = useState(false);
  /** Physical mouse and keyboard of the remote PC blocked (`block_input`). */
  const [inputBlocked, setInputBlocked] = useState(false);
  /** From `auth_result`: hosts before 28/10/2026 send neither (`features` null). */
  /** The host's screen is blacked out for whoever sits there (`privacy`). */
  const [privacyOn, setPrivacyOn] = useState(false);
  /** Verification code of a request without password, while it waits. */
  const [approvalCode, setApprovalCode] = useState<string | null>(null);
  const [monitors, setMonitors] = useState<HostMonitor[]>([]);
  const [monitorIndex, setMonitorIndex] = useState(0);
  const [hostInfo, setHostInfo] = useState<{ version: string | null; features: string[] | null } | null>(null);
  const inputBlockedRef = useRef(false);
  /** Pending `block_input` request: warns if the host never answers. */
  const blockTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => {
    if (blockTimerRef.current) clearTimeout(blockTimerRef.current);
  }, []);
  const [frameSize, setFrameSize] = useState<{ w: number; h: number } | null>(null);
  const [hudVisible, setHudVisible] = useState(true);
  const [hudPinned, setHudPinned] = useState(false);
  const hudTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // File transfer: one client per connection; the file manager shows over the screen
  const [transferClient, setTransferClient] = useState<TransferClient | null>(null);
  const [filesOpen, setFilesOpen] = useState(filesOnly);
  const filesOpenRef = useRef(false);
  filesOpenRef.current = filesOpen;
  // Folder open on the remote side of the file manager: dropped files go there
  const remoteDirRef = useRef<string | null>(null);
  const setRemoteDir = useCallback((dir: string | null) => { remoteDirRef.current = dir; }, []);

  // Copy and paste of files (desktop app)
  const [remoteCopy, setRemoteCopy] = useState<RemoteCopy | null>(null);
  /** Transfers in progress, shown over the screen while the file manager is closed. */
  const [activeTransfers, setActiveTransfers] = useState<Transfer[]>([]);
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
  const onInternetIdRef = useRef(onInternetId);
  onInternetIdRef.current = onInternetId;
  const onDeviceIdRef = useRef(onDeviceId);
  onDeviceIdRef.current = onDeviceId;
  const onStaleCredentialRef = useRef(onStaleCredential);
  onStaleCredentialRef.current = onStaleCredential;
  const onUnreachableRef = useRef(onUnreachable);
  onUnreachableRef.current = onUnreachable;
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
    twoFingerLastX: number;
    twoFingerLastY: number;
    /** Held still long enough: lifting it is a right click, moving it a drag. */
    longPressed: boolean;
    /** Left button down on the host while the finger moves. */
    dragging: boolean;
    /** Last touch event: mouse events right after it are the browser's emulation. */
    lastTouch: number;
  }>({
    lastX: 0,
    lastY: 0,
    startX: 0,
    startY: 0,
    startTime: 0,
    longPressTimer: null,
    isTwoFinger: false,
    twoFingerLastX: 0,
    twoFingerLastY: 0,
    longPressed: false,
    dragging: false,
    lastTouch: -Infinity,
  });

  /** False until the host proves `expectedIdentity`, when there is one: nothing typed
   *  here goes to it before that. */
  const trustedRef = useRef(!expectedIdentity);
  const sendWs = useCallback((msg: object) => {
    if (trustedRef.current && wsRef.current && wsRef.current.readyState === WebSocket.OPEN) {
      channelRef.current?.sendJson(msg);
    }
  }, []);

  // Pointer motion: at most one message every MOVE_INTERVAL_MS (by the time of the
  // events), each with the time its event happened. It used to go once per animation
  // frame, which a busy page (decrypting and drawing frames) delays: moves then left in
  // bunches and the host applied them that way, so what follows the pointer over there
  // (a dragged window, a scrolled page) moved in jerks. Hosts that know `t` apply each
  // move with the spacing it had here (src-tauri/src/playout.rs); older ones ignore it.
  const pendingMoveRef = useRef<{ x: number; y: number; t: number } | null>(null);
  const pendingRelRef = useRef({ dx: 0, dy: 0 });
  const lastMoveAtRef = useRef(-Infinity);
  /** Mouse buttons pressed on the host and not released yet. */
  const heldButtonsRef = useRef(new Set<number>());
  const lastRelAtRef = useRef(-Infinity);
  const moveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const flushMoves = useCallback(() => {
    if (moveTimerRef.current !== null) clearTimeout(moveTimerRef.current);
    moveTimerRef.current = null;
    const move = pendingMoveRef.current;
    if (move) {
      sendWs({ type: 'mouse_move', x: move.x, y: move.y, t: Math.round(move.t * 10) / 10 });
      lastMoveAtRef.current = move.t;
      pendingMoveRef.current = null;
    }
    // Whole pixels, the rest waits for the next move: the host rounds every message, and
    // a slow finger (less than half a pixel at a time) did not move the pointer at all
    const rel = pendingRelRef.current;
    const dx = Math.trunc(rel.dx);
    const dy = Math.trunc(rel.dy);
    if (dx !== 0 || dy !== 0) {
      sendWs({ type: 'mouse_move_relative', dx, dy });
      lastRelAtRef.current = performance.now();
      pendingRelRef.current = { dx: rel.dx - dx, dy: rel.dy - dy };
    }
  }, [sendWs]);

  /** Sends now if the last move went at least MOVE_INTERVAL_MS before `since`, else soon. */
  const flushAfter = useCallback((since: number) => {
    if (since >= MOVE_INTERVAL_MS) flushMoves();
    else if (moveTimerRef.current === null) moveTimerRef.current = setTimeout(flushMoves, MOVE_INTERVAL_MS - since);
  }, [flushMoves]);

  /** A pointer position (0..1) and the time of its event (`eventTime`). */
  const queueMove = useCallback((x: number, y: number, t: number) => {
    pendingMoveRef.current = { x, y, t };
    flushAfter(t - lastMoveAtRef.current);
  }, [flushAfter]);

  const queueRelativeMove = useCallback((dx: number, dy: number) => {
    pendingRelRef.current.dx += dx;
    pendingRelRef.current.dy += dy;
    flushAfter(performance.now() - lastRelAtRef.current);
  }, [flushAfter]);

  // Buttons must apply at the latest pointer position, so flush pending motion first
  const sendWithMoves = useCallback((msg: object) => {
    flushMoves();
    sendWs(msg);
  }, [flushMoves, sendWs]);

  // Wheel / trackpad scrolling: accumulate pixel deltas and send at most every 16 ms.
  // `delta_y` keeps integer steps for older hosts while `px_y` / `px_x` carry smooth pixels.
  const pendingWheelRef = useRef({ x: 0, y: 0 });
  const legacyWheelRemRef = useRef(0);
  const lastWheelAtRef = useRef(-Infinity);
  const wheelTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const flushWheel = useCallback(() => {
    if (wheelTimerRef.current !== null) clearTimeout(wheelTimerRef.current);
    wheelTimerRef.current = null;
    const { x, y } = pendingWheelRef.current;
    if (x === 0 && y === 0) return;
    pendingWheelRef.current = { x: 0, y: 0 };
    const now = performance.now();
    if (now - lastWheelAtRef.current > 500 || (y !== 0 && y * legacyWheelRemRef.current < 0)) {
      legacyWheelRemRef.current = 0;
    }
    lastWheelAtRef.current = now;
    const totalY = legacyWheelRemRef.current + y;
    const stepsY = Math.trunc(totalY / WHEEL_STEP_PX) || 0;
    legacyWheelRemRef.current = totalY - stepsY * WHEEL_STEP_PX;
    sendWs({
      type: 'mouse_wheel',
      delta_y: stepsY,
      px_y: Math.round(y * 10) / 10,
      ...(x !== 0 ? { px_x: Math.round(x * 10) / 10 } : {}),
    });
  }, [sendWs]);

  const queueWheel = useCallback((pxX: number, pxY: number) => {
    if (pxX === 0 && pxY === 0) return;
    pendingWheelRef.current.x += pxX;
    pendingWheelRef.current.y += pxY;
    const since = performance.now() - lastWheelAtRef.current;
    if (since >= WHEEL_INTERVAL_MS) flushWheel();
    else if (wheelTimerRef.current === null) wheelTimerRef.current = setTimeout(flushWheel, WHEEL_INTERVAL_MS - since);
  }, [flushWheel]);

  useEffect(() => () => {
    if (moveTimerRef.current !== null) clearTimeout(moveTimerRef.current);
    if (wheelTimerRef.current !== null) clearTimeout(wheelTimerRef.current);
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

  const changeQuality = (profile: Quality, byHand = true) => {
    if (byHand) qualityChosenRef.current = true;
    if (profile === quality) return;
    setQuality(profile);
    sendWs(qualityMessage(profile));
  };

  // Phone turned, bars hidden, another screen picked: the size that fits changes
  useEffect(() => {
    if (!PHONE || phase !== 'live') return;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const refit = () => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        // Every change costs a whole picture: only if there is one
        if (qualityRef.current === 'auto' && fitScale() !== sentScaleRef.current) sendWs(qualityMessage('auto'));
      }, 500);
    };
    monitorRef.current = monitors[monitorIndex] ?? null;
    refit();
    window.addEventListener('resize', refit);
    return () => {
      if (timer) clearTimeout(timer);
      window.removeEventListener('resize', refit);
    };
  }, [phase, monitors, monitorIndex]);

  // Android: display on and full screen during the session
  useEffect(() => {
    if (phase !== 'live' || filesOnly) return;
    setViewerMode(true);
    return () => setViewerMode(false);
  }, [phase, filesOnly]);

  const toggleRemoteCursor = () => {
    const show = !remoteCursor;
    setRemoteCursor(show);
    sendWs({ type: 'set_quality', cursor: show });
  };

  // Internet hosts: which path the connection takes. n0's free relays carry about
  // 1 MB/s. Hosts with `adaptive` lighten the picture by themselves; with older ones
  // the quality drops to "Veloce" over a relay, unless picked by hand.
  const isInternet = port === INTERNET_PORT;
  const relayed = !!link && !link.direct;
  useEffect(() => {
    if (!isInternet || phase !== 'live') return;
    const poll = () => {
      invoke<{ direct: boolean; rtt_ms: number } | null>('internet_link', { id: host }).then(setLink, () => {});
    };
    poll();
    const timer = setInterval(poll, 2000);
    return () => clearInterval(timer);
  }, [isInternet, phase, host]);
  useEffect(() => {
    if (!relayed || !hostInfo || hostInfo.features?.includes('adaptive')) return;
    if (qualityChosenRef.current || quality === 'fast') return;
    changeQuality('fast', false);
    onToast('Connessione tramite relay (banda limitata): qualità ridotta per avere più fluidità', 'info');
  }, [relayed, hostInfo]);

  const sendSpecialKey = (key: string, label: string) => {
    sendWs({ type: 'special_key', key });
    onToast(`Inviato ${label}`, 'info');
  };

  // Shortcuts menu. Combos travel as plain key presses: hosts of any version understand them
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const shortcutsRef = useRef<HTMLDivElement | null>(null);
  const sendShortcut = (s: (typeof SHORTCUTS)[number]) => {
    setShortcutsOpen(false);
    for (const [code, key] of s.combo) sendWs({ type: 'key_down', code, key });
    for (const [code, key] of [...s.combo].reverse()) sendWs({ type: 'key_up', code, key });
    onToast(`Inviato ${s.keys}`, 'info');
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

  const hudPinnedRef = useRef(hudPinned);
  hudPinnedRef.current = hudPinned;
  useEffect(() => {
    if (!shortcutsOpen) return;
    // The toolbar holding the menu stays up while it is open
    keepHud();
    const close = (e: PointerEvent) => {
      if (!shortcutsRef.current?.contains(e.target as Node)) setShortcutsOpen(false);
    };
    document.addEventListener('pointerdown', close);
    return () => {
      document.removeEventListener('pointerdown', close);
      if (!hudPinnedRef.current) scheduleHideHud(3000);
    };
  }, [shortcutsOpen, keepHud, scheduleHideHud]);

  // Android's Back closes what is open, then asks twice before leaving the session: with
  // the trackpad a finger easily starts from the edge, which is the same gesture
  const shortcutsOpenRef = useRef(shortcutsOpen);
  shortcutsOpenRef.current = shortcutsOpen;
  useEffect(() => {
    let last = -Infinity;
    return onBack(() => {
      if (phaseRef.current !== 'live') onDisconnectRef.current();
      else if (shortcutsOpenRef.current) setShortcutsOpen(false);
      else if (filesOpenRef.current && !filesOnly) setFilesOpen(false);
      else if (performance.now() - last < 2500) onDisconnectRef.current();
      else {
        last = performance.now();
        onToastRef.current('Torna indietro di nuovo per disconnetterti', 'info');
      }
    });
  }, [filesOnly]);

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
    const ws = new WebSocket(socketUrl ?? `ws://${host}:${port}/ws`);
    ws.binaryType = 'arraybuffer';
    wsRef.current = ws;
    trustedRef.current = !expectedIdentity;
    let closedByUs = false;
    let authFailed = false;
    let firstFrame = true;
    // The socket opened: something answers at this address
    let opened = false;
    let failed = false;
    // The local proxy of an Internet host answers at once: only LAN addresses can hang
    const connectTimer = port === INTERNET_PORT ? null : setTimeout(() => {
      if (!opened) ws.close();
    }, LAN_CONNECT_MS);
    // Hosts that send `host_status` can be timed out; older ones stay quiet on a still screen
    let hostBeats = false;
    let lastMessageAt = performance.now();
    // Over the Internet a single frame can take seconds to cross a relay, and nothing
    // else arrives meanwhile: a short silence there is not a dead host
    const silenceMs = port === INTERNET_PORT ? INTERNET_SILENCE_MS : HOST_SILENCE_MS;

    // Up to two pictures decode at once (the host keeps at most three in flight) and
    // are drawn in the order they came: a patch only makes sense over the picture
    // before it. A whole frame replaces whatever is still waiting to be decoded.
    const decoders = createDecoders(2);
    // Hosts that know H.264 send the screen as video to viewers that decode it
    const videoSupport = canDecodeVideo();
    let lastCodec: 'video' | 'jpeg' | null = null;
    setCodec(null);
    const video = new VideoStream({
      onPicture: frame => {
        if (!closedByUs) draw(frame);
        frame.close();
      },
      onDone: () => {
        if (!closedByUs) ack();
      },
      requestKeyframe: () => {
        if (channel.ready && ws.readyState === WebSocket.OPEN) channel.sendJson({ type: 'keyframe' });
      },
      giveUp: () => {
        if (channel.ready && ws.readyState === WebSocket.OPEN) channel.sendJson({ type: 'set_quality', video: [] });
      },
    });
    // A whole picture again: this one lost pieces, and the host only sends what changes.
    // Every `set_quality` makes any host send one
    let redrawnAt = -Infinity;
    const redraw = () => {
      const now = performance.now();
      if (closedByUs || filesOnly || !trustedRef.current || !channel.ready || now - redrawnAt < REDRAW_INTERVAL_MS) return;
      redrawnAt = now;
      channel.sendJson(qualityMessage(qualityRef.current));
    };
    // The GPU forgot the canvas (driver reset, phone back from the background): it is black
    const canvas = canvasRef.current;
    canvas?.addEventListener('contextrestored', redraw);
    const onVisible = () => {
      if (PHONE && !document.hidden) redraw();
    };
    document.addEventListener('visibilitychange', onVisible);
    const idle = [...decoders];
    // `w`, `h`: the area a smaller patch is stretched over (`KIND_STRETCH`)
    type Area = { x: number; y: number; w?: number; h?: number };
    type Job = { whole: ArrayBuffer } | { patches: (Area & { data: ArrayBuffer })[] };
    type Drawn = { whole: ImageBitmap | null } | { patches: (Area & { bitmap: ImageBitmap | null })[] };
    const waiting: Job[] = [];
    const decoded = new Map<number, Drawn>();
    let nextSeq = 0;
    let nextDraw = 0;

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
    const startClipboard = () => {
      if (!DESKTOP_APP || filesOnly || clipTimer) return;
      // What was copied before connecting can be pasted on the host right away, if
      // the host proved it knows the password. Without one (access request) nothing
      // proves who it is: only what is copied during the session goes there, not a
      // password copied a minute ago
      if (channel.verified) pollClipboard();
      else invoke<string | null>('clipboard_get').then(text => { clipLast = text ?? null; }, () => {});
      clipTimer = setInterval(pollClipboard, CLIPBOARD_POLL_MS);
    };

    let transfers: TransferClient | null = null;
    const channel = new SecureChannel(password, {
      send: data => {
        if (ws.readyState === WebSocket.OPEN) ws.send(data as string | Uint8Array<ArrayBuffer>);
      },
      onReady: () => {
        setPhase(p => (p === 'live' ? p : 'waiting'));
        if (trustedRef.current) startClipboard();
      },
      onJson: msg => {
        // `auth_result` comes first and proves the identity: nothing else counts before it
        if (!trustedRef.current && msg?.type !== 'auth_result') return;
        if (msg?.type === 'host_status') {
          hostBeats = true;
          setProtectedDesktop(!!msg.protected_desktop);
          const blocked = !!msg.input_blocked;
          // Ended over there: Ctrl+Alt+Canc, lock screen or UAC prompt
          if (inputBlockedRef.current && !blocked) {
            onToastRef.current('Mouse e tastiera del PC remoto sono di nuovo sbloccati', 'info');
          }
          inputBlockedRef.current = blocked;
          setInputBlocked(blocked);
          return;
        }
        if (msg?.type === 'input_block') {
          if (blockTimerRef.current) clearTimeout(blockTimerRef.current);
          blockTimerRef.current = null;
          inputBlockedRef.current = !!msg.enabled;
          setInputBlocked(!!msg.enabled);
          if (msg.error) onToastRef.current(msg.error, 'warning');
          else onToastRef.current(msg.enabled
            ? 'Mouse e tastiera del PC remoto bloccati: chi è lì può sbloccarli con Ctrl+Alt+Canc'
            : 'Mouse e tastiera del PC remoto sbloccati', 'info');
          return;
        }
        if (msg?.type === 'auth_result' && msg.success && filesOnly) {
          // Older hosts ignore the request and would start capturing the screen
          if (msg.mode !== 'files') {
            authFailed = true;
            closedByUs = true;
            ws.close();
            onToastRef.current('Il PC remoto ha una versione di NovaDesk senza il solo trasferimento file: aggiornala, o collegati normalmente', 'warning');
            onDisconnectRef.current();
            return;
          }
          firstFrame = false;
          setPhase('live');
        }
        if (msg?.type === 'auth_result' && msg.success) {
          setHostInfo({
            version: typeof msg.version === 'string' ? msg.version : null,
            features: Array.isArray(msg.features) ? msg.features : null,
          });
          if (Array.isArray(msg.monitors)) {
            setMonitors(msg.monitors);
            monitorRef.current = msg.monitors[typeof msg.monitor === 'number' ? msg.monitor : 0] ?? null;
          }
          // Hosts from 1.0.14 prove their identity key (the same as their Internet ID)
          const deviceId = typeof msg.device_id === 'string' ? msg.device_id : null;
          const identityKey = deviceId && 'identity' in msg ? channel.verifyIdentity(msg.identity, deviceId) : null;
          if (expectedIdentity && identityKey !== expectedIdentity) {
            authFailed = true;
            closedByUs = true;
            ws.close();
            onToastRef.current('A quell\'indirizzo ora risponde un altro PC: la connessione è stata chiusa', 'warning');
            onDisconnectRef.current();
            return;
          }
          trustedRef.current = true;
          startClipboard();
          if ('identity' in msg && !identityKey) {
            // A proof that does not check out: remember nothing this host claims
            console.warn('NovaDesk: prova d\'identità del PC remoto non valida');
          } else {
            const internetId = typeof msg.internet_id === 'string' ? msg.internet_id : null;
            // Hosts before 28/10 do not send it: nothing to change then. Hosts with a
            // proof can only announce their own key as Internet ID
            if (deviceId) onDeviceIdRef.current?.(deviceId, identityKey, channel.verified);
            if ('internet_id' in msg) {
              onInternetIdRef.current?.(identityKey && internetId !== identityKey ? null : internetId, identityKey, channel.verified);
            }
          }
          if (typeof msg.monitor === 'number') setMonitorIndex(msg.monitor);
          // Only what changes on the screen, drawn over the picture already here, lighter
          // areas stretched over it, or a video stream if this viewer decodes H.264. Older
          // hosts ignore what they do not know and keep sending whole frames with their pointer.
          // Video only over the Internet: it takes 10x less bandwidth, but on a LAN, where
          // bandwidth is plenty, JPEG areas kept a few more frames per second at 2160x1440.
          void videoSupport.then(supported => {
            if (closedByUs) return;
            channel.sendJson({
              ...qualityMessage(qualityRef.current),
              patches: true,
              stretch: true,
              video: supported && !video.failed && port === INTERNET_PORT ? ['h264'] : [],
              ...(remoteCursorRef.current ? {} : { cursor: false }),
            });
          });
        }
        if (msg?.type === 'privacy') {
          setPrivacyOn(!!msg.enabled);
          if (msg.error) onToastRef.current(msg.error, 'warning');
          else onToastRef.current(msg.enabled
            ? 'Schermo del PC remoto oscurato: chi è lì vede nero, tu continui a vedere tutto'
            : 'Schermo del PC remoto di nuovo visibile', 'info');
          return;
        }
        if (msg?.type === 'monitor' && typeof msg.index === 'number') {
          // Resolution changed, or a screen plugged or unplugged during the session
          if (Array.isArray(msg.monitors)) setMonitors(msg.monitors);
          setMonitorIndex(msg.index);
          return;
        }
        if (transfers?.handleJson(msg)) return;
        if (msg?.type === 'clipboard_files' && DESKTOP_APP) {
          const copy = msg as RemoteCopy;
          // Fetched right away only on a LAN and from a host that proved the password
          if (port !== INTERNET_PORT && channel.verified && copy.total <= AUTO_FETCH_BYTES) void fetchCopyRef.current(copy, false);
          else setRemoteCopy(copy);
          return;
        }
        // auth_result / screen_info: the canvas follows the size of the frames
        if (msg?.type === 'clipboard' && typeof msg.text === 'string' && DESKTOP_APP) {
          clipLast = msg.text;
          // Said every time: copying over there with nothing to see here looked like it did not work
          invoke('clipboard_set', { text: msg.text }).then(
            () => onToastRef.current('Testo copiato dal PC remoto: incollalo qui con Ctrl+V', 'success'),
            e => onToastRef.current(String(e), 'warning'),
          );
        }
      },
      onCredential: c => onCredentialRef.current?.(c),
      onStaleCredential: () => onStaleCredentialRef.current?.(),
      // From the decryption worker the frame has a buffer of its own: no copy
      onFrame: jpeg => onFrame(jpeg.byteOffset === 0 && jpeg.byteLength === jpeg.buffer.byteLength
        ? jpeg.buffer as ArrayBuffer
        : jpeg.slice().buffer),
      onPatch: payload => {
        if (!trustedRef.current) return;
        // See `pack_patches` in server.rs: count, then x, y, length and JPEG of each
        const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
        const patches: (Area & { data: ArrayBuffer })[] = [];
        let at = 1;
        for (let i = 0; i < payload[0] && at + 8 <= payload.length; i++) {
          const len = view.getUint32(at + 4, true);
          patches.push({ x: view.getUint16(at, true), y: view.getUint16(at + 2, true), data: payload.slice(at + 8, at + 8 + len).buffer });
          at += 8 + len;
        }
        onFrame({ patches });
      },
      onStretch: payload => {
        if (!trustedRef.current) return;
        // See `pack_stretched` in server.rs: count, then x, y, width, height, length and JPEG of each
        const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
        const patches: (Area & { data: ArrayBuffer })[] = [];
        let at = 1;
        for (let i = 0; i < payload[0] && at + 12 <= payload.length; i++) {
          const len = view.getUint32(at + 8, true);
          patches.push({
            x: view.getUint16(at, true),
            y: view.getUint16(at + 2, true),
            w: view.getUint16(at + 4, true),
            h: view.getUint16(at + 6, true),
            data: payload.slice(at + 12, at + 12 + len).buffer,
          });
          at += 12 + len;
        }
        onFrame({ patches });
      },
      onVideo: payload => {
        if (!trustedRef.current) return;
        if (lastCodec !== 'video') setCodec(lastCodec = 'video');
        countFrame();
        video.push(payload);
      },
      onFile: (id, data) => transfers?.handleFile(id, data),
      onWaitingApproval: (_timeout, code) => {
        setApprovalCode(code);
        setPhase('approval');
      },
      onFailure: message => {
        authFailed = true;
        onToastRef.current(message, 'warning');
        ws.close();
      },
    }, credential);
    channel.filesOnly = filesOnly;
    // Decryption off the main thread: it cost ~2.5 ms per frame in WebKitGTK, more on Android
    const decryptWorker = startDecryptWorker();
    if (decryptWorker) channel.useWorker(decryptWorker);
    channelRef.current = channel;
    transfers = new TransferClient(channel, () => ws.bufferedAmount);
    setTransferClient(transfers);
    const ack = () => {
      if (ws.readyState === WebSocket.OPEN) channel.sendJson({ type: 'ack' });
    };
    const draw = (picture: ImageBitmap | VideoFrame) => {
      const canvas = canvasRef.current;
      const ctx = canvas?.getContext('2d', { alpha: false });
      if (!canvas || !ctx) return;
      const [width, height] = 'displayWidth' in picture
        ? [picture.displayWidth, picture.displayHeight]
        : [picture.width, picture.height];
      // The frame size follows the host's quality profile
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width;
        canvas.height = height;
        setFrameSize({ w: width, h: height });
      }
      ctx.drawImage(picture, 0, 0);
      if (firstFrame) {
        firstFrame = false;
        setPhase('live');
      }
    };
    /** A changed area, drawn over the picture already there. */
    const drawPatch = (bitmap: ImageBitmap, { x, y, w, h }: Area) => {
      const ctx = canvasRef.current?.getContext('2d', { alpha: false });
      if (w && h) ctx?.drawImage(bitmap, x, y, w, h);
      else ctx?.drawImage(bitmap, x, y);
    };
    const show = (result: Drawn) => {
      if ('whole' in result) {
        if (!result.whole) redraw();
        else if (!closedByUs) draw(result.whole);
        result.whole?.close();
        return;
      }
      if (result.patches.some(p => !p.bitmap)) redraw();
      for (const p of result.patches) {
        if (p.bitmap && !closedByUs) drawPatch(p.bitmap, p);
        p.bitmap?.close();
      }
    };
    const decodeNext = () => {
      while (idle.length > 0 && waiting.length > 0) {
        const job = waiting.shift()!;
        const decoder = idle.pop()!;
        const seq = nextSeq++;
        const work: Promise<Drawn> = 'whole' in job
          ? decoder.decode(job.whole).then(whole => ({ whole }))
          : Promise.all(job.patches.map(({ data, ...area }) => decoder.decode(data).then(bitmap => ({ ...area, bitmap }))))
            .then(patches => ({ patches }));
        work.then(result => {
          decoded.set(seq, result);
          idle.push(decoder);
          // In order, each one acknowledged once it is on screen
          for (let next = decoded.get(nextDraw); next; next = decoded.get(nextDraw)) {
            decoded.delete(nextDraw++);
            show(next);
            if (!closedByUs) ack();
          }
          decodeNext();
        });
      }
    };

    // The host starts the key exchange (hello) as soon as the socket opens
    ws.onopen = () => {
      opened = true;
      setPhase('authenticating');
    };
    ws.onmessage = (event) => {
      lastMessageAt = performance.now();
      channel.receive(event.data);
    };

    let lastTick = performance.now();
    const watchTimer = setInterval(() => {
      const now = performance.now();
      // Timers were suspended (app in background): the silence is ours, not the host's
      if (now - lastTick > WATCH_INTERVAL_MS * 2) lastMessageAt = now;
      lastTick = now;
      // No frames: the counter drops to 0 instead of keeping the last value
      if (now - lastFpsUpdateRef.current >= WATCH_INTERVAL_MS) {
        setFps(0);
        frameCountRef.current = 0;
        lastFpsUpdateRef.current = now;
      }
      if (channel.ready && ws.readyState === WebSocket.OPEN) channel.sendJson({ type: 'ping' });
      if (hostBeats && now - lastMessageAt > silenceMs) {
        // On a dead link the socket can stay "closing" for minutes: leave now
        closedByUs = true;
        clearInterval(watchTimer);
        stopClipboard();
        ws.close();
        onToastRef.current(`Il PC remoto non risponde da ${silenceMs / 1000} secondi: connessione chiusa`, 'warning');
        onDisconnectRef.current();
      }
    }, WATCH_INTERVAL_MS);

    function countFrame() {
      frameCountRef.current++;
      const now = performance.now();
      if (now - lastFpsUpdateRef.current >= 1000) {
        setFps(Math.round((frameCountRef.current * 1000) / (now - lastFpsUpdateRef.current)));
        frameCountRef.current = 0;
        lastFpsUpdateRef.current = now;
      }
    }

    function onFrame(data: ArrayBuffer | Extract<Job, { patches: unknown }>) {
      if (!trustedRef.current) return;
      {
        if (lastCodec !== 'jpeg') setCodec(lastCodec = 'jpeg');
        countFrame();

        if (typeof data === 'object' && 'patches' in data) {
          waiting.push(data);
        } else {
          // Superseded pictures: acknowledged so the host keeps streaming
          waiting.forEach(ack);
          waiting.length = 0;
          waiting.push({ whole: data });
        }
        decodeNext();
      }
    }

    ws.onerror = () => {
      failed = true;
    };

    ws.onclose = () => {
      stopClipboard();
      clearInterval(watchTimer);
      if (connectTimer) clearTimeout(connectTimer);
      if (closedByUs) return;
      // Nothing at this address: the app may know another way to this PC (its Internet ID)
      if (!opened && onUnreachableRef.current?.()) return;
      if ((failed || !opened) && firstFrame && !authFailed) {
        onToastRef.current(`Impossibile connettersi a ${hostLabel}. Verifica l'indirizzo e che NovaDesk sia aperto.`, 'warning');
      }
      if (!firstFrame && !authFailed) {
        onToastRef.current('Sessione remota terminata', 'info');
      }
      onDisconnectRef.current();
    };

    return () => {
      closedByUs = true;
      stopClipboard();
      clearInterval(watchTimer);
      if (connectTimer) clearTimeout(connectTimer);
      canvas?.removeEventListener('contextrestored', redraw);
      document.removeEventListener('visibilitychange', onVisible);
      transfers?.dispose();
      channel.close();
      decoders.forEach(d => d.dispose());
      video.close();
      if (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING) {
        ws.close();
      }
    };
    // `credential` is read once per connection, like the password
  }, [host, port, password, socketUrl, filesOnly, expectedIdentity]);

  useEffect(() => {
    const handleFsChange = () => setIsFullscreen(!!document.fullscreenElement);
    document.addEventListener('fullscreenchange', handleFsChange);
    return () => document.removeEventListener('fullscreenchange', handleFsChange);
  }, []);

  // Mouse (and pen): pointer events, whose coalesced samples keep the path the pointer
  // took while the page was busy; mouse events where there are none
  const handleMouseMove = (e: MouseEvent<HTMLCanvasElement>) => {
    const p = toRemote(e.clientX, e.clientY);
    if (p) queueMove(p.x, p.y, eventTime(e.timeStamp));
  };

  const handlePointerMove = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    if (e.pointerType === 'touch') return;
    const native = e.nativeEvent;
    const samples = typeof native.getCoalescedEvents === 'function' ? native.getCoalescedEvents() : [];
    for (const sample of samples.length > 0 ? samples : [native]) {
      const p = toRemote(sample.clientX, sample.clientY);
      if (p) queueMove(p.x, p.y, eventTime(sample.timeStamp));
    }
  };

  /** Mouse events the browser makes up after a tap: the touch handlers already clicked. */
  const fromTouch = (e: MouseEvent<HTMLCanvasElement>) =>
    (e.nativeEvent as globalThis.MouseEvent & { sourceCapabilities?: { firesTouchEvents?: boolean } }).sourceCapabilities?.firesTouchEvents === true
    || performance.now() - touchStateRef.current.lastTouch < TOUCH_MOUSE_GUARD_MS;

  const handleMouseDown = (e: MouseEvent<HTMLCanvasElement>) => {
    e.preventDefault();
    if (fromTouch(e)) return;
    heldButtonsRef.current.add(e.button);
    sendWithMoves({ type: 'mouse_down', button: e.button });
  };

  /** A drag stays on the canvas: the toolbar under the pointer does not take it over. */
  const handlePointerDown = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    if (e.pointerType === 'touch') return;
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch { /* pointer already gone */ }
  };

  // Released anywhere, also outside the picture or the window: a release that never
  // reaches the host leaves the button pressed over there
  useEffect(() => {
    const release = (e: globalThis.MouseEvent) => {
      if (!heldButtonsRef.current.delete(e.button)) return;
      e.preventDefault();
      sendWithMoves({ type: 'mouse_up', button: e.button });
    };
    window.addEventListener('mouseup', release, true);
    return () => window.removeEventListener('mouseup', release, true);
  }, [sendWithMoves]);

  const handleWheel = (e: WheelEvent<HTMLCanvasElement>) => {
    if (e.deltaX === 0 && e.deltaY === 0) return;
    const pageH = canvasRef.current?.clientHeight || window.innerHeight || 800;
    const scale = e.deltaMode === 1 ? WHEEL_LINE_PX : e.deltaMode === 2 ? pageH : 1;
    const native = e.nativeEvent as WheelEvent['nativeEvent'] & { wheelDeltaX?: number; wheelDeltaY?: number };
    const toPx = (delta: number, wd?: number) => {
      if (delta === 0) return 0;
      const px = delta * scale;
      // Classic notched mouse wheels report exact multiples of 120 in wheelDelta, while
      // their deltaY varies by engine (~100 px in Chromium/WebView2, less in WebKitGTK):
      // counted as whole notches so each one stays one step, as before
      if (typeof wd === 'number' && wd !== 0 && wd % WHEEL_STEP_PX === 0 && Math.abs(px) >= 1) {
        return -wd;
      }
      return px;
    };
    const pxX = toPx(e.deltaX, native.wheelDeltaX);
    const pxY = toPx(e.deltaY, native.wheelDeltaY);
    // Positive wire `px_y` / `delta_y` scrolls up; DOM `deltaY > 0` scrolls down
    queueWheel(pxX, -pxY);
  };

  /** Brings files copied on the remote PC here and puts them on this clipboard. */
  const fetchCopy = async (copy: RemoteCopy, asked: boolean) => {
    if (!transferClient) return;
    setFetchingCopy(true);
    try {
      const dir = await invoke<string>('clipboard_paste_dir');
      // Fetched without being asked: no more than announced, and never past the auto-fetch limit
      const cap = asked ? undefined : Math.min(copy.total, AUTO_FETCH_BYTES);
      const t = await transferClient.download(copyLabel(copy), copy.files.map(f => f.path), localSink(dir), cap);
      if (t.status !== 'done') {
        if (asked) onToastRef.current(t.error ?? 'Copia non riuscita', 'warning');
        return;
      }
      // Names come from the host: only a plain name inside `dir`, like the files written there
      const local = copy.files
        .map(f => baseName(String(f.name ?? '')))
        .filter(name => name !== '' && name !== '.' && name !== '..')
        .map(name => joinPath(dir, name));
      if (local.length === 0) return;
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

  useEffect(() => {
    if (!transferClient) return;
    // Every 64 KiB piece is a change: the viewer redraws a few times per second,
    // at once only when a transfer starts or ends
    let latest: Transfer[] = [];
    let shown = 0;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const show = () => {
      timer = null;
      shown = latest.length;
      setActiveTransfers(latest);
    };
    const unsubscribe = transferClient.subscribe(list => {
      latest = list.filter(t => t.status === 'running');
      if (latest.length !== shown) {
        if (timer) clearTimeout(timer);
        show();
      } else if (!timer) {
        timer = setTimeout(show, 250);
      }
    });
    return () => {
      unsubscribe();
      if (timer) clearTimeout(timer);
    };
  }, [transferClient]);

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
    /** Keys sent as pressed and not yet released, by `code` (or `key` without one). */
    const pressed = new Map<string, { code: string; key: string }>();
    const idOf = (e: KeyboardEvent) => e.code || e.key;
    const release = (id: string) => {
      const k = pressed.get(id);
      if (!k) return;
      pressed.delete(id);
      sendWs({ type: 'key_up', code: k.code, key: k.key });
    };
    // The window lost the focus (Alt+Tab, the Win key opening the local menu...):
    // the releases never get here, and the remote PC would keep Win, Ctrl or Alt
    // pressed, turning every letter into a shortcut.
    const releaseAll = () => {
      for (const id of [...pressed.keys()].reverse()) release(id);
      ctrlHeldRef.current = false;
      for (const button of heldButtonsRef.current) sendWs({ type: 'mouse_up', button });
      heldButtonsRef.current.clear();
      // Hosts before 1.0.10 ignore it: the key_up messages above are enough for them
      sendWs({ type: 'release_keys' });
    };
    /** Modifiers this event says are up but were never seen released. */
    const dropStaleModifiers = (e: KeyboardEvent) => {
      for (const [id, k] of [...pressed]) {
        if (id === idOf(e)) continue;
        const down =
          k.key === 'Control' ? e.ctrlKey || e.getModifierState('AltGraph')
          : k.key === 'Shift' ? e.shiftKey
          : k.key === 'Alt' ? e.altKey
          // WebKitGTK does not report Super as `metaKey`: there only the lost focus tells
          : k.key === 'Meta' || k.key === 'OS' ? e.metaKey || !META_STATE_RELIABLE
          // AltGr: its state is not reported the same way everywhere
          : true;
        if (!down) release(id);
      }
    };

    const handleKeyDown = (e: KeyboardEvent) => {
      if (!wsRef.current || wsRef.current.readyState !== WebSocket.OPEN) return;
      // Typing on the on-screen keyboard is sent by its own handler
      if (e.target === softKeyboardRef.current) return;
      // The file manager is local: its keys stay here
      if (filesOpenRef.current) return;
      // A toolbar button that still has the focus (reached by touch, or before this fix)
      // must not be pressed again by Enter or Space meant for the remote PC
      const focused = document.activeElement;
      if (focused instanceof HTMLButtonElement && containerRef.current?.contains(focused)) {
        if (e.key === 'Enter' || e.key === ' ') e.preventDefault();
        focused.blur();
      }
      dropStaleModifiers(e);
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
      pressed.set(idOf(e), { code: e.code, key: e.key });
      sendWs({ type: 'key_down', code: e.code, key: e.key });
    };

    const handleKeyUp = (e: KeyboardEvent) => {
      if (!wsRef.current || wsRef.current.readyState !== WebSocket.OPEN) return;
      if (e.target === softKeyboardRef.current) return;
      if (e.key === 'Control') ctrlHeldRef.current = false;
      // A key pressed before the file manager opened is still released over there
      if (filesOpenRef.current && !pressed.has(idOf(e))) return;
      // Ctrl+V is sent as a whole once its files are on the remote PC
      const held = pressed.get(idOf(e));
      if (DESKTOP_APP && !held && e.key.toLowerCase() === 'v' && (e.ctrlKey || e.metaKey || pasteRef.current)) return;
      pressed.delete(idOf(e));
      // As it was pressed: the character changes if Shift was let go first
      sendWs({ type: 'key_up', code: e.code, key: held?.key ?? e.key });
      dropStaleModifiers(e);
    };

    const handleHidden = () => {
      if (document.hidden) releaseAll();
    };

    window.addEventListener('keydown', handleKeyDown);
    window.addEventListener('keyup', handleKeyUp);
    window.addEventListener('blur', releaseAll);
    document.addEventListener('visibilitychange', handleHidden);
    return () => {
      window.removeEventListener('keydown', handleKeyDown);
      window.removeEventListener('keyup', handleKeyUp);
      window.removeEventListener('blur', releaseAll);
      document.removeEventListener('visibilitychange', handleHidden);
      releaseAll();
    };
  }, [sendWs]);

  // Touch (direct touch and trackpad modes)
  /** The left button of a finger drag goes up (also if the touch was interrupted). */
  const endDrag = () => {
    const ts = touchStateRef.current;
    if (!ts.dragging) return;
    ts.dragging = false;
    if (heldButtonsRef.current.delete(0)) sendWithMoves({ type: 'mouse_up', button: 0 });
  };

  const handleTouchStart = (e: TouchEvent<HTMLCanvasElement>) => {
    const ts = touchStateRef.current;
    ts.lastTouch = performance.now();
    // Working on the remote screen: the toolbar gets out of the way
    if (hudVisible && !hudPinned) setHudVisible(false);
    if (e.touches.length === 1) {
      endDrag();
      pendingRelRef.current = { dx: 0, dy: 0 };
      ts.isTwoFinger = false;
      const t = e.touches[0];
      ts.startX = t.clientX;
      ts.startY = t.clientY;
      ts.lastX = t.clientX;
      ts.lastY = t.clientY;
      ts.startTime = performance.now();

      if (ts.longPressTimer) clearTimeout(ts.longPressTimer);
      // Held still: lifted now it is a right click, moved it drags with the left button
      ts.longPressTimer = setTimeout(() => {
        ts.longPressTimer = null;
        ts.longPressed = true;
        navigator.vibrate?.(30);
      }, LONG_PRESS_MS);
      ts.longPressed = false;
    } else if (e.touches.length === 2) {
      endDrag();
      ts.longPressed = false;
      ts.isTwoFinger = true;
      ts.twoFingerLastX = (e.touches[0].clientX + e.touches[1].clientX) / 2;
      ts.twoFingerLastY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      if (ts.longPressTimer) clearTimeout(ts.longPressTimer);
    }
  };

  const handleTouchMove = (e: TouchEvent<HTMLCanvasElement>) => {
    const ts = touchStateRef.current;
    ts.lastTouch = performance.now();

    if (e.touches.length === 1 && !ts.isTwoFinger) {
      const t = e.touches[0];
      const dx = t.clientX - ts.lastX;
      const dy = t.clientY - ts.lastY;
      const dist = Math.hypot(t.clientX - ts.startX, t.clientY - ts.startY);

      if (dist > 8 && ts.longPressTimer) {
        clearTimeout(ts.longPressTimer);
        ts.longPressTimer = null;
      }

      if (ts.longPressed && !ts.dragging) {
        if (dist <= 8) return;
        ts.dragging = true;
        if (touchMode === 'direct') {
          const p = toRemote(ts.startX, ts.startY);
          if (p) queueMove(p.x, p.y, performance.now());
        }
        heldButtonsRef.current.add(0);
        sendWithMoves({ type: 'mouse_down', button: 0 });
      }

      if (touchMode === 'trackpad') {
        queueRelativeMove(dx * 1.8, dy * 1.8);
      } else {
        const p = toRemote(t.clientX, t.clientY);
        if (p) queueMove(p.x, p.y, eventTime(e.timeStamp));
      }

      ts.lastX = t.clientX;
      ts.lastY = t.clientY;
    } else if (e.touches.length === 2) {
      const currentX = (e.touches[0].clientX + e.touches[1].clientX) / 2;
      const currentY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      const dx = currentX - ts.twoFingerLastX;
      const dy = currentY - ts.twoFingerLastY;
      ts.twoFingerLastX = currentX;
      ts.twoFingerLastY = currentY;
      // 15 px of finger made one step before: the same speed in pixels
      queueWheel(-dx * TOUCH_SCROLL_GAIN, dy * TOUCH_SCROLL_GAIN);
    }
  };

  const handleTouchEnd = (e: TouchEvent<HTMLCanvasElement>) => {
    const ts = touchStateRef.current;
    ts.lastTouch = performance.now();
    // No mousedown/mouseup/click made up by the browser: the tap is clicked here, once
    if (e.cancelable) e.preventDefault();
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

      if (ts.dragging) {
        endDrag();
      } else if (ts.longPressed || (duration < LONG_PRESS_MS && dist < 10)) {
        // Tap -> left click, held -> right click: where the finger is (direct) or where
        // the pointer is (trackpad)
        if (touchMode === 'direct') {
          const p = toRemote(ts.startX, ts.startY);
          if (p) queueMove(p.x, p.y, performance.now());
        }
        sendWithMoves({ type: 'mouse_click', button: ts.longPressed ? 2 : 0 });
      }
      ts.longPressed = false;
    }
  };

  /** The system took the touch over (a gesture of its own): nothing pending is clicked. */
  const handleTouchCancel = () => {
    const ts = touchStateRef.current;
    ts.lastTouch = performance.now();
    if (ts.longPressTimer) clearTimeout(ts.longPressTimer);
    ts.longPressTimer = null;
    endDrag();
    ts.longPressed = false;
    // A finger still down has nothing left to do
    ts.isTwoFinger = true;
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
    approval: approvalCode
      ? `In attesa che qualcuno sul PC remoto accetti la richiesta. Codice di verifica: ${approvalCode} (deve essere uguale a quello sul PC remoto)`
      : 'In attesa che qualcuno sul PC remoto accetti il collegamento…',
    waiting: filesOnly ? 'Collegamento in corso…' : 'In attesa del primo fotogramma…',
  };

  if (filesOnly) {
    return (
      <div className="viewer files-only">
        {phase === 'live' ? (
          transferClient && <FileManager
            client={transferClient}
            hasLocal={DESKTOP_APP}
            onClose={onDisconnect}
            onToast={onToast}
            onRemoteDir={setRemoteDir}
            remoteLabel={port === INTERNET_PORT ? hostLabel : host}
          />
        ) : (
          <div className="viewer-overlay">
            <div className="overlay-box">
              <LoaderCircle size={28} className="spin" />
              <h2>{phaseText[phase]}</h2>
              <span className="mono">{port === INTERNET_PORT ? hostLabel : `${host}:${port}`}</span>
              <button className="btn btn-secondary btn-sm" onClick={onDisconnect}>Annulla</button>
            </div>
          </div>
        )}
      </div>
    );
  }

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
          onPointerMove={HAS_POINTER_EVENTS ? handlePointerMove : undefined}
          onMouseMove={HAS_POINTER_EVENTS ? undefined : handleMouseMove}
          onMouseDown={handleMouseDown}
          onPointerDown={HAS_POINTER_EVENTS ? handlePointerDown : undefined}
          onWheel={handleWheel}
          onContextMenu={(e) => e.preventDefault()}
          onTouchStart={handleTouchStart}
          onTouchMove={handleTouchMove}
          onTouchEnd={handleTouchEnd}
          onTouchCancel={handleTouchCancel}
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
          <button className="hud-handle" aria-label="Mostra barra strumenti" tabIndex={-1} onMouseDown={e => e.preventDefault()} onMouseEnter={revealHud} onClick={revealHud} />
        </>
      )}

      <div
        className={`hud${hudVisible ? '' : ' hidden'}`}
        // A tap makes up a mouse entering and never one leaving: the toolbar stayed there
        // for good. After a touch it hides by itself
        onPointerEnter={e => { if (e.pointerType === 'mouse') keepHud(); }}
        onPointerLeave={e => { if (e.pointerType === 'mouse' && !hudPinned) scheduleHideHud(); }}
        onPointerDown={e => {
          if (e.pointerType === 'mouse' || hudPinned || shortcutsOpen) return;
          setHudVisible(true);
          scheduleHideHud(4000);
        }}
        // Clicking a button does not take the focus: Enter and Space typed afterwards
        // go to the remote PC instead of pressing that button again
        onMouseDown={e => e.preventDefault()}
      >
        <div className="hud-host">
          <span className={`status-dot${phase === 'live' ? ' on' : ''}`} />
          <span className="mono">{hostLabel}</span>
        </div>

        <div className="hud-stats">
          <b>{fps}</b> fps{frameSize && <> · {frameSize.w}×{frameSize.h}</>}
          {codec && (
            <span title={codec === 'video'
              ? 'Lo schermo arriva come video H.264: molta meno banda quando qualcosa si muove'
              : isInternet
                ? 'Lo schermo arriva come immagini JPEG: il PC remoto ha una versione vecchia, il codec video è spento o non ancora scaricato'
                : 'Lo schermo arriva come immagini JPEG: in rete locale la banda basta e sono un po\' più fluide'}
            > · {codec === 'video' ? 'H.264' : 'JPEG'}</span>
          )}
          {link && (
            <span title={link.direct
              ? 'Collegamento diretto tra i due computer'
              : 'Collegamento tramite relay: la banda è limitata. Un relay personale nelle impostazioni la aumenta'}
            > · {link.direct ? 'diretta' : 'relay'} {link.rtt_ms} ms</span>
          )}
          {hostInfo && <> · {hostInfo.version ? `v${hostInfo.version}` : 'versione vecchia'}</>}
        </div>

        <div className="hud-sep" />

        {monitors.length > 1 && (
          <>
            <div className="segmented" role="radiogroup" aria-label="Schermo">
              {monitors.map((m, i) => (
                <button
                  key={i}
                  role="radio"
                  aria-checked={monitorIndex === i}
                  className={`hud-btn${monitorIndex === i ? ' active' : ''}`}
                  title={`${m.name || `Schermo ${i + 1}`} · ${m.width}×${m.height}${m.primary ? ' · principale' : ''}`}
                  onClick={() => {
                    if (i === monitorIndex) return;
                    setMonitorIndex(i);
                    sendWs({ type: 'select_monitor', index: i });
                  }}
                >
                  <Monitor size={14} />
                  {i + 1}
                </button>
              ))}
            </div>
            <div className="hud-sep" />
          </>
        )}

        <div className="segmented" role="radiogroup" aria-label="Qualità">
          {(Object.keys(QUALITY) as Quality[]).map(q => (
            <button
              key={q}
              role="radio"
              aria-checked={quality === q}
              className={`hud-btn${quality === q ? ' active' : ''}`}
              title={QUALITY[q].hint}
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
          <button
            className={`hud-btn${remoteCursor ? ' active' : ''}`}
            title={remoteCursor ? 'Un solo puntatore: quello remoto compare solo quando lo muove chi è lì' : 'Mostra sempre anche il puntatore del PC remoto'}
            aria-label="Puntatore del PC remoto"
            aria-pressed={remoteCursor}
            onClick={toggleRemoteCursor}
          >
            <MousePointer size={16} />
          </button>
          <button className="hud-btn" title="Trasferimento file" aria-label="Trasferimento file" onClick={() => setFilesOpen(true)}>
            <FolderOpen size={16} />
          </button>
          <div className="hud-menu-wrap" ref={shortcutsRef}>
            <button
              className={`hud-btn${shortcutsOpen ? ' active' : ''}`}
              title="Scorciatoie (Win+D, Alt+Tab…)"
              aria-label="Scorciatoie"
              aria-haspopup="menu"
              aria-expanded={shortcutsOpen}
              onClick={() => setShortcutsOpen(o => !o)}
            >
              <Command size={16} />
            </button>
            {shortcutsOpen && (
              <div className="hud-menu" role="menu">
                {SHORTCUTS.map(s => (
                  <button key={s.keys} role="menuitem" className="hud-menu-item" onClick={() => sendShortcut(s)}>
                    <span>{s.label}</span>
                    <kbd>{s.keys}</kbd>
                  </button>
                ))}
              </div>
            )}
          </div>
          <button className="hud-btn" title="Invia Ctrl+Alt+Canc" onClick={() => sendSpecialKey('ctrl_alt_del', 'Ctrl+Alt+Canc')}>
            <ShieldAlert size={16} />
          </button>
          <button
            className={`hud-btn${inputBlocked ? ' active' : ''}`}
            title={inputBlocked ? 'Sblocca mouse e tastiera del PC remoto' : 'Blocca mouse e tastiera del PC remoto'}
            aria-label={inputBlocked ? 'Sblocca mouse e tastiera del PC remoto' : 'Blocca mouse e tastiera del PC remoto'}
            aria-pressed={inputBlocked}
            onClick={() => {
              // Older hosts ignore the request: say why nothing happens
              if (!inputBlocked && hostInfo && !hostInfo.features?.includes('block_input')) {
                onToast(hostInfo.features
                  ? 'Il blocco di mouse e tastiera per ora funziona solo con un PC remoto Windows'
                  : 'Il PC remoto ha una versione di NovaDesk troppo vecchia per bloccare mouse e tastiera: aggiornala', 'warning');
                return;
              }
              sendWs({ type: 'block_input', enabled: !inputBlocked });
              if (blockTimerRef.current) clearTimeout(blockTimerRef.current);
              blockTimerRef.current = setTimeout(() => {
                blockTimerRef.current = null;
                onToast('Il PC remoto non ha risposto alla richiesta di blocco', 'warning');
              }, 4000);
            }}
          >
            <Lock size={16} />
          </button>
          <button
            className={`hud-btn${privacyOn ? ' active' : ''}`}
            title={privacyOn ? 'Mostra di nuovo lo schermo del PC remoto' : 'Oscura lo schermo del PC remoto (tu continui a vederlo)'}
            aria-label={privacyOn ? 'Mostra lo schermo del PC remoto' : 'Oscura lo schermo del PC remoto'}
            aria-pressed={privacyOn}
            onClick={() => {
              if (!privacyOn && hostInfo && !hostInfo.features?.includes('privacy')) {
                onToast(hostInfo.features
                  ? "L'oscuramento dello schermo per ora funziona solo con un PC remoto Windows"
                  : 'Il PC remoto ha una versione di NovaDesk troppo vecchia per oscurare lo schermo: aggiornala', 'warning');
                return;
              }
              sendWs({ type: 'privacy', enabled: !privacyOn });
            }}
          >
            <EyeOff size={16} />
          </button>
          {/* The Android app is always full screen here (setViewerMode) */}
          {!ANDROID_APP && (
            <button className="hud-btn" title={isFullscreen ? 'Esci da schermo intero' : 'Schermo intero'} onClick={toggleFullscreen}>
              {isFullscreen ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
            </button>
          )}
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

      {!filesOpen && activeTransfers.length > 0 && (
        <div className="viewer-transfers" role="status">
          {activeTransfers.map(t => {
            const pct = t.total > 0 ? Math.min(100, Math.floor((t.done / t.total) * 100)) : 0;
            return (
              <div key={t.id} className="viewer-transfer">
                <span className="viewer-transfer-name" title={t.label}>
                  {t.direction === 'up' ? 'Invio' : 'Ricezione'} di {t.label}
                </span>
                <span className="viewer-transfer-pct">{pct}%</span>
                <button className="icon-btn" title="Annulla" aria-label="Annulla" onClick={() => transferClient?.cancel(t.id)}><X size={14} /></button>
                <div className="fm-progress"><div style={{ width: `${pct}%` }} /></div>
                <span className="viewer-transfer-size">{formatSize(t.done)} di {formatSize(t.total)}</span>
              </div>
            );
          })}
        </div>
      )}

      {protectedDesktop && phase === 'live' && (
        <div className="copy-banner desk-banner" role="status">
          <ShieldAlert size={16} />
          <span>
            Sul PC remoto c'è una richiesta di amministratore o la schermata di blocco: Windows non permette
            a NovaDesk di vederla né di controllarla. Deve rispondere qualcuno davanti al PC.
          </span>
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
            <span className="mono">{port === INTERNET_PORT ? hostLabel : `${host}:${port}`}</span>
            <button className="btn btn-secondary btn-sm" onClick={onDisconnect}>Annulla</button>
          </div>
        </div>
      )}
    </div>
  );
};
