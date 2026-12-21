"""Where this skill's scripts keep their data when Ghost runs them.

sources.py comes from Hermes Agent and asks ``get_hermes_home()`` for its data
folder. Under Ghost that is Ghost's own data folder: ``%GHOST_DIR%`` when it is
set, otherwise ``%APPDATA%\\Ghost`` (where Ghost keeps settings.json).
"""

from __future__ import annotations

import os
from pathlib import Path


def get_hermes_home() -> Path:
    """Ghost's data folder; the citation ledger goes in its cache\\citations."""
    named = os.environ.get("GHOST_DIR", "").strip()
    if named:
        return Path(named)
    appdata = os.environ.get("APPDATA", "").strip()
    if appdata:
        return Path(appdata) / "Ghost"
    return Path.home() / "AppData" / "Roaming" / "Ghost"
