"""hetor host for Heroku (Python) userbot modules.

Reads one JSON event from stdin, runs the matching module command through the
`heroku` compatibility package and streams JSON calls/results back to Rust while
reusing the existing account session (no Telegram session is created here).
"""

import asyncio
import importlib.util
import inspect
import json
import logging
import os
import sys
import threading
import traceback

sys.dont_write_bytecode = True
RUNTIME = os.path.dirname(os.path.abspath(__file__))
if RUNTIME not in sys.path:
    sys.path.insert(0, RUNTIME)

PROTOCOL_OUT = sys.stdout
PROTOCOL_IN = sys.stdin
sys.stdout = sys.stderr

import importlib.abc
import types as pytypes

import herokutl
import heroku
from heroku import loader, types, utils
from heroku.inline.types import InlineCall

sys.modules.setdefault("telethon", herokutl)
sys.modules.setdefault("telethon.errors", herokutl.errors)
sys.modules.setdefault("telethon.tl", herokutl.tl)
sys.modules.setdefault("telethon.tl.types", herokutl.tl.types)
sys.modules.setdefault("telethon.tl.functions", herokutl.tl.functions)
sys.modules.setdefault("telethon.utils", herokutl.utils)
sys.modules.setdefault("telethon.errors.rpcerrorlist", herokutl.errors)
sys.modules.setdefault("telethon.errors.common", herokutl.errors)
sys.modules.setdefault("hikkatl", herokutl)
sys.modules.setdefault("hikkatl.utils", herokutl.utils)
sys.modules.setdefault("hikka", heroku)


def _install_compat_modules():
    import types as pytypes

    custom = pytypes.ModuleType("telethon.tl.custom")
    custom.__path__ = []
    custom.Message = types.Message
    custom.MessageReplyHeader = types._ReplyHeader
    sys.modules.setdefault("telethon.tl.custom", custom)
    sys.modules.setdefault("herokutl.tl.custom", custom)
    herokutl.tl.custom = custom
    custom_message = pytypes.ModuleType("telethon.tl.custom.message")
    custom_message.Message = types.Message
    custom_message.MessageReplyHeader = types._ReplyHeader
    sys.modules.setdefault("telethon.tl.custom.message", custom_message)
    sys.modules.setdefault("herokutl.tl.custom.message", custom_message)
    custom.message = custom_message

    rpcerrorlist = pytypes.ModuleType("herokutl.errors.rpcerrorlist")
    rpcerrorlist.__getattr__ = lambda name: getattr(herokutl.errors, name)
    sys.modules["herokutl.errors.rpcerrorlist"] = rpcerrorlist
    sys.modules["telethon.errors.rpcerrorlist"] = rpcerrorlist
    herokutl.errors.rpcerrorlist = rpcerrorlist
    common = pytypes.ModuleType("herokutl.errors.common")
    common.RpcError = herokutl.errors.RpcError
    sys.modules["herokutl.errors.common"] = common
    sys.modules["telethon.errors.common"] = common
    herokutl.errors.common = common

    extensions = pytypes.ModuleType("telethon.extensions")
    extensions.__path__ = []
    html_ext = pytypes.ModuleType("telethon.extensions.html")
    html_ext.escape = lambda text, *a, **k: utils.escape_html(text)
    html_ext.unescape = lambda text, *a, **k: utils.html_to_plain(text)
    html_ext.html_to_plain = utils.html_to_plain
    sys.modules.setdefault("telethon.extensions", extensions)
    sys.modules.setdefault("telethon.extensions.html", html_ext)
    extensions.html = html_ext

    sync = pytypes.ModuleType("telethon.sync")
    sys.modules.setdefault("telethon.sync", sync)


_install_compat_modules()


class _GenericRequest(herokutl.types.Request):
    def __init__(self, request_name, *args, **kwargs):
        payload = dict(kwargs)
        if len(args) == 1 and isinstance(args[0], dict):
            payload.update(args[0])
        elif args:
            payload["args"] = list(args)
        super().__init__(request_name, **payload)


class _HerokuFuncModule(pytypes.ModuleType):
    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        service = self.__name__.split(".")[-1]
        method = name[:-7] if name.endswith("Request") else name
        request_name = method if "." in method else f"{service}.{method}"
        cls = type(
            name,
            (_GenericRequest,),
            {
                "__module__": self.__name__,
                "__init__": lambda self, *args, _n=request_name, **kwargs: _GenericRequest.__init__(
                    self, _n, *args, **kwargs
                ),
            },
        )
        setattr(self, name, cls)
        return cls


