"""Message proxy handed to Heroku modules."""

import asyncio

from . import utils


class Entity:
    def __init__(self, **kwargs):
        self.__dict__.update(kwargs)

    def __getattr__(self, name):
        raise AttributeError(name)

    def get(self, key, default=None):
        return getattr(self, key, default)

    def __getitem__(self, key):
        return getattr(self, key)

    def __repr__(self):
        fields = ", ".join(f"{k}={v!r}" for k, v in self.__dict__.items())
        return f"Entity({fields})"


class _ReplyHeader(Entity):
    pass


class _Peer(Entity):
    pass


class Message:
    def __init__(self, data):
        if isinstance(data, Message):
            data = data.__dict__.copy()
        data = data or {}
        self.id = int(data.get("id") or 0)
        self.chat_id = int(data.get("chat_id") or 0)
        self.sender_id = int(data.get("sender_id") or 0)
        self.from_id = data.get("from_id", self.sender_id)
        self.to_id = data.get("to_id", self.chat_id)
        self.text = data.get("text") or ""
        self.raw_text = self.text
        self.message = self.text
        self.args_raw = ""
        self.is_private = bool(data.get("is_private", self.chat_id > 0))
        self.out = bool(data.get("out", True))
        self.reply_to_msg_id = data.get("reply_to")
        self.is_reply = self.reply_to_msg_id is not None
        self.is_channel = bool(data.get("is_channel", self.chat_id < 0 and not self.is_private))
        self.is_group = bool(data.get("is_group", self.chat_id < 0 and not self.is_channel))
        self.file = None
        self.media = None
        self.document = None
        self.photo = None
        self.entities = data.get("entities") or []
        self.date = data.get("date")
        self.client = data.get("client")
        self._reply_message = None
        self.reply_to = self._build_reply_header(data.get("reply_to"), data.get("forum_topic"))
        if self.chat_id < 0:
            bare_id = -self.chat_id - 1000000000000 if self.chat_id < -1000000000000 else abs(self.chat_id)
            self.peer_id = _Peer(_="channel", channel_id=bare_id, id=self.chat_id)
        else:
            self.peer_id = _Peer(_="user", user_id=self.chat_id, id=self.chat_id)
        chat_data = data.get("chat")
        if isinstance(chat_data, dict):
            self.chat = Entity(**chat_data)
        else:
            self.chat = Entity(id=self.chat_id, title=data.get("chat_title") or "", _="channel" if self.chat_id < 0 else "user")
        sender_data = data.get("sender")
        if isinstance(sender_data, dict):
            self.sender = Entity(**sender_data)
        else:
            self.sender = Entity(id=self.sender_id)
        document = data.get("document")
        if isinstance(document, dict):
            self.document = Entity(**document)
            self.media = self.document
            self.file = self.document
        media = data.get("media")
        if media is not None and self.media is None:
            self.media = media if not isinstance(media, dict) else Entity(**media)
        if self.file is None:
            self.file = self.media
        reply_data = data.get("reply_message")
        if isinstance(reply_data, dict):
            self._reply_message = Message(reply_data)
            self.reply_to_msg_id = self._reply_message.id
            self.is_reply = True

    def _build_reply_header(self, reply_to, forum_topic=None):
        if reply_to is None:
            return None
        if not isinstance(reply_to, (int, float, str)):
            return reply_to
        try:
            rid = int(reply_to)
        except Exception:
            rid = None
        if not rid:
            return None
        return _ReplyHeader(
            reply_to_msg_id=rid,
            reply_to_top_id=rid if forum_topic else None,
            forum_topic=bool(forum_topic),
        )

    def _get_client(self):
        if self.client is not None:
            return self.client
        ctx = utils._ctx()
        return getattr(ctx, "client", None) if ctx is not None else None

    async def edit(self, text=None, reply_markup=None, **kwargs):
        if text is None:
            text = self.text
        raw = str(text)
        payload = {
            "chat_id": self.chat_id,
            "message_id": self.id,
            "text": raw,
            "buttons": utils.serialize_buttons(reply_markup),
        }
        result = await asyncio.to_thread(utils.bridge_call, "edit_message", payload)
        self.text = raw
        self.raw_text = self.text
        self.message = self.text
        if result is not None and getattr(result, "text", None) is not None:
            self.text = str(result.text)
            self.raw_text = self.text
            self.message = self.text
        return self

    async def reply(self, text=None, **kwargs):
        return await self.respond(text, **kwargs)

    async def respond(self, text=None, reply_markup=None, file=None, **kwargs):
        raw = "" if text is None else str(text)
        client = self._get_client()
        reply_to = kwargs.get("reply_to", self.id)
        if file is not None and client is not None:
            try:
                return await client.send_file(
                    self.chat_id,
                    file,
                    caption=raw,
                    reply_to=reply_to,
                    reply_markup=reply_markup,
                )
            except Exception:
                pass
        payload = {
            "chat_id": self.chat_id,
            "reply_to": reply_to,
            "text": raw,
            "buttons": utils.serialize_buttons(reply_markup),
        }
        result = await asyncio.to_thread(utils.bridge_call, "send_message", payload)
        sent = Message(
            {
                "id": int(getattr(result, "id", 0) or 0),
                "chat_id": self.chat_id,
                "sender_id": self.sender_id,
                "text": raw,
                "is_private": self.is_private,
                "client": client,
            }
        )
        return sent

    async def delete(self):
        await asyncio.to_thread(utils.bridge_call, "delete_message", {"chat_id": self.chat_id, "message_id": self.id})
        return self

    async def get_reply_message(self):
        if self._reply_message is not None:
            return self._reply_message
        if self.reply_to_msg_id is None:
            return None
        result = await asyncio.to_thread(utils.bridge_call, "get_message", {"chat_id": self.chat_id, "message_id": self.reply_to_msg_id})
        if result is None:
            return None
        data = {
            "id": getattr(result, "id", self.reply_to_msg_id),
            "chat_id": self.chat_id,
            "sender_id": getattr(result, "sender_id", 0),
            "text": getattr(result, "text", ""),
            "is_private": self.is_private,
            "client": self._get_client(),
        }
        self._reply_message = Message(data)
        return self._reply_message

    async def get_sender(self):
        if self.sender and getattr(self.sender, "id", 0):
            return self.sender
        client = self._get_client()
        if client is not None and self.sender_id:
            try:
                return await client.get_entity(self.sender_id)
            except Exception:
                return self.sender
        return self.sender

    async def get_chat(self):
        return self.chat

    async def download_media(self, *args, **kwargs):
        client = self._get_client()
        if client is not None and hasattr(client, "download_media"):
            return await client.download_media(self, *args, **kwargs)
        return None

    async def forward_to(self, entity, **kwargs):
        client = self._get_client()
        if client is not None and hasattr(client, "forward_messages"):
            return await client.forward_messages(entity, [self.id], self.chat_id, **kwargs)
        return None

    async def mark_read(self):
        return True

    async def pin(self, notify=False):
        return None

    async def unpin(self):
        return None
