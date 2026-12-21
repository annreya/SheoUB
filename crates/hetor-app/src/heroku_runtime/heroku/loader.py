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
        return self._lib_pointer.get(key, default)

    def set(self, key, value):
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

    def __getattr__(self, name):
        raise AttributeError(name)


class CallableStrings(dict):
    def __call__(self, key, default=None):
        return self.get(key, default)


class ConfigValue:
    def __init__(self, key, default=None, doc=None, validator=None):
        self.key = key
        self.default = default
        self.doc = doc
        self.validator = validator
        self.value = default


class ModuleConfig(dict):
    def __init__(self, *values):
        super().__init__()
        self._values = {}
        self._config = {}
        for value in values:
            if isinstance(value, ConfigValue):
                self._values[value.key] = value
                self._config[value.key] = value
                super().__setitem__(value.key, value.default)

    def getdef(self, key):
        value = self._values.get(key)
        return value.default if value is not None else None


class _AllModulesStub:
    def lookup(self, *args, **kwargs):
        return None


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
        self.inline = Inline(self)
        self.name = None
        self.allmodules = _AllModulesStub()

    @property
    def tg_id(self):
        return getattr(self._client, "tg_id", 0)

    def get(self, key, default=None):
        if self._db is None:
            return default
        return self._db.get(key, default)

    def set(self, key, value):
        if self._db is not None:
            self._db[key] = value

    def get_prefix(self, *args, **kwargs):
        from . import utils

        ctx = utils._ctx()
        return ctx.prefix if ctx is not None else "."

    def lookup(self, name):
        return None

    def pointer(self, key, default=None, **kwargs):
        if self._db is None:
            return default
        return self._db.setdefault(key, default)

    def invoke(self, *args, **kwargs):
        return None

    def create_task(self, *args, **kwargs):
        return None

    async def on_load(self):
        return None

    async def on_unload(self):
        return None

    async def client_ready(self):
        return None


def tds(cls):
    return cls


def command(*args, **kwargs):
    def decorator(func):
        aliases = []
        if kwargs.get("alias"):
            aliases.append(str(kwargs["alias"]))
        for alias in kwargs.get("aliases") or []:
            aliases.append(str(alias))
        doc = kwargs.get("ru_doc") or kwargs.get("en_doc") or kwargs.get("doc") or ""
        func.__hetor_command__ = {"name": func.__name__, "aliases": aliases, "doc": doc}
        func.aliases = aliases
        return func

    if args and callable(args[0]) and not kwargs:
        return decorator(args[0])
    if args and isinstance(args[0], str):
        override = args[0]

        def named(func):
            func.__hetor_command__ = {
                "name": override,
                "aliases": [],
                "doc": kwargs.get("ru_doc") or kwargs.get("en_doc") or kwargs.get("doc") or "",
            }
            func.aliases = []
            return func

        return named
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


class _Validators:
    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        cls = type(name, (_Validator,), {})
        setattr(self, name, cls)
        return cls


validators = _Validators()