class _HerokuSubmoduleFinder(importlib.abc.MetaPathFinder, importlib.abc.Loader):
    PREFIXES = (
        "herokutl.tl.functions.",
        "herokutl.functions.",
        "telethon.tl.functions.",
        "telethon.functions.",
        "hikkatl.tl.functions.",
    )

    def find_spec(self, fullname, path=None, target=None):
        if any(fullname.startswith(prefix) for prefix in self.PREFIXES):
            return importlib.util.spec_from_loader(fullname, self)
        return None

    def create_module(self, spec):
        return _HerokuFuncModule(spec.name)

    def exec_module(self, module):
        return None


sys.meta_path.append(_HerokuSubmoduleFinder())
for _service in ("messages", "users", "photos", "upload", "stickers", "bots", "help", "payments", "phone"):
    for _prefix in ("herokutl.tl.functions.", "telethon.tl.functions."):
        _name = _prefix + _service
        if _name not in sys.modules:
            _mod = _HerokuFuncModule(_name)
            sys.modules[_name] = _mod
            _parent_name = _prefix.rstrip(".")
            _parent = sys.modules.get(_parent_name)
            if _parent is not None and not hasattr(_parent, _service):
                setattr(_parent, _service, _mod)

utils.set_protocol_stream(PROTOCOL_OUT)


class _ProtocolStdin:
    def readline(self, *args, **kwargs):
        return PROTOCOL_IN.readline(*args, **kwargs)

    def read(self, *args, **kwargs):
        return PROTOCOL_IN.read(*args, **kwargs)


sys.stdin = _ProtocolStdin()


def emit(payload):
    utils.emit_event(payload)


class RustLogHandler(logging.Handler):
    def emit(self, record):
        try:
            emit(
                {
                    "type": "log",
                    "level": record.levelname,
                    "message": self.format(record),
                }
            )
        except Exception:
            pass


def setup_logging():
    handler = RustLogHandler()
    handler.setFormatter(logging.Formatter("%(name)s: %(message)s"))
    root = logging.getLogger()
    root.setLevel(logging.DEBUG)
    root.handlers[:] = [handler]


class _FailingClient:
    async def get_entity(self, *args, **kwargs):
        raise RuntimeError("client API is not available during import check")

    async def send_message(self, *args, **kwargs):
        raise RuntimeError("client API is not available during import check")

    async def get_messages(self, *args, **kwargs):
        raise RuntimeError("client API is not available during import check")

    def __call__(self, *args, **kwargs):
        raise RuntimeError("raw TL requests are not available during import check")


class _AllModulesStub:
    def lookup(self, *args, **kwargs):
        return None

    def get_prefix(self, *args, **kwargs):
        return "."


class _ModuleDB(dict):
    def __init__(self, data=None):
        super().__init__(data or {})
        self.raw = self

    def get(self, *args, default=None):
        if len(args) == 1:
            key = args[0]
            return super().get(key, default)
        if len(args) == 2:
            first, second = args
            if isinstance(first, str) and isinstance(second, str):
                key = first + "." + second
                return super().get(key, default)
            return super().get(first, second)
        if len(args) >= 3:
            section, key, fallback = args[0], args[1], args[2]
            return super().get(str(section) + "." + str(key), fallback)
        return default

    def set(self, *args):
        if len(args) == 1:
            key, value = args[0], None
        elif len(args) == 2:
            key, value = args
        else:
            key, value = str(args[0]) + "." + str(args[1]), args[2]
        super().__setitem__(key, value)
        return True

    def pointer(self, *args, **kwargs):
        return {}

    def dict(self):
        return self

    def __getitem__(self, key):
        if isinstance(key, tuple) and len(key) == 2:
            return super().__getitem__(str(key[0]) + "." + str(key[1]))
        return super().__getitem__(key)

    def __setitem__(self, key, value):
        if isinstance(key, tuple) and len(key) == 2:
            key = str(key[0]) + "." + str(key[1])
        super().__setitem__(key, value)


