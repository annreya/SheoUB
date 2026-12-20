from .. import types


class ResolveUsernameRequest(types.Request):
    def __init__(self, username=""):
        super().__init__("contacts.ResolveUsername", username=str(username or ""))
