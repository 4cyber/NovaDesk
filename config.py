"""
NovaDesk Configuration and Device ID Generator.
"""
import os
import json
import secrets
import random

CONFIG_PATH = os.path.join(os.path.dirname(__file__), "novadesk_config.json")

def generate_device_id() -> str:
    """Generate a 9-digit format ID like 482 910 374"""
    p1 = random.randint(100, 999)
    p2 = random.randint(100, 999)
    p3 = random.randint(100, 999)
    return f"{p1} {p2} {p3}"

def generate_password() -> str:
    """Generate a clean 6-character alphanumeric password"""
    chars = "abcdefghjkmnpqrstuvwxyz23456789"
    return "".join(secrets.choice(chars) for _ in range(6))

def load_or_create_config() -> dict:
    if os.path.exists(CONFIG_PATH):
        try:
            with open(CONFIG_PATH, "r", encoding="utf-8") as f:
                return json.load(f)
        except Exception:
            pass

    config = {
        "device_id": generate_device_id(),
        "password": generate_password(),
        "port": 7860,
        "allow_mouse_keyboard": True,
        "allow_clipboard": True,
        "allow_file_transfer": True,
        "default_quality": 75,
        "default_scale": 1.0,
        "recent_sessions": []
    }
    save_config(config)
    return config

def save_config(config: dict):
    with open(CONFIG_PATH, "w", encoding="utf-8") as f:
        json.dump(config, f, indent=4)
