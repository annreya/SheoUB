"""Config validators compatible with Heroku modules (Rust mirror in hetor)."""

import re as _re


class ValidationError(Exception):
    pass


def _doc(value):
    if isinstance(value, dict):
        return value
    if value is None:
        return {}
    return {"en": str(value), "ru": str(value)}


class Validator:
    def __init__(self, validator=None, doc=None, _internal_id=None):
        self.validate = validator if validator is not None else (lambda value: value)
        self.doc = _doc(doc)
        self.internal_id = _internal_id

    @property
    def ui_options(self):
        return {"kind": self.internal_id or "String"}

    def describe(self, lang="ru"):
        doc = self.doc or {}
        if isinstance(doc, str):
            return doc
        return (
            doc.get(lang)
            or doc.get("en")
            or next((v for v in doc.values() if isinstance(v, str) and v), "")
        )


class Boolean(Validator):
    _TRUE = frozenset(("True", "true", "1", 1, True, "yes", "Yes", "on", "On", "y", "Y"))
    _FALSE = frozenset(("False", "false", "0", 0, False, "no", "No", "off", "Off", "n", "N"))

    def __init__(self):
        super().__init__(self._validate, "Any logical value to be passed", "Boolean")

    @staticmethod
    def _validate(value, /):
        try:
            if value in Boolean._TRUE:
                return True
            if value in Boolean._FALSE:
                return False
        except TypeError:
            pass
        raise ValidationError(f"Invalid boolean value: {value}")


class Integer(Validator):
    def __init__(self, digits=None, minimum=None, maximum=None):
        self._digits = digits
        self._minimum = minimum
        self._maximum = maximum

        def check(value, /):
            try:
                parsed = int(str(value).strip())
            except Exception:
                raise ValidationError(f"Value '{value}' is not an integer")
            if minimum is not None and parsed < minimum:
                raise ValidationError(f"Value must be at least {minimum}")
            if maximum is not None and parsed > maximum:
                raise ValidationError(f"Value must be at most {maximum}")
            if digits is not None and len(str(parsed)) != digits:
                raise ValidationError(f"Value must have exactly {digits} digits")
            return parsed

        super().__init__(check, "Integer", "Integer")

    @property
    def ui_options(self):
        return {
            "kind": "Integer",
            "minimum": self._minimum,
            "maximum": self._maximum,
            "digits": self._digits,
        }


class Float(Validator):
    def __init__(self, minimum=None, maximum=None):
        def check(value, /):
            try:
                parsed = float(str(value).strip().replace(",", "."))
            except Exception:
                raise ValidationError(f"Value '{value}' is not a number")
            if minimum is not None and parsed < minimum:
                raise ValidationError(f"Value must be at least {minimum}")
            if maximum is not None and parsed > maximum:
                raise ValidationError(f"Value must be at most {maximum}")
            return parsed

        self._minimum = minimum
        self._maximum = maximum
        super().__init__(check, "Float", "Float")

    @property
    def ui_options(self):
        return {"kind": "Float", "minimum": self._minimum, "maximum": self._maximum}


class Choice(Validator):
    def __init__(self, possible_values, /):
        self.possible_values = list(possible_values)

        def check(value, /):
            if value in self.possible_values:
                return value
            for possible in self.possible_values:
                if str(possible) == str(value):
                    return possible
            possible_text = " / ".join(map(str, self.possible_values))
            raise ValidationError(f"Value must be one of: {possible_text}")

        super().__init__(check, "Allowed values", "Choice")

    @property
    def ui_options(self):
        return {"kind": "Choice", "choices": list(self.possible_values)}


class MultiChoice(Validator):
    def __init__(self, possible_values, /):
        self.possible_values = list(possible_values)

        def check(value, /):
            if not isinstance(value, (list, tuple)):
                value = [value]
            out = []
            for item in list(value):
                if item in self.possible_values:
                    out.append(item)
                    continue
                matches = [p for p in self.possible_values if str(p) == str(item)]
                if not matches:
                    possible_text = " / ".join(map(str, self.possible_values))
                    raise ValidationError(
                        f"Value '{item}' must be one of: {possible_text}"
                    )
                out.append(matches[0])
            result = []
            for item in out:
                if item not in result:
                    result.append(item)
            return result

        super().__init__(check, "Multiple allowed values", "MultiChoice")

    @property
    def ui_options(self):
        return {"kind": "MultiChoice", "choices": list(self.possible_values)}


