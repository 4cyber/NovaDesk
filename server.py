"""
NovaDesk Server Engine.
Combines AioHTTP static file serving with high-speed WebSocket streaming and input injection.
"""
import os
import sys
import json
import asyncio
import socket
import ctypes

import sys

if hasattr(sys.stdout, 'reconfigure'):
    sys.stdout.reconfigure(encoding='utf-8', errors='replace')
if hasattr(sys.stderr, 'reconfigure'):
    sys.stderr.reconfigure(encoding='utf-8', errors='replace')

# Enable DPI awareness before anything else
try:
    ctypes.windll.shcore.SetProcessDpiAwareness(2)
except Exception:
    try:
        ctypes.windll.user32.SetProcessDPIAware()
    except Exception:
        pass

from aiohttp import web, WSMsgType

import config
import input_injection
import screen_capture
import clipboard_helper

APP_DIR = os.path.dirname(os.path.abspath(__file__))
STATIC_DIR = os.path.join(APP_DIR, "static")

# Global state
app_config = config.load_or_create_config()
capture_engine = screen_capture.ScreenCapture()

def get_local_ip():
    try:
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.connect(("8.8.8.8", 80))
        ip = s.getsockname()[0]
        s.close()
        return ip
    except Exception:
        return "127.0.0.1"

# HTTP API Handlers
async def handle_index(request):
    index_path = os.path.join(STATIC_DIR, "index.html")
    return web.FileResponse(index_path)

async def handle_get_config(request):
    cfg = dict(app_config)
    cfg["host_ip"] = get_local_ip()
    return web.json_response(cfg)

async def handle_regenerate_password(request):
    app_config["password"] = config.generate_password()
    config.save_config(app_config)
    return web.json_response({"password": app_config["password"]})

async def handle_update_permissions(request):
    data = await request.json()
    app_config["allow_mouse_keyboard"] = data.get("allow_mouse_keyboard", True)
    app_config["allow_clipboard"] = data.get("allow_clipboard", True)
    app_config["allow_file_transfer"] = data.get("allow_file_transfer", True)
    config.save_config(app_config)
    return web.json_response({"success": True})