class ClientStub:
    def __init__(self, account_id=0):
        self.tg_id = account_id
        self.loop = None
        self._me = None

    async def _chat_id(self, entity):
        if entity is None:
            return 0
        if isinstance(entity, bool):
            return int(entity)
        if isinstance(entity, (int, float)):
            return int(entity)
        if isinstance(entity, str):
            text = entity.strip()
            try:
                return int(text)
            except Exception:
                resolved = await self.get_entity(text)
                return utils.get_peer_id(resolved)
        return utils.get_peer_id(entity)

    async def get_entity(self, *args, **kwargs):
        if args:
            target = args[0]
        elif "peer" in kwargs:
            target = kwargs["peer"]
        else:
            target = kwargs.get("username") or kwargs.get("id") or ""
        if isinstance(target, (list, tuple, set)):
            target = next(iter(target), "")
        if isinstance(target, str):
            username = target.strip()
            if username.startswith("https://t.me/"):
                username = username[len("https://t.me/") :]
            if username.startswith("t.me/"):
                username = username[len("t.me/") :]
            username = username.strip("/").split("/")[0]
            if username:
                result = await asyncio.to_thread(
                    utils.bridge_call, "get_entity", {"username": username}
                )
                if result is not None:
                    return result
        try:
            entity_id = int(target)
        except Exception:
            entity_id = 0
        if entity_id != 0:
            result = await asyncio.to_thread(
                utils.bridge_call, "get_entity", {"id": entity_id}
            )
            if result is not None:
                return result
        return types.Entity(id=0, title=str(target), first_name="", username="")

    async def get_input_entity(self, peer):
        return await self.get_entity(peer)

    async def get_me(self):
        if self._me is not None:
            return self._me
        result = None
        try:
            result = await asyncio.to_thread(utils.bridge_call, "get_me", {})
        except Exception:
            result = None
        if result is None:
            from herokutl import types as hk_types

            result = hk_types.User(id=self.tg_id, username="", first_name="")
        self._me = result
        return result

    async def send_message(self, entity, text="", **kwargs):
        if kwargs.get("file") is not None and not text:
            return await self.send_file(entity, kwargs.get("file"), **{k: v for k, v in kwargs.items() if k != "file"})
        chat_id = await self._chat_id(entity)
        reply_to = kwargs.get("reply_to")
        if reply_to is not None and hasattr(reply_to, "id"):
            reply_to = reply_to.id
        raw = "" if text is None else str(text)
        result = await asyncio.to_thread(
            utils.bridge_call,
            "send_message",
            {
                "chat_id": chat_id,
                "reply_to": int(reply_to) if isinstance(reply_to, (int, float)) else None,
                "text": raw,
                "buttons": utils.serialize_buttons(kwargs.get("reply_markup")),
            },
        )
        sent = types.Message({
            "id": int(getattr(result, "id", 0) or 0),
            "chat_id": chat_id,
            "sender_id": 0,
            "text": raw,
            "is_private": chat_id > 0,
            "client": self,
        })
        return sent

    async def send_file(self, entity, file=None, **kwargs):
        if file is None:
            return await self.send_message(entity, kwargs.get("caption") or "", **kwargs)
        chat_id = await self._chat_id(entity)
        docs = list(file) if isinstance(file, (list, tuple)) else [file]
        last = None
        for doc in docs:
            if doc is None:
                continue
            payload = utils.serialize_document(doc)
            reply_to = kwargs.get("reply_to")
            if reply_to is not None and hasattr(reply_to, "id"):
                reply_to = reply_to.id
            result = await asyncio.to_thread(
                utils.bridge_call,
                "send_file",
                {
                    "chat_id": chat_id,
                    "document": payload,
                    "caption": kwargs.get("caption") or "",
                    "reply_to": int(reply_to) if isinstance(reply_to, (int, float)) else None,
                },
            )
            last = types.Message({
                "id": int(getattr(result, "id", 0) or 0),
                "chat_id": chat_id,
                "sender_id": 0,
                "text": "",
                "is_private": chat_id > 0,
                "client": self,
            })
        if last is None:
            return await self.send_message(entity, kwargs.get("caption") or "", **kwargs)
        return last

    async def edit_message(self, entity, message=None, text=None, reply_markup=None, **kwargs):
        if isinstance(entity, types.Message):
            target = entity
            if text is None and isinstance(message, str):
                text, message = message, None
            message_id = target.id
            chat_id = target.chat_id
        else:
            if isinstance(message, types.Message):
                message_id = message.id
                if text is None:
                    text = kwargs.get("message")
            elif isinstance(message, (int, float)):
                message_id = int(message)
            elif message is None:
                message_id = int(kwargs.get("message_id") or 0)
            else:
                message_id = int(getattr(message, "id", 0) or 0)
            chat_id = await self._chat_id(entity)
        if text is None:
            text = kwargs.get("message") or ""
        result = await asyncio.to_thread(
            utils.bridge_call,
            "edit_message",
            {
                "chat_id": chat_id,
                "message_id": message_id,
                "text": str(text),
                "buttons": utils.serialize_buttons(reply_markup),
            },
        )
        return types.Message({
            "id": message_id,
            "chat_id": chat_id,
            "text": str(text),
            "is_private": chat_id > 0,
            "client": self,
        })

    async def inline_query(self, bot, query, offset=None, **kwargs):
        payload = {
            "bot": str(bot or "").lstrip("@"),
            "query": "" if query is None else str(query),
            "limit": int(kwargs.get("limit") or 50),
            "peer_id": int(kwargs.get("peer_id") or 0) or None,
        }
        result = await asyncio.to_thread(utils.bridge_call, "inline_query", payload)
        return list(result) if isinstance(result, (list, tuple)) else []

    async def get_messages(self, entity=None, limit=20, ids=None, **kwargs):
        if isinstance(entity, types.Message):
            entity = entity.chat_id
        if entity is None:
            ctx = utils._ctx()
            msg = getattr(ctx, "message", None) if ctx is not None else None
            entity = getattr(msg, "chat_id", 0) if msg is not None else 0
        chat_id = await self._chat_id(entity)
        if isinstance(ids, (int, float)):
            ids = [int(ids)]
        elif ids is not None and not isinstance(ids, (list, tuple)):
            ids = [int(ids)]
        payload = {
            "chat_id": chat_id,
            "limit": int(limit or 20),
        }
        if ids is not None:
            payload["ids"] = [int(item) for item in ids]
        raw = await asyncio.to_thread(utils.bridge_call, "get_messages", payload)
        items = list(raw) if isinstance(raw, (list, tuple)) else []
        messages = []
        for item in items:
            if isinstance(item, types.Message):
                messages.append(item)
                continue
            data = item.__dict__ if hasattr(item, "__dict__") else {}
            data = dict(data)
            data.setdefault("client", self)
            data["is_private"] = chat_id > 0
            data["chat_id"] = data.get("chat_id") or chat_id
            messages.append(types.Message(data))
        if ids is not None and len(messages) == 1 and isinstance(ids, list) and len(ids) == 1:
            return messages[0]
        if not isinstance(limit, int) and limit is not None:
            return messages
        return messages

    async def iter_messages(self, entity=None, limit=100, **kwargs):
        messages = await self.get_messages(entity, limit=limit or 100, **kwargs)
        if not isinstance(messages, list):
            messages = [messages] if messages is not None else []
        for message in messages:
            yield message

    async def forward_messages(self, entity, message_ids, from_peer=None, **kwargs):
        ids = [message_ids] if isinstance(message_ids, (int, float)) else list(message_ids)
        source = from_peer
        if source is None:
            ctx = utils._ctx()
            msg = getattr(ctx, "message", None) if ctx is not None else None
            source = getattr(msg, "chat_id", 0) if msg is not None else 0
        chat_id = await self._chat_id(entity)
        result = []
        for message_id in ids:
            fetched = await self.get_messages(source, limit=1, ids=[int(message_id)])
            text = getattr(fetched, "text", "") if fetched is not None else ""
            sent = await self.send_message(chat_id, text)
            result.append(sent)
        return result

    async def delete_messages(self, entity, message_ids, **kwargs):
        if isinstance(entity, types.Message):
            entity = entity.chat_id
        ids = message_ids if isinstance(message_ids, (list, tuple)) else [message_ids]
        chat_id = await self._chat_id(entity)
        for message_id in ids:
            if hasattr(message_id, "id"):
                message_id = message_id.id
            await asyncio.to_thread(
                utils.bridge_call,
                "delete_message",
                {"chat_id": chat_id, "message_id": int(message_id)},
            )
        return len(ids)

    async def download_media(self, *args, **kwargs):
        return None

    async def upload_file(self, file=None, **kwargs):
        return file

    async def pin_message(self, entity, message=None, **kwargs):
        return None

    async def unpin_message(self, entity, message=None, **kwargs):
        return None

    async def get_participants(self, entity, *args, **kwargs):
        return []

    async def get_dialogs(self, *args, **kwargs):
        return []

    async def iter_dialogs(self, *args, **kwargs):
        if False:
            yield None

    async def disconnect(self):
        return None

    async def connect(self):
        return None

    async def is_user_authorized(self):
        return True

    def is_connected(self):
        return True

    async def _dispatch_request(self, request, *args, **kwargs):
        name = getattr(request, "name", None) or ""
        args_data = getattr(request, "args", None) or {}
        if hasattr(request, "to_payload"):
            payload = request.to_payload()
            name = payload.get("name") or name
            args_data = payload.get("args") or args_data or {}
        if not name:
            raise RuntimeError("unsupported client call: request has no TL name")
        if not isinstance(args_data, dict):
            args_data = {"args": args_data}
        short = name.split(".")[-1]
        if short in ("SendMessage", "SendMessageRequest"):
            return await self.send_message(
                args_data.get("peer") or args_data.get("entity") or args_data.get("chat_id"),
                args_data.get("message") or args_data.get("text") or "",
                reply_to=args_data.get("reply_to"),
                reply_markup=args_data.get("reply_markup"),
            )
        if short in ("SendMedia", "SendFile"):
            media = args_data.get("media")
            caption = args_data.get("message") or args_data.get("caption") or ""
            return await self.send_file(
                args_data.get("peer") or args_data.get("entity"),
                media,
                caption=caption,
                reply_to=args_data.get("reply_to"),
            )
        if short in ("EditMessage", "EditMessageText"):
            return await self.edit_message(
                args_data.get("peer") or args_data.get("entity"),
                args_data.get("id") or args_data.get("message_id") or args_data.get("message"),
                args_data.get("message") or args_data.get("text"),
                reply_markup=args_data.get("reply_markup"),
            )
        if short in ("DeleteMessages", "DeleteHistory"):
            return await self.delete_messages(
                args_data.get("peer") or args_data.get("entity"),
                args_data.get("id") or args_data.get("message_ids") or [],
            )
        if short in ("GetHistory",):
            return await self.get_messages(
                args_data.get("peer") or args_data.get("entity"),
                limit=args_data.get("limit") or 20,
            )
        if short in ("ResolveUsername",):
            return await self.get_entity(args_data.get("username") or "")
        if short in ("GetUsers",):
            users = args_data.get("id") or []
            out = []
            for item in users if isinstance(users, (list, tuple)) else [users]:
                out.append(await self.get_entity(item))
            return out
        return await asyncio.to_thread(
            utils.bridge_call, "rpc", {"name": name, "args": args_data or {}}
        )

    def __call__(self, request, *args, **kwargs):
        return self._dispatch_request(request, *args, **kwargs)


