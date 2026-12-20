from ...functions.channels import *  # noqa: F401,F403
from ...functions import channels as _base


def __getattr__(name):
    return _base.__getattr__(name)
