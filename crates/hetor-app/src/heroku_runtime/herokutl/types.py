"""Lightweight Telethon/HerokuTL type shims used by Heroku modules."""


class Entity:
    def __init__(self, *args, **kwargs):
        self.__dict__.update(kwargs)
        if args:
            self._args = args

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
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


class InputPeerChat(Entity):
    def __init__(self, chat_id=0, **kwargs):
        super().__init__(chat_id=int(chat_id), **kwargs)


class InputUserSelf(Entity):
    pass


class InputFile(Entity):
    def __init__(self, id=0, parts=0, name="", md5_checksum="", **kwargs):
        super().__init__(id=id, parts=parts, name=name, md5_checksum=md5_checksum, **kwargs)


class InputFileBig(InputFile):
    pass


class DocumentAttributeFilename(Entity):
    def __init__(self, file_name="", **kwargs):
        super().__init__(file_name=str(file_name or ""), **kwargs)


class DocumentAttributeAudio(Entity):
    def __init__(self, duration=0, voice=False, title=None, performer=None, waveform=None, **kwargs):
        super().__init__(duration=duration, voice=bool(voice), title=title, performer=performer, waveform=waveform, **kwargs)


class DocumentAttributeVideo(Entity):
    def __init__(self, duration=0, w=0, h=0, round_message=False, supports_streaming=False, **kwargs):
        super().__init__(duration=duration, w=w, h=h, round_message=bool(round_message), supports_streaming=bool(supports_streaming), **kwargs)


class DocumentAttributeImageSize(Entity):
    def __init__(self, w=0, h=0, **kwargs):
        super().__init__(w=w, h=h, **kwargs)


class DocumentAttributeAnimated(Entity):
    pass


class DocumentAttributeSticker(Entity):
    def __init__(self, alt="", stickerset=None, **kwargs):
        super().__init__(alt=alt, stickerset=stickerset, **kwargs)


class DocumentAttributeHasStickers(Entity):
    pass


class DocumentAttributeCustomEmoji(Entity):
    def __init__(self, alt="", stickerset=None, free=False, **kwargs):
        super().__init__(alt=alt, stickerset=stickerset, free=bool(free), **kwargs)


class InputMediaUploadedDocument(Entity):
    def __init__(self, file=None, mime_type="application/octet-stream", attributes=None, caption=None, **kwargs):
        super().__init__(file=file, mime_type=mime_type, attributes=list(attributes or []), caption=caption, **kwargs)


class InputMediaUploadedPhoto(Entity):
    def __init__(self, file=None, caption=None, **kwargs):
        super().__init__(file=file, caption=caption, **kwargs)


class InputMediaDocument(Entity):
    def __init__(self, id=None, access_hash=None, **kwargs):
        super().__init__(id=id, access_hash=access_hash, **kwargs)


class InputMediaPhoto(Entity):
    def __init__(self, id=None, access_hash=None, **kwargs):
        super().__init__(id=id, access_hash=access_hash, **kwargs)


class Document(Entity):
    pass


class Photo(Entity):
    pass


class MessageMediaDocument(Entity):
    pass


class MessageMediaPhoto(Entity):
    pass


class MessageMediaWebPage(Entity):
    pass


class ReplyInlineMarkup(Entity):
    pass


class KeyboardButtonRow(Entity):
    def __init__(self, buttons=None, **kwargs):
        super().__init__(buttons=list(buttons or []), **kwargs)


class KeyboardButtonCallback(Entity):
    def __init__(self, text="", data=None, **kwargs):
        super().__init__(text=text, data=data, **kwargs)


class KeyboardButtonUrl(Entity):
    def __init__(self, text="", url="", **kwargs):
        super().__init__(text=text, url=url, **kwargs)


class KeyboardButtonSwitchInline(Entity):
    def __init__(self, text="", query="", **kwargs):
        super().__init__(text=text, query=query, **kwargs)


class MessageEntityBold(Entity):
    pass


class MessageEntityItalic(Entity):
    pass


class MessageEntityCode(Entity):
    pass


class MessageEntityPre(Entity):
    pass


class MessageEntityTextUrl(Entity):
    pass


class MessageEntityUrl(Entity):
    pass


def __getattr__(name):
    if name.startswith("__"):
        raise AttributeError(name)
    cls = type(name, (Entity,), {"__module__": __name__})
    globals()[name] = cls
    return cls
