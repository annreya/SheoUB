"""Subset of Heroku utils used by Heroku (Python) modules in SheoUB."""

import html as _html
import json
import random
import shlex
import string
import sys
import threading

_ctx_ref = None
_OUT = None
_CALL_ID = 0
_WRITE_LOCK = threading.Lock()
_BRIDGE_LOCK = threading.Lock()


def set_protocol_stream(stream):
    global _OUT
    _OUT = stream


def emit_event(payload):
    stream = _OUT or sys.__stdout__
    line = json.dumps(payload, ensure_ascii=False) + "\n"
    with _WRITE_LOCK:
        stream.write(line)
        stream.flush()


def wrap_result(value):
    try:
        from herokutl import types as hk_types
    except Exception:
        return value
    if isinstance(value, dict):
        fields = {key: wrap_result(item) for key, item in value.items() if key != "_"}
        name = value.get("_")
        if isinstance(name, str) and name:
            cls = getattr(hk_types, name)
            return cls(**fields)
        return hk_types.Entity(**fields)
    if isinstance(value, list):
        return [wrap_result(item) for item in value]
    return value


def serialize_document(doc):
    if doc is None:
        return None
    if isinstance(doc, dict):
        return doc
    out = {}
    for key in ("id", "access_hash", "file_reference", "mime_type", "size", "dc_id"):
        out[key] = getattr(doc, key, None)
    attrs = []
    for attr in getattr(doc, "attributes", None) or []:
        name = type(attr).__name__
        if name == "DocumentAttributeAudio" or hasattr(attr, "duration"):
            attrs.append({
                "_": "DocumentAttributeAudio",
                "duration": int(getattr(attr, "duration", 0) or 0),
                "voice": bool(getattr(attr, "voice", False)),
                "title": getattr(attr, "title", None),
                "performer": getattr(attr, "performer", None),
            })
        elif name == "DocumentAttributeFilename" or hasattr(attr, "file_name"):
            attrs.append({
                "_": "DocumentAttributeFilename",
                "file_name": str(getattr(attr, "file_name", "audio") or "audio"),
            })
    out["attributes"] = attrs
    return out


def _make_error(error):
    try:
        from herokutl import errors as hk_errors
    except Exception:
        return RuntimeError(str(error))
    etype = str((error or {}).get("type") or "RpcError")
    message = str((error or {}).get("message") or etype)
    cls = getattr(hk_errors, etype, None)
    if not isinstance(cls, type) or not issubclass(cls, Exception):
        cls = type(etype, (hk_errors.RpcError,), {})
        setattr(hk_errors, etype, cls)
    exc = cls(message)
    if etype in ("FloodWaitError", "FloodPremiumWaitError", "SlowModeWaitError"):
        try:
            exc.seconds = int(error.get("value") or 0)
        except Exception:
            exc.seconds = 0
    elif error.get("value") is not None:
        try:
            exc.value = int(error.get("value"))
        except Exception:
            pass
    return exc


def bridge_call(method, params=None):
    global _CALL_ID
    with _BRIDGE_LOCK:
        _CALL_ID += 1
        call_id = _CALL_ID
        emit_event({"type": "call", "id": call_id, "method": method, "params": params or {}})
        while True:
            line = sys.stdin.readline()
            if not line:
                raise RuntimeError("SheoUB host closed the bridge")
            line = line.strip()
            if not line:
                continue
            try:
                data = json.loads(line)
            except Exception:
                continue
            if data.get("id") != call_id:
                continue
            if data.get("ok"):
                return wrap_result(data.get("result"))
            raise _make_error(data.get("error"))


class _Ctx:
    def __init__(self, data):
        self.data = data
        self.actions = []
        self.prefix = data.get("prefix") or "."
        self.message = None
        self.reply_message = None


def _ctx():
    return _ctx_ref


def set_context(ctx):
    global _ctx_ref
    _ctx_ref = ctx


def escape_html(text):
    return _html.escape(str(text), quote=False)


def get_args_raw(message, use_quotes=False):
    return getattr(message, "args_raw", "") or ""


def get_args(message, use_quotes=False):
    raw = get_args_raw(message)
    if not raw:
        return []
    try:
        return shlex.split(raw)
    except Exception:
        return raw.split()


def get_chat_id(message):
    return getattr(message, "chat_id", 0)


def get_entity_id(entity):
    return getattr(entity, "id", entity)


def get_peer_id(entity):
    return get_entity_id(entity)


def get_display_name(entity, *args, **kwargs):
    return (
        getattr(entity, "first_name", None)
        or getattr(entity, "title", None)
        or getattr(entity, "username", None)
        or str(entity)
    )


def rand(length=6):
    return "".join(random.choice(string.digits) for _ in range(int(length)))


def chunks(items, size):
    return [items[index : index + size] for index in range(0, len(items), size)]


def check_url(value):
    return isinstance(value, str) and value.startswith(("http://", "https://", "t.me/"))


def array_sum(arrays):
    return [item for array in arrays for item in array]


def get_topic(message):
    return None


async def answer(message, response=None, reply_markup=None, file=None, **kwargs):
    text = "" if response is None else str(response)
    return await message.edit(text)


async def answer_file(message, file=None, caption="", **kwargs):
    return await message.edit(caption or "")


async def send_file(message, file=None, caption="", **kwargs):
    return await message.edit(caption or "")


def get_platform_emoji(*args, **kwargs):
    return "🪐"


def get_named_platform(*args, **kwargs):
    return "SheoUB"


def formatted_uptime(*args, **kwargs):
    return ""


def get_ram_usage(*args, **kwargs):
    return 0


def is_up_to_date(*args, **kwargs):
    return True

def _serialize_action(action):
    if isinstance(action, dict):
        if action.get("action") == "close":
            return {"type": "close"}
        if action.get("action") == "delete" or action.get("action") == "close_notify":
            return {"type": "delete"}
        if action.get("url"):
            return {"type": "url", "url": str(action["url"])}
        if action.get("switch_inline_query") is not None:
            return {"type": "switch_inline", "query": str(action.get("switch_inline_query") or "")}
    return None


def serialize_buttons(reply_markup):
    """Converts Heroku reply_markup (list of rows of dicts) to JSON for Rust."""
    if not reply_markup:
        return []
    rows = []
    if isinstance(reply_markup, dict):
        rows = [reply_markup]
    else:
        for row in reply_markup:
            if isinstance(row, dict):
                row = [row]
            rows.append(list(row or []))
    out = []
    for row in rows:
        cells = []
        for cell in row:
            if not isinstance(cell, dict):
                continue
            text = str(cell.get("text") or "")
            callback = cell.get("callback")
            if callback is not None:
                name = getattr(callback, "__name__", None) if not isinstance(callback, str) else callback
                if not name:
                    name = type(callback).__name__
                args = cell.get("args") or cell.get("kwargs") or []
                if isinstance(args, dict):
                    args = [args]
                cells.append({
                    "type": "callback",
                    "text": text[:60],
                    "callback": name,
                    "args": list(args),
                })
                continue
            action = _serialize_action(cell)
            if action:
                cells.append({"type": "action", "text": text[:60], **action})
                continue
            if cell.get("url"):
                cells.append({"type": "url", "text": text[:60], "url": str(cell["url"])})
                continue
        if cells:
            out.append(cells)
    return out