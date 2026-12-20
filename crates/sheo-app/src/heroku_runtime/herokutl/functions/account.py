from .. import types


class CheckUsernameRequest(types.Request):
    def __init__(self, username=""):
        super().__init__("account.CheckUsername", username=str(username or ""))