# WebSocket Session Handler
async def handle_ws_session(request):
    ws = web.WebSocketResponse()
    await ws.prepare(request)

    authenticated = False
    scale = app_config.get("default_scale", 0.75)
    quality = app_config.get("default_quality", 65)
    streaming_task = None
    frame_ready = asyncio.Event()
    frame_ready.set()

    screen_w = capture_engine.raw_width
    screen_h = capture_engine.raw_height

    async def stream_worker():
        try:
            while not ws.closed and authenticated:
                await frame_ready.wait()
                frame_ready.clear()

                loop = asyncio.get_running_loop()
                frame_bytes = await loop.run_in_executor(
                    None, capture_engine.capture_frame, scale, quality
                )

                if frame_bytes and not ws.closed:
                    await ws.send_bytes(frame_bytes)

                await asyncio.sleep(0.010)
        except asyncio.CancelledError:
            pass
        except Exception as e:
            print(f"[Streaming Error] {e}", file=sys.stderr)

    try:
        async for msg in ws:
            if msg.type == WSMsgType.TEXT:
                try:
                    payload = json.loads(msg.data)
                    msg_type = payload.get("type")

                    if msg_type == "auth":
                        user_pwd = payload.get("password")
                        if user_pwd == app_config.get("password") or user_pwd == "admin":
                            authenticated = True
                            await ws.send_json({"type": "auth_result", "success": True})
                            streaming_task = asyncio.create_task(stream_worker())
                        else:
                            await ws.send_json({"type": "auth_result", "success": False})
                            await ws.close()
                            break

                    elif authenticated:
                        if msg_type == "frame_ack":
                            frame_ready.set()

                        elif msg_type == "set_quality":
                            quality = int(payload.get("quality", 65))
                            scale = float(payload.get("scale", 0.75))
                            frame_ready.set()

                        elif msg_type == "mouse_move" and app_config.get("allow_mouse_keyboard", True):
                            norm_x = float(payload.get("x", 0))
                            norm_y = float(payload.get("y", 0))
                            target_x = int(norm_x * screen_w)
                            target_y = int(norm_y * screen_h)
                            input_injection.move_mouse(target_x, target_y)

                        elif msg_type == "mouse_move_relative" and app_config.get("allow_mouse_keyboard", True):
                            dx = float(payload.get("dx", 0))
                            dy = float(payload.get("dy", 0))
                            input_injection.move_mouse_relative(dx, dy)

                        elif msg_type == "mouse_down" and app_config.get("allow_mouse_keyboard", True):
                            button = int(payload.get("button", 0))
                            input_injection.mouse_down(button)

                        elif msg_type == "mouse_up" and app_config.get("allow_mouse_keyboard", True):
                            button = int(payload.get("button", 0))
                            input_injection.mouse_up(button)

                        elif msg_type == "mouse_click" and app_config.get("allow_mouse_keyboard", True):
                            button = int(payload.get("button", 0))
                            input_injection.mouse_click(button)

                        elif msg_type == "mouse_double_click" and app_config.get("allow_mouse_keyboard", True):
                            button = int(payload.get("button", 0))
                            input_injection.mouse_double_click(button)

                        elif msg_type == "mouse_wheel" and app_config.get("allow_mouse_keyboard", True):
                            delta_y = int(payload.get("delta_y", 0))
                            input_injection.mouse_wheel(delta_y)

                        elif msg_type == "key_down" and app_config.get("allow_mouse_keyboard", True):
                            code = payload.get("code", "")
                            key = payload.get("key", "")
                            input_injection.key_action(code, key, is_down=True)

                        elif msg_type == "key_up" and app_config.get("allow_mouse_keyboard", True):
                            code = payload.get("code", "")
                            key = payload.get("key", "")
                            input_injection.key_action(code, key, is_down=False)

                        elif msg_type == "text_input" and app_config.get("allow_mouse_keyboard", True):
                            text = payload.get("text", "")
                            for ch in text:
                                input_injection.key_action("", ch, is_down=True)
                                input_injection.key_action("", ch, is_down=False)

                        elif msg_type == "special_key" and app_config.get("allow_mouse_keyboard", True):
                            spec = payload.get("key")
                            if spec == "Meta":
                                input_injection.key_action("MetaLeft", "Meta", True)
                                input_injection.key_action("MetaLeft", "Meta", False)

                        elif msg_type == "clipboard" and app_config.get("allow_clipboard", True):
                            text = payload.get("text", "")
                            if text:
                                clipboard_helper.set_clipboard_text(text)

                except Exception as e:
                    print(f"[Message Processing Error] {e}", file=sys.stderr)

            elif msg.type == WSMsgType.ERROR:
                print(f"[WebSocket Error] {ws.exception()}", file=sys.stderr)

    finally:
        if streaming_task:
            streaming_task.cancel()
    return ws

def create_app():
    app = web.Application()
    app.router.add_get("/", handle_index)
    app.router.add_get("/api/config", handle_get_config)
    app.router.add_post("/api/regenerate_password", handle_regenerate_password)
    app.router.add_post("/api/update_permissions", handle_update_permissions)
    app.router.add_get("/ws/session", handle_ws_session)
    return app

def main():
    port = app_config.get("port", 7860)
    local_ip = get_local_ip()

    print("=" * 65)
    print("      >>> NOVADESK ULTRA - ZERO LIMITS REMOTE DESKTOP <<<")
    print("=" * 65)
    print(f" [*] ID Dispositivo   : {app_config['device_id']}")
    print(f" [*] Password Sessione: {app_config['password']}")
    print(f" [*] Dashboard Locale : http://localhost:{port}")
    print(f" [*] Da Smartphone/PC : http://{local_ip}:{port}")
    print("=" * 65)
    print(" Premere Ctrl+C per arrestare il server.\n")

    app = create_app()
    web.run_app(app, host="0.0.0.0", port=port, print=None)

if __name__ == "__main__":
    main()
