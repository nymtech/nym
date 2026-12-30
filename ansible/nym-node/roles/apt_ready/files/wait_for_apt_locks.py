#!/usr/bin/python3
"""Wait until no other process holds the apt and dpkg locks.

apt and dpkg take these locks with fcntl (POSIX record locks). A lock this script can take
and release at once is free; a lock it cannot take is held by another process.

Usage: wait_for_apt_locks.py <timeout seconds>
Prints "free" or "waited <seconds>" and exits 0, or names the held locks and the processes
that hold them and exits 1. An "apt-get update" older than an hour hangs, so it is not waited for.
"""
import fcntl
import os
import struct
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


def holder(path):
    """Return (pid, age in seconds, command line) of the process that holds the lock."""
    try:
        with open(path, "rb") as lock:
            query = struct.pack("hhqqi4x", fcntl.F_WRLCK, os.SEEK_SET, 0, 0, 0)
            pid = struct.unpack("hhqqi4x", fcntl.fcntl(lock, fcntl.F_GETLK, query))[4]
        with open("/proc/%d/cmdline" % pid) as cmdline:
            command = cmdline.read().replace("\0", " ").strip()
        with open("/proc/%d/stat" % pid) as stat, open("/proc/uptime") as uptime:
            started = int(stat.read().rsplit(")", 1)[1].split()[19]) / os.sysconf("SC_CLK_TCK")
            return pid, int(float(uptime.read().split()[0]) - started), command
    except (OSError, ValueError, IndexError):
        return None


def stop_command(pid):
    """Return the command that stops the process: its service when apt-daily started it."""
    try:
        with open("/proc/%d/cgroup" % pid) as cgroup:
            if "/apt-daily.service" in cgroup.read():
                return "systemctl stop apt-daily.service"
    except OSError:
        pass
    return "kill %d" % pid


def main():
    timeout = int(sys.argv[1]) if len(sys.argv) > 1 else 1800
    start = time.monotonic()
    while True:
        busy = [path for path in LOCKS if held(path)]
        if not busy:
            waited = int(time.monotonic() - start)
            print("waited %d" % waited if waited else "free")
            return 0
        waited = int(time.monotonic() - start)
        holders = {found for found in map(holder, busy) if found}
        hanging = [pid for pid, age, command in holders
                   if age > 3600 and "apt-get" in command and command.endswith(" update")]
        if waited >= timeout or hanging:
            print("still held after %d seconds: %s" % (waited, ", ".join(busy)))
            for pid, age, command in sorted(holders):
                print("held by PID %d, running for %d h %d min: %s" % (pid, age // 3600, age % 3600 // 60, command))
            for command in sorted(set(map(stop_command, hanging))):
                print("this apt-get update hangs. Stop it on the node and run the playbook again: %s" % command)
            return 1
        time.sleep(5)


sys.exit(main())