def load_module(module_file):
    stem = os.path.splitext(os.path.basename(module_file))[0] or "module"
    spec = importlib.util.spec_from_file_location("heroku.modules." + stem, module_file)
    if spec is None or spec.loader is None:
        raise RuntimeError("cannot load module file")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def find_class(module, wanted):
    for value in vars(module).values():
        if (
            isinstance(value, type)
            and issubclass(value, loader.Module)
            and value is not loader.Module
        ):
            if not wanted or value.__name__ == wanted:
                return value
    return None


def format_exception(exc):
    detail = "".join(traceback.format_exception_only(type(exc), exc)).strip()
    return detail or repr(exc)




class CallbackCall(InlineCall):
    def __init__(self, info):
        self.chat_id = int(info.get("chat_id") or 0)
        self.message_id = int(info.get("message_id") or 0)
        self.inline_message_id = info.get("inline_message_id")
        self.cb_id = info.get("cb_id") or ""
        self.id = self.cb_id
        self.data = info.get("data") or ""
        self._text = info.get("text") or ""
        self.from_id = info.get("sender_id") or info.get("from_id") or 0
        self.sender_id = self.from_id
        self.message = None
        self._client = None

    async def answer(self, text="", show_alert=False, **kwargs):
        return await asyncio.to_thread(utils.bridge_call, "callback_answer", {
            "text": "" if text is None else str(text),
            "show_alert": bool(show_alert),
        })

    async def edit(self, text=None, reply_markup=None, **kwargs):
        if text is None:
            text = self._text
        buttons = utils.serialize_buttons(reply_markup)
        result = await asyncio.to_thread(utils.bridge_call, "inline_edit", {
            "text": "" if text is None else str(text),
            "buttons": buttons,
        })
        self._text = "" if text is None else str(text)
        return result

    async def delete(self):
        return await asyncio.to_thread(utils.bridge_call, "inline_delete", {})

    async def respond(self, text="", **kwargs):
        payload = {
            "chat_id": self.chat_id,
            "text": "" if text is None else str(text),
            "buttons": utils.serialize_buttons(kwargs.get("reply_markup")),
        }
        file = kwargs.get("file")
        if file is not None:
            payload["document"] = utils.serialize_document(file)
            payload["caption"] = payload["text"]
            return await asyncio.to_thread(utils.bridge_call, "send_file", payload)
        return await asyncio.to_thread(utils.bridge_call, "send_message", payload)

    async def reply(self, text="", **kwargs):
        return await self.respond(text, **kwargs)

    async def inline(self, *args, **kwargs):
        return None


