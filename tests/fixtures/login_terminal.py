"""Drive only local test doubles on a fresh terminal, no real accounts or models."""
import fcntl
import json
import os
import pty
import select
import struct
import subprocess
import sys
import termios
import time

actions = json.loads(sys.argv[1])
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 120, 0, 0))
child = subprocess.Popen(sys.argv[2:], stdin=slave, stdout=slave, stderr=slave,
                         start_new_session=True, close_fds=True)
os.close(slave)
buffer = b""
end = time.monotonic() + 30
try:
    while time.monotonic() < end:
        if not select.select([master], [], [], 0.1)[0]:
            if child.poll() is not None:
                break
            continue
        try:
            part = os.read(master, 65536)
        except OSError:
            break
        if not part:
            break
        sys.stdout.buffer.write(part)
        buffer += part
        if actions and actions[0][0].encode() in buffer:
            _, answer = actions.pop(0)
            os.write(master, answer.encode())
            buffer = b""
    if actions:
        raise RuntimeError("terminal never reached " + actions[0][0])
    sys.exit(child.wait(timeout=5))
finally:
    if child.poll() is None:
        child.kill()
        child.wait()
    os.close(master)
