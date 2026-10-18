"""
NovaDesk Ultra-Fast Screen Capture Engine for Windows.
Optimized with GDI StretchBlt and direct DPI-aware capture.
"""
import ctypes
from ctypes import wintypes
import io
from PIL import Image

# Enable per-monitor DPI awareness globally
try:
    ctypes.windll.shcore.SetProcessDpiAwareness(2)
except Exception:
    try:
        ctypes.windll.user32.SetProcessDPIAware()
    except Exception:
        pass

user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32

SRCCOPY = 0x00CC0020
DESKTOP_ACCESS = 0x01FF
COLORONCOLOR = 3

class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [
        ('biSize', wintypes.DWORD),
        ('biWidth', wintypes.LONG),
        ('biHeight', wintypes.LONG),
        ('biPlanes', wintypes.WORD),
        ('biBitCount', wintypes.WORD),
        ('biCompression', wintypes.DWORD),
        ('biSizeImage', wintypes.DWORD),
        ('biXPelsPerMeter', wintypes.LONG),
        ('biYPelsPerMeter', wintypes.LONG),
        ('biClrUsed', wintypes.DWORD),
        ('biClrImportant', wintypes.DWORD),
    ]

class ScreenCapture:
    def __init__(self):
        self.ensure_desktop()
        self.raw_width = user32.GetSystemMetrics(0)
        self.raw_height = user32.GetSystemMetrics(1)
        self.last_scale = 1.0
        self.width = self.raw_width
        self.height = self.raw_height
        self._init_buffers(self.raw_width, self.raw_height)

    def _init_buffers(self, w: int, h: int):
        self.width = w
        self.height = h
        self.bih = BITMAPINFOHEADER()
        self.bih.biSize = ctypes.sizeof(BITMAPINFOHEADER)
        self.bih.biWidth = w
        self.bih.biHeight = -h  # Top-down bitmap
        self.bih.biPlanes = 1
        self.bih.biBitCount = 32
        self.bih.biCompression = 0
        self.buffer = ctypes.create_string_buffer(w * h * 4)

    def ensure_desktop(self):
        try:
            hdesk = user32.OpenInputDesktop(0, False, DESKTOP_ACCESS)
            if hdesk:
                user32.SetThreadDesktop(hdesk)
                user32.CloseDesktop(hdesk)
        except Exception:
            pass

    def capture_frame(self, scale: float = 1.0, quality: int = 70) -> bytes:
        self.ensure_desktop()
        src_w = self.raw_width
        src_h = self.raw_height

        dst_w = max(320, int(src_w * scale))
        dst_h = max(240, int(src_h * scale))

        if dst_w != self.width or dst_h != self.height:
            self._init_buffers(dst_w, dst_h)

        hdc_screen = user32.GetDC(0)
        if not hdc_screen:
            return b""

        hdc_mem = gdi32.CreateCompatibleDC(hdc_screen)
        hbmp = gdi32.CreateCompatibleBitmap(hdc_screen, dst_w, dst_h)
        old_bmp = gdi32.SelectObject(hdc_mem, hbmp)

        if scale < 0.99:
            gdi32.SetStretchBltMode(hdc_mem, COLORONCOLOR)
            gdi32.StretchBlt(hdc_mem, 0, 0, dst_w, dst_h, hdc_screen, 0, 0, src_w, src_h, SRCCOPY)
        else:
            gdi32.BitBlt(hdc_mem, 0, 0, dst_w, dst_h, hdc_screen, 0, 0, SRCCOPY)

        gdi32.GetDIBits(hdc_mem, hbmp, 0, dst_h, self.buffer, ctypes.byref(self.bih), 0)

        gdi32.SelectObject(hdc_mem, old_bmp)
        gdi32.DeleteObject(hbmp)
        gdi32.DeleteDC(hdc_mem)
        user32.ReleaseDC(0, hdc_screen)

        img = Image.frombuffer('RGBA', (dst_w, dst_h), self.buffer, 'raw', 'BGRA', 0, 1)
        rgb_img = img.convert('RGB')

        output = io.BytesIO()
        rgb_img.save(output, format='JPEG', quality=quality, optimize=False)
        return output.getvalue()
