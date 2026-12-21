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

sys.modules.setdefault("telethon", herokutl)
sys.modules.setdefault("telethon.errors", herokutl.errors)
sys.modules.setdefault("telethon.tl", herokutl.tl)
sys.modules.setdefault("telethon.tl.types", herokutl.tl.types)
sys.modules.setdefault("telethon.tl.functions", herokutl.tl.functions)
sys.modules.setdefault("hikkatl", herokutl)
sys.modules.setdefault("hikka", heroku)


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
            return await asyncio.to_thread(
                utils.bridge_call, "get_entity", {"username": username}
            )
        try:
            entity_id = int(target)
        except Exception:
            entity_id = 0
        if entity_id != 0:
            return await asyncio.to_thread(
                utils.bridge_call, "get_entity", {"id": entity_id}
            )
        return types.Entity(id=0, title=str(entity_id), first_name="", username="")

    async def send_message(self, entity, text="", **kwargs):
        chat_id = int(getattr(entity, "id", entity) or 0)
        reply_to = kwargs.get("reply_to")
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
        })
        sent.client = self
        return sent

    async def send_file(self, entity, file=None, **kwargs):
        chat_id = int(getattr(entity, "id", entity) or 0)
        docs = list(file) if isinstance(file, (list, tuple)) else [file]
        last = None
        for doc in docs:
            if doc is None:
                continue
            payload = utils.serialize_document(doc)
            reply_to = kwargs.get("reply_to")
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
            })
            last.client = self
        if last is None:
            return await self.send_message(entity, "", **kwargs)
        return last

    async def inline_query(self, bot, query, **kwargs):
        payload = {
            "bot": str(bot or "").lstrip("@"),
            "query": "" if query is None else str(query),
            "limit": 50,
        }
        result = await asyncio.to_thread(utils.bridge_call, "inline_query", payload)
        return list(result) if isinstance(result, (list, tuple)) else []

    async def get_messages(self, *args, **kwargs):
        raise RuntimeError("client.get_messages is not supported by hetor's Python host yet")

    async def delete_messages(self, entity, message_ids, **kwargs):
        ids = message_ids if isinstance(message_ids, (list, tuple)) else [message_ids]
        chat_id = int(getattr(entity, "id", entity) or 0)
        for message_id in ids:
            await asyncio.to_thread(
                utils.bridge_call,
                "delete_message",
                {"chat_id": chat_id, "message_id": int(message_id)},
            )
        return 0

    async def disconnect(self):
        return None

    async def connect(self):
        return None

    def is_connected(self):
        return True

    def __call__(self, request, *args, **kwargs):
        name = getattr(request, "name", None)
        args_data = getattr(request, "args", None)
        if not name:
            raise RuntimeError(
                "unsupported client call: only compatibility request shims are available"
            )
        if hasattr(request, "to_payload"):
            payload = request.to_payload()
            name = payload.get("name") or name
            args_data = payload.get("args") or args_data or {}
        return asyncio.to_thread(utils.bridge_call, "rpc", {"name": name, "args": args_data or {}})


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




class CallbackCall:
    def __init__(self, info):
        self.chat_id = int(info.get("chat_id") or 0)
        self.message_id = int(info.get("message_id") or 0)
        self.inline_message_id = info.get("inline_message_id")
        self.cb_id = info.get("cb_id") or ""
        self._text = info.get("text") or ""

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
        return await asyncio.to_thread(utils.bridge_call, "send_message", {
            "chat_id": self.chat_id,
            "text": "" if text is None else str(text),
            "buttons": utils.serialize_buttons(kwargs.get("reply_markup")),
        })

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
    return None


def main():
    setup_logging()
    try:
        raw = PROTOCOL_IN.readline()
        data = json.loads(raw or "{}")
    except Exception as exc:
        emit({"type": "final", "error": f"bad input: {exc}", "db": {}})
        return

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

    ctx = utils._ctx()
    try:
        module = load_module(module_file)
    except Exception as exc:
        traceback.print_exc(file=sys.stderr)
        emit({"type": "final", "error": "import failed: " + format_exception(exc), "db": {}})
        return

    cls = find_class(module, wanted)
    if cls is None:
        emit({"type": "final", "error": "module class was not found", "db": {}})
        return

    instance = cls()
    instance._db = _ModuleDB(dict(data.get("db") or {}))
    instance._client = ClientStub(int(data.get("account_id") or 0))
    instance._allmodules = _AllModulesStub()
    instance.allmodules = instance._allmodules
    instance.name = None
    try:
        strings = getattr(instance, "strings", {})
        if isinstance(strings, dict):
            instance.name = strings.get("name") or cls.__name__
    except Exception:
        pass

    invoked = (data.get("command") or "").lower()
    instance = cls()
    instance._db = _ModuleDB(dict(data.get("db") or {}))
    client = ClientStub(int(data.get("account_id") or 0))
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

    async def run_ready():
        ready = getattr(instance, "client_ready", None)
        if callable(ready):
            try:
                res = ready(client, instance._db)
            except TypeError:
                res = ready()
            if inspect.isawaitable(res):
                await res
        if getattr(instance, "client", None) is None:
            instance.client = client

    error = None
    ctx = utils._ctx()
    try:
        if mode == "callback":
            method_name = str(data.get("method") or "")
            callback = getattr(instance, method_name, None)
            if not callable(callback):
                raise RuntimeError(f"callback method '{method_name}' was not found")
            call = CallbackCall(dict(data.get("call") or {}))
            args = list(data.get("args") or [])
            ctx.message = types.Message({
                "id": call.message_id or 1,
                "chat_id": call.chat_id,
                "sender_id": int(data.get("account_id") or 0),
                "is_private": call.chat_id > 0,
                "text": "",
            })
            async def run_cb():
                await run_ready()
                result = callback(call, *args)
                if inspect.isawaitable(result):
                    await result
            asyncio.run(run_cb())
        else:
            message = types.Message(data.get("message") or {})
            message.args_raw = data.get("args_raw") or ""
            message.client = client
            if isinstance(data.get("reply_message"), dict):
                message._reply_message = types.Message(data["reply_message"])
            ctx.message = message
            if invoked == "__client_ready__":
                asyncio.run(run_ready())
            else:
                handler = find_handler(instance, invoked)
                if handler is None:
                    emit({"type": "final", "error": f"command '{invoked}' was not found", "db": instance._db.raw})
                    return
                async def run_cmd():
                    await run_ready()
                    result = handler(message)
                    if inspect.isawaitable(result):
                        await result
                asyncio.run(run_cmd())
    except Exception as exc:
        traceback.print_exc(file=sys.stderr)
        error = format_exception(exc)
    emit({"type": "final", "actions": [], "db": instance._db.raw, "error": error})


if __name__ == "__main__":
    main()
