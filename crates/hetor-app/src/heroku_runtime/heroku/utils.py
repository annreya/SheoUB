"""Subset of Heroku utils used by Heroku (Python) modules in hetor."""

import html as _html
import json
import random
import re
import shlex
import string
import sys
import threading

_ctx_ref = None
_OUT = None
_CALL_ID = 0
_WRITE_LOCK = threading.Lock()
_BRIDGE_LOCK = threading.Lock()
_RESPONSE_READER = None


def set_response_reader(reader):
    global _RESPONSE_READER
    _RESPONSE_READER = reader


def set_protocol_stream(stream):
    global _OUT
    _OUT = stream


def emit_event(payload):
    stream = _OUT or sys.__stdout__
    line = json.dumps(payload, ensure_ascii=False) + "\n"
    with _WRITE_LOCK:
        stream.write(line)
        stream.flush()


def _entity_class(name):
    from herokutl import types as hk_types

    aliases = {
        "user": "User",
        "channel": "Channel",
        "chat": "Chat",
        "message": "Message",
        "document": "Document",
        "photo": "Photo",
    }
    return getattr(hk_types, aliases.get(name, name))


def wrap_result(value):
    try:
        from herokutl import types as hk_types
    except Exception:
        return value
    if isinstance(value, dict):
        fields = {key: wrap_result(item) for key, item in value.items() if key != "_"}
        name = value.get("_")
        if isinstance(name, str) and name:
            cls = _entity_class(name)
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
        if _RESPONSE_READER is not None:
            data = _RESPONSE_READER(call_id)
            if data.get("ok"):
                return wrap_result(data.get("result"))
            raise _make_error(data.get("error"))
        while True:
            line = sys.stdin.readline()
            if not line:
                raise RuntimeError("hetor host closed the bridge")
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
        self.client = None


def _ctx():
    return _ctx_ref


def set_context(ctx):
    global _ctx_ref
    _ctx_ref = ctx


def escape_html(text):
    return _html.escape(str(text), quote=False)


def quote(text):
    return "“" + str(text) + "”"


def get_args_raw(message, use_quotes=False):
    raw = getattr(message, "args_raw", None)
    if raw is None:
        raw = ""
    raw = str(raw)
    if use_quotes:
        raw = raw.strip()
        if len(raw) >= 2 and raw[0] == raw[-1] and raw[0] in "\"'":
            raw = raw[1:-1]
    return raw


def get_args(message, use_quotes=False):
    raw = get_args_raw(message, use_quotes=use_quotes)
    if not raw:
        return []
    try:
        return shlex.split(raw)
    except Exception:
        return raw.split()


def _raw_entity_id(entity):
    if entity is None:
        return 0
    if isinstance(entity, bool):
        return int(entity)
    if isinstance(entity, int):
        return entity
    if isinstance(entity, str):
        text = entity.strip()
        try:
            return int(text)
        except Exception:
            return 0
    for attr in ("channel_id", "chat_id", "user_id", "id"):
        value = getattr(entity, attr, None)
        if value is not None:
            try:
                return int(value)
            except Exception:
                continue
    return 0


def get_entity_id(entity):
    return _raw_entity_id(entity)


def get_peer_id(entity, add_mark=True):
    if entity is None:
        return 0
    if isinstance(entity, int):
        return entity
    if isinstance(entity, str):
        text = entity.strip()
        try:
            return int(text)
        except Exception:
            return 0
    raw = _raw_entity_id(entity)
    if not add_mark:
        return raw
    if raw == 0 or raw < 0:
        return raw
    cls_name = type(entity).__name__.lower()
    marker = getattr(entity, "_", None)
    marker = str(marker).lower() if marker else ""
    if "channel" in cls_name or marker == "channel" or getattr(entity, "megagroup", None) is not None or getattr(entity, "broadcast", None) is not None:
        return -1000000000000 - raw
    return raw


def get_chat_id(message):
    chat_id = getattr(message, "chat_id", None)
    if chat_id is not None:
        return chat_id
    peer = getattr(message, "peer_id", None)
    if peer is not None:
        return get_peer_id(peer)
    return 0


def get_display_name(entity, *args, **kwargs):
    if entity is None:
        return ""
    first = getattr(entity, "first_name", None) or ""
    last = getattr(entity, "last_name", None) or ""
    full = (str(first) + " " + str(last)).strip()
    if full:
        return full
    title = getattr(entity, "title", None)
    if title:
        return str(title)
    username = getattr(entity, "username", None)
    if username:
        return str(username)
    return str(entity)


def get_username(entity):
    value = getattr(entity, "username", None)
    if value:
        return str(value).lstrip("@")
    return ""


def get_first_name(entity):
    return getattr(entity, "first_name", None) or getattr(entity, "title", None) or ""


def mention(entity):
    username = get_username(entity)
    if username:
        return "@" + username
    display = escape_html(get_display_name(entity) or "Пользователь")
    entity_id = _raw_entity_id(entity)
    if entity_id:
        return f'<a href="tg://user?id={entity_id}">{display}</a>'
    return display