def find_handler(instance, invoked):
    for name in dir(instance):
        try:
            attribute = getattr(instance, name)
        except Exception:
            continue
        if not callable(attribute):
            continue
        implicit_names = []
        if name.lower().endswith("cmd") and len(name) > 3:
            implicit_names.append(name[:-3].lower())
        info = None
        try:
            info = getattr(attribute, "__hetor_command__", None)
        except Exception:
            info = None
        if not isinstance(info, dict):
            func = getattr(attribute, "__func__", attribute)
            if getattr(func, "is_command", False):
                info = {
                    "name": getattr(func, "name", None) or getattr(func, "__name__", name),
                    "aliases": getattr(func, "aliases", None) or ([getattr(func, "alias")] if getattr(func, "alias", None) else []),
                }
        if not isinstance(info, dict):
            if implicit_names and invoked in implicit_names:
                return attribute
            continue
        raw_name = str(info.get("name") or "")
        names = {raw_name.lower()} | {str(alias).lower() for alias in info.get("aliases") or []} | set(implicit_names)
        if raw_name.lower().endswith("cmd") and len(raw_name) > 3:
            names.add(raw_name[:-3].lower())
        if name.lower().endswith("cmd") and len(name) > 3:
            names.add(name[:-3].lower())
        if invoked in names:
            return attribute
