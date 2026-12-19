"""SheoUB host for Heroku (Python) userbot modules.

Reads a single JSON event from stdin, executes the matching module command in the
`heroku` compatibility package and prints a JSON response with recorded actions.
"""

import asyncio
import importlib.util
import inspect
import json
import os
import sys
import traceback

sys.dont_write_bytecode = True
RUNTIME = os.path.dirname(os.path.abspath(__file__))
if RUNTIME not in sys.path:
    sys.path.insert(0, RUNTIME)


def emit(payload):
    sys.stdout.write(json.dumps(payload, ensure_ascii=False))
    sys.stdout.flush()


class ClientStub:
    async def get_entity(self, *args, **kwargs):
        raise RuntimeError("client API is not available in the SheoUB Heroku host yet")

    async def send_message(self, *args, **kwargs):
        raise RuntimeError("client API is not available in the SheoUB Heroku host yet")

    async def get_messages(self, *args, **kwargs):
        raise RuntimeError("client API is not available in the SheoUB Heroku host yet")

    def __call__(self, *args, **kwargs):
        raise RuntimeError("raw TL requests are not supported in the SheoUB Heroku host")


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8") or "{}")
    except Exception as exc:
        emit({"error": f"bad input: {exc}", "actions": []})
        return

    from heroku import loader, types, utils

    ctx = utils._Ctx(data)
    utils.set_context(ctx)

    module_file = data.get("module_file") or ""
    stem = os.path.splitext(os.path.basename(module_file))[0] or "module"
    spec = importlib.util.spec_from_file_location("heroku.modules." + stem, module_file)
    if spec is None or spec.loader is None:
        emit({"error": "cannot load module file", "actions": []})
        return
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    try:
        spec.loader.exec_module(module)
    except Exception as exc:
        detail = "".join(traceback.format_exception_only(type(exc), exc)).strip()
        emit({"error": "import failed: " + detail, "actions": []})
        return

    wanted = (data.get("class_name") or "").strip()
    cls = None
    for value in vars(module).values():
        if isinstance(value, type) and issubclass(value, loader.Module) and value is not loader.Module:
            if not wanted or value.__name__ == wanted:
                cls = value
                break
    if cls is None:
        emit({"error": "module class was not found", "actions": []})
        return

    instance = cls()
    instance._db = dict(data.get("db") or {})
    instance._client = ClientStub()

    invoked = (data.get("command") or "").lower()
    handler = None
    meta = None
    for name in dir(instance):
        try:
            attribute = getattr(instance, name)
        except Exception:
            continue
        info = getattr(attribute, "__sheo_command__", None)
        if not isinstance(info, dict) or not callable(attribute):
            continue
        names = {str(info.get("name") or "").lower()} | {str(a).lower() for a in info.get("aliases") or []}
        if invoked in names:
            handler = attribute
            meta = info
            break
    if handler is None:
        emit({"error": f"command '{invoked}' was not found", "actions": []})
        return

    message = types.Message(data.get("message") or {})
    message.args_raw = data.get("args_raw") or ""
    ctx.message = message

    try:
        result = handler(message)
        if inspect.isawaitable(result):
            asyncio.run(result)
    except Exception as exc:
        traceback.print_exc(file=sys.stderr)
        ctx.actions.append({"type": "send", "text": "⚠️ Ошибка Heroku-модуля: " + str(exc)})

    emit({"actions": ctx.actions, "db": instance._db, "error": None})


if __name__ == "__main__":
    main()
