"""The time for the clocks of long-running programs, which otherwise keep the time zone they started with."""

import datetime
import time


def now() -> datetime.datetime:
    time.tzset()
    return datetime.datetime.now()
