"""Minimal Heroku loader compatibility layer for hetor's Python host."""

import ast

from . import validators


class SelfUnload(Exception):
    pass


class StopLoop(Exception):
    pass


class CoreUnloadError(Exception):
    pass


class SelfSuspend(Exception):
    pass


class Library:
    developer = None
    config = None

    def __init__(self):
        self._db = None
        self._client = None
        self._lib_pointer = {}

    def get(self, key, default=None):
        if self._db is not None:
            try:
                return self._db.get("lib." + str(key), default)
            except Exception:
                pass
        return self._lib_pointer.get(key, default)

    def set(self, key, value):
        if self._db is not None:
            try:
                self._db.set("lib." + str(key), value)
            except Exception:
                pass
        self._lib_pointer[key] = value


class Inline:
    def __init__(self, module=None):
        self._module = module

    async def form(self, text="", message=None, reply_markup=None, silent=False, **kwargs):
        import asyncio
        from . import utils

        buttons = utils.serialize_buttons(reply_markup)
        ctx = utils._ctx()
        base = getattr(ctx, "message", None) if ctx is not None else None
        if message is None:
            message = base
        chat_id = 0
        if base is not None:
            chat_id = int(getattr(base, "chat_id", 0) or 0)
        if message is not None:
            chat_id = int(getattr(message, "chat_id", chat_id) or chat_id)
        message_id = int(getattr(message, "id", 0) or 0) if message is not None else 0
        payload = {
            "chat_id": chat_id,
            "message_id": message_id or None,
            "text": "" if text is None else str(text),
            "buttons": buttons,
            "silent": bool(silent),
        }
        return await asyncio.to_thread(utils.bridge_call, "inline_form", payload)

    async def gallery(self, *args, **kwargs):
        return await self.form(*args, **kwargs)

    async def query(self, *args, **kwargs):
        return None

    def __getattr__(self, name):
        raise AttributeError(name)


class CallableStrings(dict):
    def __call__(self, key, default=None):
        return self.get(key, default)

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        try:
            return self[name]
        except KeyError as exc:
            raise AttributeError(name) from exc


class ConfigValue:
    def __init__(
        self,
        key=None,
        default=None,
        doc=None,
        validator=None,
        *,
        option=None,
        description=None,
        value=None,
        on_change=None,
        folder=None,
        **kwargs,
    ):
        resolved = key
        if resolved is None:
            resolved = option
        if resolved is None:
            resolved = kwargs.get("name")
        self.key = str(resolved) if resolved is not None else ""
        self.option = self.key
        self.default = default if value is None else value
        self.value = self.default
        self.doc = doc if doc is not None else description
        self.validator = validator
        self.on_change = on_change
        self.folder = folder

    def __repr__(self):
        return f"ConfigValue({self.key!r}, default={self.default!r})"

    def __get__(self, instance, owner=None):
        if instance is None:
            return self
        return instance.__dict__.get("_cfg_" + self.key, self.default)

    def __set__(self, instance, value):
        instance.__dict__["_cfg_" + self.key] = value


_MISSING = object()


class ModuleConfig(dict):
    def __init__(self, *values, **kwargs):
        super().__init__()
        self._values = {}
        self._config = {}
        self._db = None
        items = list(values)
        if (
            items
            and not all(isinstance(item, ConfigValue) for item in items)
            and not any(hasattr(item, "options") for item in items)
            and len(items) % 3 == 0
        ):
            converted = []
            for index in range(0, len(items), 3):
                converted.append(
                    ConfigValue(items[index], items[index + 1], items[index + 2])
                )
            items = converted
        for value in items:
            if isinstance(value, ConfigValue):
                self._register(value)
            elif hasattr(value, "options"):
                for child in getattr(value, "options", []) or []:
                    if isinstance(child, ConfigValue):
                        self._register(child)
        for key, value in kwargs.items():
            self._register(ConfigValue(key, value))

    def _register(self, config_value):
        if not config_value.key:
            return
        self._values[config_value.key] = config_value
        self._config[config_value.key] = config_value
        super().__setitem__(config_value.key, config_value.default)

    def _coerce(self, key, value):
        config_value = self._values.get(key)
        validator = getattr(config_value, "validator", None) if config_value is not None else None
        if isinstance(validator, type):
            try:
                validator = validator()
            except Exception:
                validator = None
        parsed = value
        if isinstance(parsed, str):
            try:
                parsed = ast.literal_eval(parsed)
            except Exception:
                parsed = value
        if isinstance(parsed, (set, tuple)):
            parsed = list(parsed)
        if isinstance(parsed, list):
            parsed = [item.strip() if isinstance(item, str) else item for item in parsed]
        if validator is not None and parsed is not None:
            parsed = validator.validate(parsed)
        return parsed

    def bind(self, db):
        self._db = db
        for key, config_value in list(self._values.items()):
            stored = _MISSING
            if db is not None:
                try:
                    stored = db.get("config." + str(key), _MISSING)
                except Exception:
                    stored = _MISSING
            value = config_value.default
            if stored is not _MISSING and stored is not None:
                try:
                    value = self._coerce(key, stored)
                except Exception:
                    value = config_value.default
            elif stored is None:
                value = None
            config_value.value = value
            super().__setitem__(key, value)

    def getdef(self, key):
        value = self._values.get(key)
        return value.default if value is not None else None

    def getdoc(self, key, message=None):
        value = self._values.get(key)
        doc = getattr(value, "doc", "") if value is not None else ""
        if callable(doc):
            try:
                doc = doc(message) if message is not None else doc()
            except Exception:
                try:
                    doc = doc()
                except Exception:
                    doc = ""
        if isinstance(doc, dict):
            return doc.get("ru") or doc.get("en") or next((v for v in doc.values() if isinstance(v, str) and v), "")
        return "" if doc is None else str(doc)

    def get_category(self, key):
        return None

    def grouped_options(self):
        result = {}
        for key in self._values:
            result.setdefault(None, []).append(key)
        return result

    def __getattr__(self, name):
        if name.startswith("_"):
            raise AttributeError(name)
        if name in self:
            return self.get(name)
        if name in self._values:
            return self._values[name].default
        raise AttributeError(name)

    def __setattr__(self, name, value):
        if name.startswith("_"):
            object.__setattr__(self, name, value)
            return
        self[name] = value

    def __setitem__(self, key, value):
        if key not in self._values:
            raise KeyError(key)
        converted = self._coerce(key, value)
        self._values[key].value = converted
        super().__setitem__(key, converted)
        if self._db is not None:
            try:
                self._db.set("config." + str(key), converted)
            except Exception:
                pass

    def to_dict(self):
        return {key: self.get(key) for key in self._values}


