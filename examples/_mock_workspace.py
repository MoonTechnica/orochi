"""Run Orochi examples with only a local Python ACP fixture."""

import os
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests/fixtures/mock_acp.py"


def environment(root):
    # Do not inherit account credentials, machine configuration or fixture switches.
    return {
        "HOME": str(root),
        "PATH": os.environ["PATH"],
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_DATA_HOME": str(root / "data"),
    }


CONFIG = """
[discovery]
auto_add = false
auto_install = false
detect = false
[classifier]
enabled = false
[research]
enabled = false
[decision]
backend = "off"
keychain = false
[quota]
refresh_before_run = false
[mcp]
keychain = false
sign_in = false
[browser]
enabled = false
[simulator]
enabled = false
[android]
enabled = false
[extensions]
machine = false
[evaluator]
auto = false
[notify]
mac = false
keychain = false
"""
