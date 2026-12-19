"""Subset of Heroku utils used by simple text modules."""

import html as _html
import random
import shlex
import string

_ctx_ref = None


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


def answer_file(message, file=None, caption="", **kwargs):
    return message.edit(caption or "")


async def send_file(message, file=None, caption="", **kwargs):
    return await message.edit(caption or "")


def get_platform_emoji(*args, **kwargs):
    return "⚙️"


def get_named_platform(*args, **kwargs):
    return "SheoUB"


def formatted_uptime(*args, **kwargs):
    return ""


def get_ram_usage(*args, **kwargs):
    return 0


def is_up_to_date(*args, **kwargs):
    return True
