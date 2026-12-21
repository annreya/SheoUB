"""Telethon/HerokuTL compatibility shim backed by hetor's Rust client."""

from . import errors, functions, types, tl, utils

__version__ = "1.0.0"

__all__ = ["errors", "functions", "types", "tl", "utils", "__version__"]