_PENDING_RESPONSES = {}
_PENDING_COND = threading.Condition()
_BRIDGE_CLOSED = False
_INSTANCES = {}
_INSTANCE_LOCK = threading.Lock()
_READY_KEYS = set()
_EVENT_LOCK = threading.Lock()


def _deliver_response(data):
    with _PENDING_COND:
        _PENDING_RESPONSES[data.get("id")] = data
        _PENDING_COND.notify_all()


def _wait_response(call_id):
    with _PENDING_COND:
        while call_id not in _PENDING_RESPONSES:
            if _BRIDGE_CLOSED:
                raise RuntimeError("hetor host closed the bridge")
            _PENDING_COND.wait(timeout=0.5)
        return _PENDING_RESPONSES.pop(call_id)


async def _call_lifecycle(method, *args):
    if not callable(method):
        return
    try:
        params = [
            p
            for p in inspect.signature(method).parameters.values()
            if p.kind in (inspect.Parameter.POSITIONAL_ONLY, inspect.Parameter.POSITIONAL_OR_KEYWORD)
        ]
    except Exception:
        params = list(args)
    count = len(params)
    if count >= len(args):
        res = method(*args)
    elif count == 0:
        res = method()
    else:
        res = method(*args[:count])
    if inspect.isawaitable(res):
        await res


def _emit_final(data, db, error, persistent):
    payload = {"type": "final", "actions": [], "db": db, "error": error}
    if persistent and data.get("req_id") is not None:
        payload["req_id"] = data.get("req_id")
    emit(payload)


def _pick_doc(value, lang):
    if isinstance(value, dict):
        return (
            value.get(lang)
            or value.get("ru")
            or value.get("en")
            or next((v for v in value.values() if isinstance(v, str) and v), "")
        )
    if callable(value):
        try:
            value = value()
        except Exception:
            return ""
    return "" if value is None else str(value)


def _load_config_instance(cls, db):
    instance = None
    try:
        instance = cls()
    except Exception:
        instance = None
    if instance is not None:
        instance._db = db
        instance.database = db
    config = None
    if instance is not None:
        config = getattr(instance, "config", None)
    if not isinstance(config, loader.ModuleConfig):
        config = getattr(cls, "config", None)
    if isinstance(config, loader.ModuleConfig):
        try:
            config.bind(db)
        except Exception:
            pass
    return instance, config


