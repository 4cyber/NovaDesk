"""
Clipboard helper for Windows using ctypes.
"""
import ctypes
from ctypes import wintypes

user32 = ctypes.windll.user32
kernel32 = ctypes.windll.kernel32

CF_UNICODETEXT = 13
GMEM_MOVEABLE = 0x0002

def get_clipboard_text() -> str:
    if not user32.OpenClipboard(0):
        return ""
    try:
        handle = user32.GetClipboardData(CF_UNICODETEXT)
        if not handle:
            return ""
        kernel32.GlobalLock.restype = ctypes.c_wchar_p
        text_ptr = kernel32.GlobalLock(handle)
        text = text_ptr if text_ptr else ""
        kernel32.GlobalUnlock(handle)
        return text
    finally:
        user32.CloseClipboard()

def set_clipboard_text(text: str) -> bool:
    if not user32.OpenClipboard(0):
        return False
    try:
        user32.EmptyClipboard()
        encoded = (text + '\0').encode('utf-16le')
        handle = kernel32.GlobalAlloc(GMEM_MOVEABLE, len(encoded))
        if not handle:
            return False
        locked_ptr = kernel32.GlobalLock(handle)
        ctypes.memmove(locked_ptr, encoded, len(encoded))
        kernel32.GlobalUnlock(handle)
        user32.SetClipboardData(CF_UNICODETEXT, handle)
        return True
    finally:
        user32.CloseClipboard()
