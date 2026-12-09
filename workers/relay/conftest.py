"""Makes `mutescroll_relay.py` importable from the tests. `mutescroll_media` comes from the pip install."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
