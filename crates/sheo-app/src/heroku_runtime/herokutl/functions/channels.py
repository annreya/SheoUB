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
