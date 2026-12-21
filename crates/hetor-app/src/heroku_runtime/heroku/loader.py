"""Minimal Heroku loader compatibility layer for hetor's Python host."""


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
    def __init__(self, key, default=None, doc=None, validator=None, *, description=None):
        self.key = key
        self.default = default
        self.doc = doc or description
        self.validator = validator
        self.value = default

    def __get__(self, instance, owner=None):
        if instance is None:
            return self
        return instance.__dict__.get("_cfg_" + self.key, self.default)

    def __set__(self, instance, value):
        instance.__dict__["_cfg_" + self.key] = value


class ModuleConfig(dict):
    def __init__(self, *values, **kwargs):
        super().__init__()
        self._values = {}
        self._config = {}
        self._db = None
        for value in values:
            if isinstance(value, ConfigValue):
                self._values[value.key] = value
                self._config[value.key] = value
                super().__setitem__(value.key, value.default)
        for key, value in kwargs.items():
            self._values[key] = ConfigValue(key, value)
            self._config[key] = self._values[key]
            super().__setitem__(key, value)

    def bind(self, db):
        self._db = db
        for key, value in list(self._values.items()):
            stored = None
            has = False
            if db is not None:
                try:
                    stored = db.get("config." + key, None)
                    has = stored is not None
                except Exception:
                    has = False
            if has:
                super().__setitem__(key, stored)
            else:
                super().__setitem__(key, value.default)

    def getdef(self, key):
        value = self._values.get(key)
        return value.default if value is not None else None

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
        super().__setitem__(key, value)
        if self._db is not None:
            try:
                self._db.set("config." + str(key), value)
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


class _Validator:
    def __init__(self, *args, **kwargs):
        self.args = args
        self.kwargs = kwargs

    def __call__(self, value):
        return value

    def validate(self, value):
        return value


class _Validators:
    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        cls = type(name, (_Validator,), {})
        setattr(self, name, cls)
        return cls


validators = _Validators()
