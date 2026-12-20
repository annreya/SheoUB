"""Telethon-like error classes for Heroku modules running inside SheoUB."""


class RpcError(Exception):
    def __init__(self, message="", *args, **kwargs):
        super().__init__(message)
        self.message = message


class FloodWaitError(RpcError):
    def __init__(self, message="", seconds=0):
        super().__init__(message)
        self.seconds = seconds


class FloodPremiumWaitError(FloodWaitError):
    pass


class SlowModeWaitError(FloodWaitError):
    pass


class UsernameNotOccupiedError(RpcError):
    pass


class UsernameInvalidError(RpcError):
    pass


class UsernamePurchaseAvailableError(RpcError):
    pass


class ChannelsAdminPublicTooMuchError(RpcError):
    pass


class ChatTitleEmptyError(RpcError):
    pass


class ChannelInvalidError(RpcError):
    pass


class ChannelPrivateError(RpcError):
    pass


class ChatForbiddenError(RpcError):
    pass


class ChatWriteForbiddenError(RpcError):
    pass


class UserBannedInChannelError(RpcError):
    pass


class PeerFloodError(RpcError):
    pass


class ChatAdminRequiredError(RpcError):
    pass


class UserPrivacyRestrictedError(RpcError):
    pass


class UserNotMutualContactError(RpcError):
    pass


class UserIdInvalidError(RpcError):
    pass


class UserDeactivatedError(RpcError):
    pass


class AuthKeyError(RpcError):
    pass


class SessionRevokedError(RpcError):
    pass


class UserAlreadyParticipantError(RpcError):
    pass


class MessageIdInvalidError(RpcError):
    pass


class MessageNotModifiedError(RpcError):
    pass


class MessageAuthorRequiredError(RpcError):
    pass


class MessageDeleteForbiddenError(RpcError):
    pass


class MediaCaptionTooLongError(RpcError):
    pass


class ScamDetectionError(RpcError):
    pass


class UsernameOccupiedError(RpcError):
    pass


def __getattr__(name):
    if name.startswith("__"):
        raise AttributeError(name)
    if name.endswith("Error"):
        cls = type(name, (RpcError,), {"__module__": __name__})
        globals()[name] = cls
        return cls
    raise AttributeError(name)