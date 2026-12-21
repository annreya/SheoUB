"""Telethon utils compatibility shim used by Heroku modules."""

import html as _html
import mimetypes
import os
import re


def _raw_id(entity):
    if entity is None:
        return 0
    if isinstance(entity, bool):
        return int(entity)
    if isinstance(entity, int):
        return entity
    if isinstance(entity, str):
        try:
            return int(entity.strip())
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


def get_peer_id(peer, add_mark=True):
    if peer is None:
        return 0
    if isinstance(peer, int):
        return peer
    if isinstance(peer, str):
        try:
            return int(peer.strip())
        except Exception:
            return 0
    raw = _raw_id(peer)
    if not add_mark or raw == 0 or raw < 0:
        return raw
    name = type(peer).__name__.lower()
    marker = str(getattr(peer, "_", "") or "").lower()
    if "channel" in name or marker == "channel" or getattr(peer, "megagroup", None) is not None or getattr(peer, "broadcast", None) is not None:
        return -1000000000000 - raw
    if "chat" in name or marker == "chat":
        return -raw
    return raw


def resolve_id(marked_id):
    try:
        marked_id = int(marked_id)
    except Exception:
        return 0, None
    if marked_id > 0:
        return marked_id, None
    if marked_id < -1000000000000:
        return -marked_id - 1000000000000, "channel"
    if marked_id < 0:
        return -marked_id, "chat"
    return marked_id, None


def get_input_peer(entity, allow_self=True):
    from . import types

    if entity is None:
        return types.InputPeerEmpty() if allow_self else None
    if isinstance(entity, (types.InputPeerUser, types.InputPeerChannel, types.InputPeerChat)):
        return entity
    if isinstance(entity, int):
        if entity < -1000000000000:
            return types.InputPeerChannel(channel_id=-entity - 1000000000000, access_hash=0)
        if entity < 0:
            return types.InputPeerChat(chat_id=-entity)
        return types.InputPeerUser(user_id=entity, access_hash=0)
    raw = _raw_id(entity)
    marker = str(getattr(entity, "_", "") or "").lower()
    name = type(entity).__name__.lower()
    access_hash = int(getattr(entity, "access_hash", 0) or 0)
    if "channel" in name or marker == "channel":
        return types.InputPeerChannel(channel_id=raw, access_hash=access_hash)
    if "chat" in name or marker == "chat":
        return types.InputPeerChat(chat_id=raw)
    return types.InputPeerUser(user_id=raw, access_hash=access_hash)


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
    return str(value).lstrip("@") if value else ""


def get_first_name(entity):
    return getattr(entity, "first_name", None) or getattr(entity, "title", None) or ""


def mention(entity):
    username = get_username(entity)
    if username:
        return "@" + username
    display = _html.escape(get_display_name(entity) or "Пользователь", quote=False)
    ident = _raw_id(entity)
    if ident:
        return f'<a href="tg://user?id={ident}">{display}</a>'
    return display


def escape_html(text):
    return _html.escape(str(text), quote=False)


def remove_html(text):
    return re.sub(r"<[^>]+>", "", str(text or ""))


def html_to_plain(text):
    return _html.unescape(remove_html(text))


def plain_text(text):
    return html_to_plain(text)


def is_list_like(value):
    return isinstance(value, (list, tuple, set))


def chunks(items, size):
    return [items[index : index + size] for index in range(0, len(items), size)]


def get_extension(file_name):
    if not file_name:
        return ""
    return os.path.splitext(str(file_name).split("?")[0])[1].lstrip(".").lower()


def guess_mime_type(file_name):
    if not file_name:
        return "application/octet-stream"
    mime, _ = mimetypes.guess_type(str(file_name))
    return mime or "application/octet-stream"


def mimetype_to_key(mime_type):
    return (mime_type or "application/octet-stream").split("/")[0]


def syncify(func):
    return func


def get_appropriated_part_size(file_size):
    if file_size <= 104857600:
        return 128
    if file_size <= 2199023255552:
        return 256
    return 512


MAX_CHUNK_SIZE = 512 * 1024
MIN_CHUNK_SIZE = 4096
