from .. import types


class ResolveUsernameRequest(types.Request):
    def __init__(self, username=""):
        super().__init__("contacts.ResolveUsername", username=str(username or ""))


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
            super().__init__(f"contacts.{method}", **payload)

    _Request.__name__ = name
    globals()[name] = _Request
    return _Request