"""Message proxy handed to Heroku modules."""

import asyncio

from . import utils


class Entity:
    def __init__(self, **kwargs):
        self.__dict__.update(kwargs)

    def __getattr__(self, name):
        raise AttributeError(name)


class Message:
    def __init__(self, data):
        self.id = int(data.get("id") or 0)
        self.chat_id = int(data.get("chat_id") or 0)
        self.sender_id = int(data.get("sender_id") or 0)
        self.text = data.get("text") or ""
        self.raw_text = self.text
        self.message = self.text
        self.args_raw = ""
        self.is_private = bool(data.get("is_private"))
        self.out = True
        self.reply_to_msg_id = data.get("reply_to")
        self.is_reply = self.reply_to_msg_id is not None
        self.is_channel = self.chat_id < 0
        self.is_group = self.chat_id < 0
        self.file = None
        self.media = None
        self.document = None
        self.photo = None
        self.entities = None
        self.from_id = self.sender_id
        self.to_id = self.chat_id
        self.chat = Entity(id=self.chat_id, title="")
        self.sender = Entity(id=self.sender_id)
        self._reply_message = None
        reply_data = data.get("reply_message")
        if isinstance(reply_data, dict):
            self._reply_message = Message(reply_data)

    async def edit(self, text=None, **kwargs):
        if text is None:
            return self
        result = await asyncio.to_thread(utils.bridge_call, "edit_message", {"chat_id": self.chat_id, "message_id": self.id, "text": str(text)})
        self.text = str(text)
        self.raw_text = self.text
        self.message = self.text
        if result is not None and getattr(result, "text", None) is not None:
            self.text = str(result.text)
            self.raw_text = self.text
        return self

    async def reply(self, text=None, **kwargs):
        return await self.respond(text, **kwargs)

    async def respond(self, text=None, **kwargs):
        raw = "" if text is None else str(text)
        result = await asyncio.to_thread(utils.bridge_call, "send_message", {"chat_id": self.chat_id, "reply_to": self.id, "text": raw})
        sent = Message(
            {
                "id": int(getattr(result, "id", 0) or 0),
                "chat_id": self.chat_id,
                "sender_id": self.sender_id,
                "text": raw,
                "is_private": self.is_private,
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
        }
        self._reply_message = Message(data)
        return self._reply_message

    async def download_media(self, *args, **kwargs):
        return None

    async def forward_to(self, *args, **kwargs):
        return None