def remove_html(text):
    return re.sub(r"<[^>]+>", "", str(text or ""))


def html_to_plain(text):
    return _html.unescape(remove_html(text))


def rand(length=6):
    return "".join(random.choice(string.digits) for _ in range(int(length)))


def chunks(items, size):
    return [items[index : index + size] for index in range(0, len(items), size)]


def check_url(value):
    return isinstance(value, str) and value.startswith(("http://", "https://", "t.me/"))


def array_sum(arrays):
    return [item for array in arrays for item in array]


def smart_split(text, max_length=4096):
    text = str(text or "")
    if max_length <= 0 or len(text) <= max_length:
        return [text]
    parts = []
    while len(text) > max_length:
        cut = text.rfind("\n", 0, max_length)
        if cut <= 0:
            cut = text.rfind(" ", 0, max_length)
        if cut <= 0:
            cut = max_length
        parts.append(text[:cut].rstrip())
        text = text[cut:].lstrip()
    if text:
        parts.append(text)
    return parts


def get_topic(message):
    reply_to = getattr(message, "reply_to", None)
    if reply_to is None:
        return None
    top = getattr(reply_to, "reply_to_top_id", None)
    if top:
        return top
    if getattr(reply_to, "forum_topic", False):
        return getattr(reply_to, "reply_to_msg_id", None)
    return None


def get_prefix(message=None):
    ctx = _ctx()
    return ctx.prefix if ctx is not None else "."


def get_platform_emoji(*args, **kwargs):
    return ""


def get_named_platform(*args, **kwargs):
    return "hetor"


def formatted_uptime(*args, **kwargs):
    return ""


def get_ram_usage(*args, **kwargs):
    return 0


def is_up_to_date(*args, **kwargs):
    return True


def _buttons_payload(reply_markup):
    return serialize_buttons(reply_markup)


async def answer(message, response=None, reply_markup=None, file=None, **kwargs):
    if message is None:
        return None
    text = getattr(message, "text", "") if response is None else str(response)
    if file is not None:
        client = getattr(message, "client", None)
        if client is not None:
            try:
                await client.send_file(
                    message.chat_id,
                    file,
                    caption=text,
                    reply_to=getattr(message, "reply_to_msg_id", None),
                    reply_markup=reply_markup,
                )
            except Exception:
                pass
        return message
    if hasattr(message, "edit"):
        return await message.edit(text, reply_markup=reply_markup)
    return message


async def answer_file(message, file=None, caption="", **kwargs):
    if message is None:
        return None
    client = getattr(message, "client", None)
    if client is not None:
        try:
            return await client.send_file(
                message.chat_id,
                file,
                caption=caption,
                reply_to=getattr(message, "reply_to_msg_id", None),
                reply_markup=kwargs.get("reply_markup"),
            )
        except Exception:
            pass
    if hasattr(message, "edit"):
        return await message.edit(caption or "")
    return message


async def send_file(message, file=None, caption="", **kwargs):
    return await answer_file(message, file=file, caption=caption, **kwargs)


def _json_safe(value):
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    if isinstance(value, (list, tuple, set)):
        return [_json_safe(item) for item in value]
    if isinstance(value, dict):
        return {str(key): _json_safe(item) for key, item in value.items()}
    return str(value)


def _serialize_action(action):
    if isinstance(action, dict):
        if action.get("action") == "close":
            return {"type": "close", "text": str(action.get("text") or "Закрыть")[:60]}
        if action.get("action") in ("delete", "close_notify"):
            return {"type": "delete", "text": str(action.get("text") or "Удалить")[:60]}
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
    elif isinstance(reply_markup, (list, tuple)):
        if reply_markup and all(isinstance(item, dict) and ("text" in item or "callback" in item) for item in reply_markup):
            rows = [[item] for item in reply_markup]
        else:
            for row in reply_markup:
                if isinstance(row, dict):
                    row = [row]
                rows.append(list(row or []))
    else:
        return []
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
                args = cell.get("args")
                if args is None:
                    args = cell.get("kwargs")
                if args is None:
                    args = []
                if isinstance(args, dict):
                    args = [args]
                elif isinstance(args, (list, tuple)):
                    args = list(args)
                else:
                    args = [args]
                cells.append({
                    "type": "callback",
                    "text": text[:60],
                    "callback": name,
                    "args": [_json_safe(item) for item in args],
                })
                continue
            if cell.get("url"):
                cells.append({"type": "url", "text": text[:60], "url": str(cell["url"])})
                continue
            action = _serialize_action(cell)
            if action:
                cells.append({"text": text[:60], **action})
                continue
            if cell.get("switch_inline_query") is not None:
                cells.append({"type": "switch_inline", "text": text[:60], "query": str(cell.get("switch_inline_query") or "")})
        if cells:
            out.append(cells)
    return out
