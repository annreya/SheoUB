"""Lightweight Telethon/HerokuTL type shims used by Heroku modules."""


class Entity:
    def __init__(self, **kwargs):
        self.__dict__.update(kwargs)

    def __getattr__(self, name):
        raise AttributeError(name)

    def __getitem__(self, key):
        return getattr(self, key)

    def get(self, key, default=None):
        return getattr(self, key, default)

    def __repr__(self):
        fields = ", ".join(f"{k}={v!r}" for k, v in self.__dict__.items())
        return f"Entity({fields})"


def serialize_tl(value):
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    if isinstance(value, (list, tuple, set)):
        return [serialize_tl(item) for item in value]
    if isinstance(value, dict):
        return {str(k): serialize_tl(v) for k, v in value.items()}
    serializer = getattr(value, "_serialize_tl", None)
    if callable(serializer):
        return serializer()
    if hasattr(value, "channel_id") and hasattr(value, "access_hash"):
        return {
            "_": "inputPeerChannel",
            "channel_id": int(getattr(value, "channel_id")),
            "access_hash": int(getattr(value, "access_hash") or 0),
        }
    if hasattr(value, "id"):
        return {"id": getattr(value, "id")}
    return str(value)


class Request:
    def __init__(self, name, **args):
        self.name = name
        self.args = args

    def to_payload(self):
        return {"name": self.name, "args": serialize_tl(self.args)}


class InputPeerChannel:
    def __init__(self, channel_id=0, access_hash=0, **kwargs):
        self.channel_id = int(channel_id)
        self.access_hash = int(access_hash or 0)
        self._id = self.channel_id

    @property
    def id(self):
        return self.channel_id

    def _serialize_tl(self):
        return {
            "_": "inputPeerChannel",
            "channel_id": self.channel_id,
            "access_hash": self.access_hash,
        }


class InputChannel(InputPeerChannel):
    def _serialize_tl(self):
        return {
            "_": "inputChannel",
            "channel_id": self.channel_id,
            "access_hash": self.access_hash,
        }


class InputPeerUser:
    def __init__(self, user_id=0, access_hash=0, **kwargs):
        self.user_id = int(user_id)
        self.access_hash = int(access_hash or 0)

    def _serialize_tl(self):
        return {
            "_": "inputPeerUser",
            "user_id": self.user_id,
            "access_hash": self.access_hash,
        }


class InputUser(InputPeerUser):
    def _serialize_tl(self):
        return {
            "_": "inputUser",
            "user_id": self.user_id,
            "access_hash": self.access_hash,
        }


class Channel(Entity):
    pass


class Chat(Entity):
    pass


class User(Entity):
    pass


class Message(Entity):
    pass


class InputMediaWebPage:
    def __init__(self, url="", **kwargs):
        self.url = url


class InputPeerEmpty(Entity):
    pass


class InputPeerSelf(Entity):
    pass
