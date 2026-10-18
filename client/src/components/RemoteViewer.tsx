import { useEffect, useRef, useState, useCallback } from 'react';
import type { FC, MouseEvent, WheelEvent, TouchEvent } from 'react';
import { 
  Maximize2, Minimize2, X, Sliders, 
  MousePointer, Touchpad, ShieldAlert, Command
} from 'lucide-react';
import { TouchMode, StreamStats } from '../types';

interface RemoteViewerProps {
  host: string;
  port: number;
  password?: string;
  onDisconnect: () => void;
  onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void;
}

export const RemoteViewer: FC<RemoteViewerProps> = ({
  host,
  port,
  password = '',
  onDisconnect,
  onToast
}) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const wsRef = useRef<WebSocket | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);

  const [isFullscreen, setIsFullscreen] = useState(false);
  const [touchMode, setTouchMode] = useState<TouchMode>('trackpad');
  const [stats, setStats] = useState<StreamStats>({
    fps: 0,
    latencyMs: 0,
    bytesReceived: 0,
    width: 1920,
    height: 1080
  });

  const [qualityProfile, setQualityProfile] = useState<'high' | 'balanced' | 'fast'>('balanced');

  // Stats calculation refs
  const frameCountRef = useRef(0);
  const lastFpsUpdateRef = useRef(performance.now());
  const touchStateRef = useRef<{
    lastX: number;
    lastY: number;
    startX: number;
    startY: number;
    startTime: number;
    longPressTimer: any;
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

  // Send JSON message over WebSocket
  const sendWs = useCallback((msg: object) => {
    if (wsRef.current && wsRef.current.readyState === WebSocket.OPEN) {
      wsRef.current.send(JSON.stringify(msg));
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

  // Update quality profile
  const changeQuality = (profile: 'high' | 'balanced' | 'fast') => {
    setQualityProfile(profile);
    let scale = 0.75;
    let quality = 65;

    if (profile === 'high') {
      scale = 1.0;
      quality = 85;
    } else if (profile === 'fast') {
      scale = 0.5;
      quality = 45;
    }

    sendWs({ type: 'set_quality', scale, quality });
    onToast(`Qualità impostata: ${profile.toUpperCase()}`, 'info');
  };

  // Special key injection
  const sendSpecialKey = (key: string) => {
    sendWs({ type: 'special_key', key });
    onToast(`Inviato: ${key.toUpperCase()}`, 'info');
  };

  // Toggle fullscreen
  const toggleFullscreen = () => {
    if (!document.fullscreenElement) {
      containerRef.current?.requestFullscreen().catch(() => {});
      setIsFullscreen(true);
    } else {
      document.exitFullscreen().catch(() => {});
      setIsFullscreen(false);
    }
  };

  // WebSocket lifecycle
  useEffect(() => {
    const wsUrl = `ws://${host}:${port}/ws`;
    onToast(`Connessione a ${host}:${port}...`, 'info');

    const ws = new WebSocket(wsUrl);
    ws.binaryType = 'arraybuffer';
    wsRef.current = ws;

    // Decode one frame at a time; if more arrive meanwhile, only the newest is drawn.
    let decoding = false;
    let pendingFrame: ArrayBuffer | null = null;
    const ack = () => {
      if (ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({ type: 'ack' }));
      }
    };
    const renderFrame = async (data: ArrayBuffer) => {
      decoding = true;
      try {
        const bitmap = await createImageBitmap(new Blob([data], { type: 'image/jpeg' }));
        const canvas = canvasRef.current;
        const ctx = canvas?.getContext('2d');
        if (canvas && ctx) {
          ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
        }
        bitmap.close();
      } catch (err) {
        console.error("Frame decode error:", err);
      }
      ack();
      decoding = false;
      if (pendingFrame) {
        const next = pendingFrame;
        pendingFrame = null;
        renderFrame(next);
      }
    };

    ws.onopen = () => {
      onToast(`Autenticazione in corso...`, 'info');
      ws.send(JSON.stringify({ type: 'auth', password }));
    };

    ws.onmessage = (event) => {
      if (typeof event.data === 'string') {
        try {
          const msg = JSON.parse(event.data);
          if (msg.type === 'auth_result') {
            if (msg.success) {
              onToast('Connesso e Autenticato!', 'success');
              if (msg.width && msg.height) {
                setStats(s => ({ ...s, width: msg.width, height: msg.height }));
                if (canvasRef.current) {
                  canvasRef.current.width = msg.width;
                  canvasRef.current.height = msg.height;
                }
              }
            } else {
              onToast(`Errore autenticazione: ${msg.message || 'Password errata'}`, 'warning');
            }
          } else if (msg.type === 'screen_info') {
            if (canvasRef.current) {
              canvasRef.current.width = msg.width;
              canvasRef.current.height = msg.height;
            }
            setStats(s => ({ ...s, width: msg.width, height: msg.height }));
          }
        } catch {
          // Non-JSON message
        }
        return;
      }

      // Binary frame (JPEG / image data)
      if (event.data instanceof ArrayBuffer) {
        frameCountRef.current++;
        const now = performance.now();
        if (now - lastFpsUpdateRef.current >= 1000) {
          const currentFps = Math.round((frameCountRef.current * 1000) / (now - lastFpsUpdateRef.current));
          setStats(s => ({ ...s, fps: currentFps }));
          frameCountRef.current = 0;
          lastFpsUpdateRef.current = now;
        }

        if (decoding) {
          // Superseded frame: acknowledge it so the host keeps streaming
          if (pendingFrame) ack();
          pendingFrame = event.data;
        } else {
          renderFrame(event.data);
        }
      }
    };

    ws.onerror = (e) => {
      console.error("WebSocket error:", e);
      onToast(`Impossibile connettersi a ${host}:${port}. Verifica IP e che NovaDesk sia attivo.`, 'warning');
    };

    ws.onclose = () => {
      onToast("Sessione remota terminata", 'info');
      onDisconnect();
    };

    return () => {
      if (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING) {
        ws.close();
      }
    };
  }, [host, port, password, onToast, onDisconnect]);

  // Fullscreen change listener
  useEffect(() => {
    const handleFsChange = () => {
      setIsFullscreen(!!document.fullscreenElement);
    };
    document.addEventListener('fullscreenchange', handleFsChange);
    return () => document.removeEventListener('fullscreenchange', handleFsChange);
  }, []);

  // Mouse event handlers
  const handleMouseMove = (e: MouseEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const x = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
    const y = Math.max(0, Math.min(1, (e.clientY - rect.top) / rect.height));
    queueMove(x, y);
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
    e.preventDefault();
    const deltaY = e.deltaY > 0 ? -1 : 1;
    sendWs({ type: 'mouse_wheel', delta_y: deltaY });
  };

  // Keyboard events
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (!wsRef.current || wsRef.current.readyState !== WebSocket.OPEN) return;
      // Prevent browser default actions when in active remote control
      if (['Tab', 'Alt', 'Meta', 'F5', 'F11'].includes(e.key)) {
        e.preventDefault();
      }
      sendWs({ type: 'key_down', code: e.code, key: e.key });
    };

    const handleKeyUp = (e: KeyboardEvent) => {
      if (!wsRef.current || wsRef.current.readyState !== WebSocket.OPEN) return;
      sendWs({ type: 'key_up', code: e.code, key: e.key });
    };

    window.addEventListener('keydown', handleKeyDown);
    window.addEventListener('keyup', handleKeyUp);
    return () => {
      window.removeEventListener('keydown', handleKeyDown);
      window.removeEventListener('keyup', handleKeyUp);
    };
  }, [sendWs]);

  // Touch event handlers (Direct Touch & Trackpad mode)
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
        onToast("Click Destro", 'info');
      }, 500);
    } else if (e.touches.length === 2) {
      ts.isTwoFinger = true;
      ts.twoFingerStartY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      if (ts.longPressTimer) clearTimeout(ts.longPressTimer);
    }
  };

  const handleTouchMove = (e: TouchEvent<HTMLCanvasElement>) => {
    const ts = touchStateRef.current;
    const canvas = canvasRef.current;
    if (!canvas) return;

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
        const rect = canvas.getBoundingClientRect();
        const x = Math.max(0, Math.min(1, (t.clientX - rect.left) / rect.width));
        const y = Math.max(0, Math.min(1, (t.clientY - rect.top) / rect.height));
        queueMove(x, y);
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

      if (duration < 350 && dist < 10) {
        // Tap -> Left Click
        if (touchMode === 'direct') {
          const canvas = canvasRef.current;
          if (canvas) {
            const rect = canvas.getBoundingClientRect();
            const x = Math.max(0, Math.min(1, (ts.startX - rect.left) / rect.width));
            const y = Math.max(0, Math.min(1, (ts.startY - rect.top) / rect.height));
            queueMove(x, y);
          }
        }
        sendWithMoves({ type: 'mouse_click', button: 0 });
      }
    }
  };

  return (
    <div className="viewer-fullscreen-container" ref={containerRef}>
      {/* Floating HUD Toolbar */}
      <div className="viewer-hud">
        <div className="hud-title">
          <span>{host}</span>
        </div>

        <div className="hud-stats">
          {stats.fps} FPS
        </div>

        <div className="hud-divider" />

        {/* Touch mode toggle */}
        <button 
          className="hud-btn"
          onClick={() => {
            const next = touchMode === 'trackpad' ? 'direct' : 'trackpad';
            setTouchMode(next);
            onToast(next === 'trackpad' ? "Modalità Trackpad" : "Modalità Touch Diretto", 'info');
          }}
          title="Modalità Touch / Trackpad"
        >
          {touchMode === 'trackpad' ? <Touchpad size={16} /> : <MousePointer size={16} />}
          <span>{touchMode === 'trackpad' ? 'Trackpad' : 'Diretto'}</span>
        </button>

        {/* Special keys quick menu */}
        <button 
          className="hud-btn"
          onClick={() => sendSpecialKey('windows')}
          title="Tasto Windows / Super"
        >
          <Command size={15} />
          <span>Win</span>
        </button>

        <button 
          className="hud-btn"
          onClick={() => sendSpecialKey('ctrl_alt_del')}
          title="Invia Ctrl+Alt+Canc"
        >
          <ShieldAlert size={15} />
          <span>Ctrl+Alt+Canc</span>
        </button>

        {/* Quality profile */}
        <button 
          className="hud-btn"
          onClick={() => {
            const nextProfile = qualityProfile === 'high' ? 'balanced' : qualityProfile === 'balanced' ? 'fast' : 'high';
            changeQuality(nextProfile);
          }}
          title="Qualità streaming"
        >
          <Sliders size={15} />
          <span>{qualityProfile.toUpperCase()}</span>
        </button>

        <div className="hud-divider" />

        {/* Fullscreen */}
        <button className="hud-btn" onClick={toggleFullscreen}>
          {isFullscreen ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
        </button>

        {/* Disconnect */}
        <button className="hud-btn danger" onClick={onDisconnect}>
          <X size={16} />
          <span>Disconnetti</span>
        </button>
      </div>

      {/* Main Viewport */}
      <div className="canvas-viewport">
        <canvas
          ref={canvasRef}
          className="remote-canvas"
          width={stats.width}
          height={stats.height}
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
    </div>
  );
};