class _AllModulesStub:
    def lookup(self, *args, **kwargs):
        return None

    def get_prefix(self, *args, **kwargs):
        return "."


class Module:
    strings = {"name": "Module"}
    config = None

    def __init_subclass__(cls, **kwargs):
        super().__init_subclass__(**kwargs)
        strings = cls.__dict__.get("strings")
        if isinstance(strings, dict) and not isinstance(strings, CallableStrings):
            cls.strings = CallableStrings(strings)

    def __init__(self):
        self._db = None
        self._client = None
        self.client = None
        self.database = None
        self.inline = Inline(self)
        self.name = None
        self.allmodules = _AllModulesStub()
        self._allmodules = self.allmodules

    @property
    def tg_id(self):
        return getattr(self._client, "tg_id", 0)

    @property
    def log(self):
        import logging

        return logging.getLogger(type(self).__name__)

    def get(self, key, default=None):
        if self._db is None:
            return default
        return self._db.get(key, default)

    def set(self, key, value):
        if self._db is not None:
            self._db.set(key, value)

    def get_prefix(self, *args, **kwargs):
        from . import utils

        ctx = utils._ctx()
        return ctx.prefix if ctx is not None else "."

    def lookup(self, name):
        if self.name and str(name).lower() == str(self.name).lower():
            return self
        lookup = getattr(self.allmodules, "lookup", None)
        if callable(lookup):
            try:
                return lookup(name)
            except Exception:
                return None
        return None

    def pointer(self, key, default=None, **kwargs):
        if self._db is None:
            return default
        try:
            return self._db.setdefault(key, default)
        except Exception:
            value = self._db.get(key, default)
            self._db.set(key, value)
            return value

    def invoke(self, command, message=None):
        from . import utils

        ctx = utils._ctx()
        if message is None and ctx is not None:
            message = ctx.message
        method = getattr(self, str(command) + "cmd", None) or getattr(self, str(command), None)
        if callable(method):
            return method(message)
        return None

    def create_task(self, coro, *args, **kwargs):
        import asyncio

        try:
            loop = asyncio.get_running_loop()
        except RuntimeError:
            loop = None
        if loop is not None:
            return loop.create_task(coro)
        return coro

    async def on_load(self):
        return None

    async def on_unload(self):
        return None

    async def client_ready(self, client=None, database=None):
        return None


def tds(cls):
    return cls


def tag(cls):
    return cls


def command(*args, **kwargs):
    def build(func, override=None):
        explicit = override or kwargs.get("name") or kwargs.get("command")
        fn_name = getattr(func, "__name__", "command")
        if explicit:
            name = str(explicit)
        elif fn_name.endswith("cmd") and len(fn_name) > 3:
            name = fn_name[:-3]
        else:
            name = fn_name
        aliases = []
        raw_alias = kwargs.get("alias")
        if raw_alias:
            if isinstance(raw_alias, (list, tuple, set)):
                aliases.extend(str(item) for item in raw_alias)
            else:
                aliases.append(str(raw_alias))
        for alias in kwargs.get("aliases") or []:
            aliases.append(str(alias))
        cleaned = []
        for alias in aliases:
            if alias and alias.lower() not in (name.lower(), fn_name.lower()) and alias not in cleaned:
                cleaned.append(alias)
        doc = kwargs.get("ru_doc") or kwargs.get("en_doc") or kwargs.get("doc") or ""
        func.__hetor_command__ = {"name": name, "aliases": cleaned, "doc": doc}
        func.is_command = True
        func.name = name
        func.aliases = cleaned
        func.alias = cleaned[0] if cleaned else None
        func.ru_doc = kwargs.get("ru_doc") or ""
        func.en_doc = kwargs.get("en_doc") or ""
        func.doc = doc
        return func

    if args and callable(args[0]) and not kwargs:
        return build(args[0])
    if args and isinstance(args[0], str):
        override = args[0]

        def named(func):
            return build(func, override)

        return named

    def decorator(func):
        return build(func)

    return decorator


def __getattr__(name):
    def noop(*args, **kwargs):
        if len(args) == 1 and callable(args[0]) and not kwargs:
            return args[0]

        def decorator(func):
            return func

        return decorator

    return noop
