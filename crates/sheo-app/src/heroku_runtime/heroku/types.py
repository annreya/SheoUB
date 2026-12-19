"""Message proxy handed to Heroku modules."""

from . import utils


class Entity:
    def __init__(self, **kwargs):
        self.__dict__.update(kwargs)


class Message:
    def __init__(self, data):
        self.id = int(data.get("id") or 0)
        self.chat_id = int(data.get("chat_id") or 0)
        self.sender_id = int(data.get("sender_id") or 0)
        self.text = data.get("text") or ""
        self.raw_text = self.text
        self.args_raw = ""
        self.is_private = bool(data.get("is_private"))
        self.out = True
        self.reply_to_msg_id = data.get("reply_to")
        self.is_reply = self.reply_to_msg_id is not None
        self.is_channel = False
        self.file = None
        self.media = None
        self.entities = None
        self.from_id = self.sender_id
        self.to_id = self.chat_id
        self.chat = Entity(id=self.chat_id, title="")
        self.sender = Entity(id=self.sender_id)

    async def edit(self, text=None, **kwargs):
        if text is not None:
            ctx = utils._ctx()
            if ctx is not None:
                ctx.actions.append({"type": "edit", "text": str(text)})
            self.text = str(text)
        return self

    async def reply(self, text=None, **kwargs):
        return await self.respond(text, **kwargs)

    async def respond(self, text=None, **kwargs):
        if text is not None:
            ctx = utils._ctx()
            if ctx is not None:
                ctx.actions.append({"type": "send", "text": str(text)})
        return self

    async def delete(self):
        ctx = utils._ctx()
        if ctx is not None:
            ctx.actions.append({"type": "delete"})
        return self

    async def get_reply_message(self):
        ctx = utils._ctx()
        return ctx.reply_message if ctx is not None else None

    async def download_media(self, *args, **kwargs):
        return None

    async def forward_to(self, *args, **kwargs):
        return None