class Series(Validator):
    def __init__(self, validator=None, min_len=None, max_len=None, fixed_len=None):
        self._validator = validator

        def check(value, /):
            if not isinstance(value, (list, tuple, set)):
                value = str(value).split(",")
            value = [str(item).strip() if isinstance(item, str) else item for item in value]
            value = [item for item in value if item not in ("", None)]
            if validator is not None:
                converted = []
                for item in value:
                    converted.append(validator.validate(item))
                value = converted
            if fixed_len is not None and len(value) != fixed_len:
                raise ValidationError(f"Exactly {fixed_len} items expected")
            if min_len is not None and len(value) < min_len:
                raise ValidationError(f"At least {min_len} items expected")
            if max_len is not None and len(value) > max_len:
                raise ValidationError(f"At most {max_len} items expected")
            return list(value)

        super().__init__(check, "List of values", "Series")

    @property
    def ui_options(self):
        inner = getattr(self._validator, "internal_id", None) if self._validator else None
        return {"kind": "Series", "inner_kind": inner}


class Link(Validator):
    def __init__(self):
        def check(value, /):
            text = str(value)
            if not text.startswith(("http://", "https://", "t.me/")):
                raise ValidationError(f"Invalid URL: {value}")
            return value

        super().__init__(check, "A valid URL", "Link")


class String(Validator):
    def __init__(self, length=None, min_len=None, max_len=None):
        def check(value, /):
            text = str(value)
            if length is not None and len(text) != length:
                raise ValidationError(f"String length must be exactly {length}")
            if min_len is not None and len(text) < min_len:
                raise ValidationError(f"String length must be at least {min_len}")
            if max_len is not None and len(text) > max_len:
                raise ValidationError(f"String length must be at most {max_len}")
            return text

        super().__init__(check, "String", "String")


class RegExp(Validator):
    def __init__(self, regex, flags=None, description=None):
        flags = flags or 0
        try:
            _re.compile(regex, flags=flags)
        except _re.error as exc:
            raise Exception(f"{regex} is not a valid regex") from exc

        def check(value, /):
            if not _re.match(regex, str(value), flags=flags):
                raise ValidationError(f"Value does not match pattern {regex}")
            return str(value)

        super().__init__(check, description or f"Regular expression: {regex}", "RegExp")


class TelegramID(Validator):
    def __init__(self):
        def check(value, /):
            try:
                parsed = int(str(value).strip())
            except Exception:
                raise ValidationError(f"Value '{value}' is not a Telegram ID")
            if str(parsed).startswith("-100"):
                parsed = int(str(parsed)[4:])
            if parsed < 0 or parsed > 2**64 - 1:
                raise ValidationError(f"Value '{value}' is not a Telegram ID")
            return parsed

        super().__init__(check, "Telegram ID", "TelegramID")


class Union(Validator):
    def __init__(self, *validators):
        inner = list(validators)

        def check(value, /):
            for validator in inner:
                try:
                    return validator.validate(value)
                except ValidationError:
                    pass
            raise ValidationError(f"Value '{value}' is not allowed")

        super().__init__(check, "Union of values", "Union")


class NoneType(Validator):
    def __init__(self):
        def check(value, /):
            if value:
                raise ValidationError("Value must be empty")
            return None

        super().__init__(check, "Empty value", "NoneType")


class Hidden(Validator):
    def __init__(self, validator=None):
        self.inner = validator or String()

        def check(value, /):
            return self.inner.validate(value)

        super().__init__(check, getattr(self.inner, "doc", None), "Hidden")

    @property
    def ui_options(self):
        options = dict(getattr(self.inner, "ui_options", {}) or {})
        options["hidden"] = True
        return options


class Emoji(Validator):
    def __init__(self, length=None, min_len=None, max_len=None):
        def check(value, /):
            text = str(value)
            count = len(text)
            if length is not None and count != length:
                raise ValidationError(f"Exactly {length} emoji expected")
            if min_len is not None and count < min_len:
                raise ValidationError(f"At least {min_len} emoji expected")
            if max_len is not None and count > max_len:
                raise ValidationError(f"At most {max_len} emoji expected")
            return text

        super().__init__(check, "Emoji", "Emoji")


class EntityLike(RegExp):
    def __init__(self):
        super().__init__(
            regex=r"^(?:-?\d+|(?:@|https?://t\.me/)?(?:[a-zA-Z0-9_]{5,32}|[a-zA-Z0-9_]{1,32}\?[a-zA-Z0-9_]{1,32}))$",
            description="Username, ID or link",
        )


class RandomLinkList(list):
    pass


class RandomLink(Series):
    pass


def __getattr__(name):
    if name.startswith("__"):
        raise AttributeError(name)
    cls = type(
        name,
        (Validator,),
        {
            "__init__": lambda self, *args, **kwargs: Validator.__init__(
                self, lambda value: value, name, name
            ),
        },
    )
    globals()[name] = cls
    return cls