async def handle_event_async(data, persistent=False):
    mode = data.get("mode") or "execute"
    module_file = data.get("module_file") or ""
    wanted = (data.get("class_name") or "").strip()
    utils.set_context(utils._Ctx(data))

    if mode == "compile_source":
        source = data.get("source") or ""
        file_name = data.get("file_name") or "module.py"
        try:
            compile(source, file_name, "exec")
            emit({"type": "final", "error": None, "db": {}})
        except SyntaxError as exc:
            detail = f"SyntaxError: {exc.msg} (line {exc.lineno}, column {exc.offset})"
            emit({"type": "final", "error": detail, "syntax_error": True, "db": {}})
        except Exception as exc:
            emit({"type": "final", "error": format_exception(exc), "db": {}})
        return

    if mode == "import_check":
        try:
            with open(module_file, "r", encoding="utf-8") as f:
                compile(f.read(), module_file, "exec")
            module = load_module(module_file)
            if find_class(module, wanted) is None:
                emit({"type": "final", "error": "module class was not found", "missing": "", "db": {}})
                return
            emit({"type": "final", "error": None, "missing": "", "db": {}})
        except ModuleNotFoundError as exc:
            emit(
                {
                    "type": "final",
                    "error": format_exception(exc),
                    "missing": exc.name or "",
                    "db": {},
                }
            )
        except Exception as exc:
            traceback.print_exc(file=sys.stderr)
            emit({"type": "final", "error": format_exception(exc), "missing": "", "db": {}})
        return

    if mode in ("config_info", "config_set"):
        lang = str(data.get("lang") or "ru")
        try:
            module = load_module(module_file)
        except Exception as exc:
            traceback.print_exc(file=sys.stderr)
            emit({"type": "final", "error": "import failed: " + format_exception(exc), "db": {}, "config": []})
            return
        cls = find_class(module, wanted)
        if cls is None:
            emit({"type": "final", "error": "module class was not found", "db": {}, "config": []})
            return
        db = _ModuleDB(dict(data.get("db") or {}))
        instance, config = _load_config_instance(cls, db)
        if not isinstance(config, loader.ModuleConfig):
            if mode == "config_info":
                emit({"type": "final", "error": None, "db": {}, "config": []})
            else:
                emit({"type": "final", "error": "module has no config", "db": {}})
            return
        if mode == "config_info":
            options = []
            for key, cv in list(config._values.items()):
                validator = getattr(cv, "validator", None)
                if isinstance(validator, type):
                    try:
                        validator = validator()
                    except Exception:
                        validator = None
                ui = {}
                if validator is not None:
                    ui = dict(getattr(validator, "ui_options", {}) or {})
                kind = ui.get("kind") or (
                    getattr(validator, "internal_id", None) if validator is not None else None
                ) or "String"
                item = {
                    "key": str(key),
                    "default": utils._json_safe(cv.default),
                    "value": utils._json_safe(config.get(key)),
                    "doc": _pick_doc(getattr(cv, "doc", ""), lang),
                    "kind": str(kind),
                    "hidden": bool(ui.get("hidden", False)),
                    "validator_doc": _pick_doc(getattr(validator, "doc", None), lang),
                }
                for extra_key in (
                    "choices",
                    "minimum",
                    "maximum",
                    "digits",
                    "min_len",
                    "max_len",
                    "fixed_len",
                    "inner_kind",
                ):
                    if extra_key in ui:
                        item[extra_key] = utils._json_safe(ui[extra_key])
                options.append(item)
            emit({"type": "final", "error": None, "db": {}, "config": options})
            return
        key = str(data.get("key") or "")
        if key not in config._values:
            emit({"type": "final", "error": f"option '{key}' not found", "db": {}})
            return
        try:
            config[key] = data.get("value")
            value = config.get(key)
            emit(
                {
                    "type": "final",
                    "error": None,
                    "db": {k: utils._json_safe(v) for k, v in db.raw.items()},
                    "value": utils._json_safe(value),
                }
            )
        except loader.validators.ValidationError as exc:
            emit({"type": "final", "error": str(exc) or "validation error", "validation_error": True, "db": {}})
        except Exception as exc:
            traceback.print_exc(file=sys.stderr)
            emit({"type": "final", "error": format_exception(exc), "db": {}})
        return

    try:
        module = load_module(module_file)
    except Exception as exc:
        traceback.print_exc(file=sys.stderr)
        _emit_final(data, {}, "import failed: " + format_exception(exc), persistent)
        return

    cls = find_class(module, wanted)
    if cls is None:
        _emit_final(data, {}, "module class was not found", persistent)
        return

    account_id = int(data.get("account_id") or 0)
    key = (account_id, module_file, cls.__name__)
    invoked = (data.get("command") or "").lower()
    instance = None
    if persistent:
        with _INSTANCE_LOCK:
            instance = _INSTANCES.get(key)
            if instance is not None:
                instance._db.clear()
                instance._db.update(dict(data.get("db") or {}))
    client = instance._client if instance is not None else ClientStub(account_id)
    try:
        if instance is None:
            instance = cls()
            instance._db = _ModuleDB(dict(data.get("db") or {}))
            instance._client = client
            instance.client = client
            instance.database = instance._db
            instance._allmodules = _AllModulesStub()
            instance.allmodules = instance._allmodules
            instance._hetor_module_file = module_file
            instance._hetor_class_name = cls.__name__
            try:
                strings = getattr(instance, "strings", {})
                if isinstance(strings, dict):
                    instance.name = strings.get("name") or cls.__name__
                elif callable(strings):
                    instance.name = strings("name") or cls.__name__
            except Exception:
                pass
            config = getattr(instance, "config", None)
            if isinstance(config, loader.ModuleConfig):
                try:
                    config.bind(instance._db)
                except Exception:
                    pass
            if persistent:
                with _INSTANCE_LOCK:
                    _INSTANCES[key] = instance
    except Exception as exc:
        traceback.print_exc(file=sys.stderr)
        _emit_final(data, {}, "module init failed: " + format_exception(exc), persistent)
        return

    ctx = utils._Ctx(data)
    ctx.client = client
    utils.set_context(ctx)

    async def run_ready():
        instance._client = client
        if getattr(instance, "client", None) is None:
            instance.client = client
        if getattr(instance, "database", None) is None:
            instance.database = instance._db
        if persistent and key in _READY_KEYS:
            return
        await _call_lifecycle(getattr(instance, "on_load", None))
        await _call_lifecycle(getattr(instance, "client_ready", None), client, instance._db)
        if persistent:
            _READY_KEYS.add(key)
        instance._client = client
        if getattr(instance, "client", None) is None:
            instance.client = client

    error = None
    try:
        if mode == "callback":
            method_name = str(data.get("method") or "")
            callback = getattr(instance, method_name, None)
            if not callable(callback):
                raise RuntimeError(f"callback method '{method_name}' was not found")
            call_info = dict(data.get("call") or {})
            call_info.setdefault("sender_id", account_id)
            call = CallbackCall(call_info)
            call._client = client
            args = list(data.get("args") or [])
            ctx.message = types.Message({
                "id": call.message_id or 1,
                "chat_id": call.chat_id,
                "sender_id": call.sender_id,
                "is_private": call.chat_id > 0,
                "text": "",
                "client": client,
            })
            call.message = ctx.message

            async def run_cb():
                await run_ready()
                result = callback(call, *args)
                if inspect.isawaitable(result):
                    await result

            await run_cb()
        else:
            message_data = dict(data.get("message") or {})
            message_data["client"] = client
            message = types.Message(message_data)
            message.args_raw = data.get("args_raw") or ""
            message.client = client
            if isinstance(data.get("reply_message"), dict):
                reply_data = dict(data["reply_message"])
                reply_data["client"] = client
                message._reply_message = types.Message(reply_data)
                message.reply_to_msg_id = message._reply_message.id
                message.is_reply = True
            ctx.message = message
            if invoked == "__client_ready__":
                await run_ready()
            else:
                handler = find_handler(instance, invoked)
                if handler is None:
                    _emit_final(data, instance._db.raw, f"command '{invoked}' was not found", persistent)
                    return

                async def run_cmd():
                    await run_ready()
                    result = handler(message)
                    if inspect.isawaitable(result):
                        await result

                await run_cmd()
    except Exception as exc:
        traceback.print_exc(file=sys.stderr)
        error = format_exception(exc)
    config = getattr(instance, "config", None)
    if isinstance(config, loader.ModuleConfig):
        try:
            for cfg_key in list(config._values.keys()):
                instance._db.raw["config." + str(cfg_key)] = config.get(cfg_key)
        except Exception:
            pass
    _emit_final(data, instance._db.raw, error, persistent)


