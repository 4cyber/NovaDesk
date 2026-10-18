"""
NovaDesk Windows Input Controller using ctypes and SendInput API.
Provides high-performance, low-latency mouse and keyboard injection.
"""
import ctypes
from ctypes import wintypes
import time

# DPI Awareness
try:
    ctypes.windll.shcore.SetProcessDpiAwareness(2)
except Exception:
    try:
        ctypes.windll.user32.SetProcessDPIAware()
    except Exception:
        pass

user32 = ctypes.windll.user32

INPUT_MOUSE = 0
INPUT_KEYBOARD = 1
INPUT_HARDWARE = 2

MOUSEEVENTF_MOVE = 0x0001
MOUSEEVENTF_LEFTDOWN = 0x0002
MOUSEEVENTF_LEFTUP = 0x0004
MOUSEEVENTF_RIGHTDOWN = 0x0008
MOUSEEVENTF_RIGHTUP = 0x0010
MOUSEEVENTF_MIDDLEDOWN = 0x0020
MOUSEEVENTF_MIDDLEUP = 0x0040
MOUSEEVENTF_WHEEL = 0x0800
MOUSEEVENTF_ABSOLUTE = 0x8000

KEYEVENTF_EXTENDEDKEY = 0x0001
KEYEVENTF_KEYUP = 0x0002
KEYEVENTF_UNICODE = 0x0004
KEYEVENTF_SCANCODE = 0x0008

class MOUSEINPUT(ctypes.Structure):
    _fields_ = [
        ("dx", wintypes.LONG),
        ("dy", wintypes.LONG),
        ("mouseData", wintypes.DWORD),
        ("dwFlags", wintypes.DWORD),
        ("time", wintypes.DWORD),
        ("dwExtraInfo", ctypes.POINTER(wintypes.ULONG)),
    ]

class KEYBDINPUT(ctypes.Structure):
    _fields_ = [
        ("wVk", wintypes.WORD),
        ("wScan", wintypes.WORD),
        ("dwFlags", wintypes.DWORD),
        ("time", wintypes.DWORD),
        ("dwExtraInfo", ctypes.POINTER(wintypes.ULONG)),
    ]

class HARDWAREINPUT(ctypes.Structure):
    _fields_ = [
        ("uMsg", wintypes.DWORD),
        ("wParamL", wintypes.WORD),
        ("wParamH", wintypes.WORD),
    ]

class _INPUTunion(ctypes.Union):
    _fields_ = [
        ("mi", MOUSEINPUT),
        ("ki", KEYBDINPUT),
        ("hi", HARDWAREINPUT),
    ]

class INPUT(ctypes.Structure):
    _fields_ = [
        ("type", wintypes.DWORD),
        ("u", _INPUTunion),
    ]

VK_MAP = {
    'Backspace': 0x08,
    'Tab': 0x09,
    'Enter': 0x0D,
    'ShiftLeft': 0xA0,
    'ShiftRight': 0xA1,
    'ControlLeft': 0xA2,
    'ControlRight': 0xA3,
    'AltLeft': 0x12,
    'AltRight': 0x12,
    'Pause': 0x13,
    'CapsLock': 0x14,
    'Escape': 0x1B,
    'Space': 0x20,
    'PageUp': 0x21,
    'PageDown': 0x22,
    'End': 0x23,
    'Home': 0x24,
    'ArrowLeft': 0x25,
    'ArrowUp': 0x26,
    'ArrowRight': 0x27,
    'ArrowDown': 0x28,
    'PrintScreen': 0x2C,
    'Insert': 0x2D,
    'Delete': 0x2E,
    'MetaLeft': 0x5B,
    'MetaRight': 0x5C,
    'ContextMenu': 0x5D,
    'F1': 0x70, 'F2': 0x71, 'F3': 0x72, 'F4': 0x73, 'F5': 0x74, 'F6': 0x75,
    'F7': 0x76, 'F8': 0x77, 'F9': 0x78, 'F10': 0x79, 'F11': 0x7A, 'F12': 0x7B,
}

def move_mouse(x: int, y: int):
    user32.SetCursorPos(int(x), int(y))

def move_mouse_relative(dx: int, dy: int):
    pt = wintypes.POINT()
    user32.GetCursorPos(ctypes.byref(pt))
    user32.SetCursorPos(pt.x + int(dx), pt.y + int(dy))

def mouse_event_action(flags: int, data: int = 0):
    inp = INPUT()
    inp.type = INPUT_MOUSE
    inp.u.mi.dx = 0
    inp.u.mi.dy = 0
    inp.u.mi.mouseData = data
    inp.u.mi.dwFlags = flags
    inp.u.mi.time = 0
    inp.u.mi.dwExtraInfo = None
    user32.SendInput(1, ctypes.byref(inp), ctypes.sizeof(INPUT))

def mouse_down(button: int):
    if button == 0:
        mouse_event_action(MOUSEEVENTF_LEFTDOWN)
    elif button == 1:
        mouse_event_action(MOUSEEVENTF_MIDDLEDOWN)
    elif button == 2:
        mouse_event_action(MOUSEEVENTF_RIGHTDOWN)

def mouse_up(button: int):
    if button == 0:
        mouse_event_action(MOUSEEVENTF_LEFTUP)
    elif button == 1:
        mouse_event_action(MOUSEEVENTF_MIDDLEUP)
    elif button == 2:
        mouse_event_action(MOUSEEVENTF_RIGHTUP)

def mouse_click(button: int):
    mouse_down(button)
    time.sleep(0.015)
    mouse_up(button)

def mouse_double_click(button: int = 0):
    mouse_click(button)
    time.sleep(0.05)
    mouse_click(button)

def mouse_wheel(delta_y: int):
    amount = 120 if delta_y > 0 else -120
    mouse_event_action(MOUSEEVENTF_WHEEL, amount)

def key_action(code: str, key: str, is_down: bool):
    vk = None
    if code in VK_MAP:
        vk = VK_MAP[code]
    elif len(key) == 1:
        char_code = ord(key.upper())
        if (65 <= char_code <= 90) or (48 <= char_code <= 57):
            vk = char_code

    if vk is not None:
        flags = 0 if is_down else KEYEVENTF_KEYUP
        inp = INPUT()
        inp.type = INPUT_KEYBOARD
        inp.u.ki.wVk = vk
        inp.u.ki.wScan = user32.MapVirtualKeyW(vk, 0)
        inp.u.ki.dwFlags = flags
        inp.u.ki.time = 0
        inp.u.ki.dwExtraInfo = None
        user32.SendInput(1, ctypes.byref(inp), ctypes.sizeof(INPUT))
    elif len(key) == 1:
        flags = KEYEVENTF_UNICODE
        if not is_down:
            flags |= KEYEVENTF_KEYUP
        inp = INPUT()
        inp.type = INPUT_KEYBOARD
        inp.u.ki.wVk = 0
        inp.u.ki.wScan = ord(key)
        inp.u.ki.dwFlags = flags
        inp.u.ki.time = 0
        inp.u.ki.dwExtraInfo = None
        user32.SendInput(1, ctypes.byref(inp), ctypes.sizeof(INPUT))

def get_screen_resolution():
    width = user32.GetSystemMetrics(0)
    height = user32.GetSystemMetrics(1)
    return width, height
