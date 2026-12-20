"""Telethon/HerokuTL functions used by Heroku modules (mapped to SheoUB's client)."""

from .. import types


class CreateChannelRequest(types.Request):
    def __init__(
        self,
        title="",
        about="",
        megagroup=False,
        broadcast=False,
        for_import=False,
        forum=False,
        **kwargs,
    ):
        super().__init__(
            "channels.CreateChannel",
            title=title,
            about=about,
            megagroup=bool(megagroup),
            broadcast=bool(broadcast),
            for_import=bool(for_import),
            forum=bool(forum),
        )


class UpdateUsernameRequest(types.Request):
    def __init__(self, channel=None, username=""):
        super().__init__(
            "channels.UpdateUsername",
            channel=channel,
            username=str(username or ""),
        )


class CheckUsernameRequest(types.Request):
    def __init__(self, channel=None, username=""):
        super().__init__(
            "channels.CheckUsername",
            channel=channel,
            username=str(username or ""),
        )


def __getattr__(name):
    if name.startswith("__"):
        raise AttributeError(name)
    from .. import types as _types

    class _Request(_types.Request):
        def __init__(self, *args, **kwargs):
            payload = dict(kwargs)
            if len(args) == 1 and isinstance(args[0], dict):
                payload.update(args[0])
            elif args:
                payload["args"] = list(args)
            method = name[:-7] if name.endswith("Request") else name
            super().__init__(f"channels.{method}", **payload)

    _Request.__name__ = name
    globals()[name] = _Request
    return _Request