def _run_persistent(first):
    global _BRIDGE_CLOSED
    loop = asyncio.new_event_loop()

    def loop_main():
        asyncio.set_event_loop(loop)
        loop.run_forever()

    threading.Thread(target=loop_main, daemon=True).start()
    utils.set_response_reader(_wait_response)

    def dispatch(event):
        with _EVENT_LOCK:
            try:
                fut = asyncio.run_coroutine_threadsafe(handle_event_async(event, persistent=True), loop)
                fut.result()
            except Exception as exc:
                traceback.print_exc(file=sys.stderr)
                emit({
                    "type": "final",
                    "actions": [],
                    "db": {},
                    "error": format_exception(exc),
                    "req_id": event.get("req_id"),
                })

    threading.Thread(target=dispatch, args=(first,), daemon=True).start()
    while True:
        line = PROTOCOL_IN.readline()
        if not line:
            break
        line = line.strip()
        if not line:
            continue
        try:
            data = json.loads(line)
        except Exception:
            continue
        if isinstance(data, dict) and "mode" in data:
            threading.Thread(target=dispatch, args=(data,), daemon=True).start()
        else:
            _deliver_response(data)
    with _PENDING_COND:
        _BRIDGE_CLOSED = True
        _PENDING_COND.notify_all()


def main():
    setup_logging()
    try:
        raw = PROTOCOL_IN.readline()
        first = json.loads(raw or "{}")
    except Exception as exc:
        emit({"type": "final", "error": f"bad input: {exc}", "db": {}})
        return
    if isinstance(first, dict) and first.get("persistent"):
        _run_persistent(first)
        return
    asyncio.run(handle_event_async(first, persistent=False))


if __name__ == "__main__":
    main()
