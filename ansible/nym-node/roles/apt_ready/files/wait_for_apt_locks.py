#!/usr/bin/python3
"""Wait until no other process holds the apt and dpkg locks.

apt and dpkg take these locks with fcntl (POSIX record locks). A lock this script can take
and release at once is free; a lock it cannot take is held by another process.

Usage: wait_for_apt_locks.py <timeout seconds>
Prints "free" or "waited <seconds>" and exits 0, or names the held locks and exits 1.
"""
import fcntl
import os
import sys
import time

LOCKS = (
    "/var/lib/dpkg/lock-frontend",
    "/var/lib/dpkg/lock",
    "/var/lib/apt/lists/lock",
    "/var/cache/apt/archives/lock",
)


def held(path):
    try:
        fd = os.open(path, os.O_RDWR)
    except FileNotFoundError:
        return False
    try:
        fcntl.lockf(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        return True
    else:
        fcntl.lockf(fd, fcntl.LOCK_UN)
        return False
    finally:
        os.close(fd)


def main():
    timeout = int(sys.argv[1]) if len(sys.argv) > 1 else 1800
    start = time.monotonic()
    while True:
        busy = [path for path in LOCKS if held(path)]
        if not busy:
            waited = int(time.monotonic() - start)
            print("waited %d" % waited if waited else "free")
            return 0
        if time.monotonic() - start >= timeout:
            print("still held after %d seconds: %s" % (timeout, ", ".join(busy)))
            return 1
        time.sleep(5)


sys.exit(main())
