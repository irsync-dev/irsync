"""Types into an interactive shell on a terminal of its own, for
tests/press_tab.rs: python3 press_tab.py OUT TYPED SHELL [ARG...]

Waits for the prompt "READY>", types TYPED and Enter, and waits for the file
OUT, which the irsync stand-in writes. Exits 1, with what the terminal
showed, when OUT does not come."""
import os
import pty
import select
import sys
import time

out, typed, argv = sys.argv[1], sys.argv[2], sys.argv[3:]
pid, tty = pty.fork()
if pid == 0:
    os.execvp(argv[0], argv)
shown = b""
sent = False
deadline = time.monotonic() + 30
while not os.path.exists(out) and time.monotonic() < deadline:
    if not select.select([tty], [], [], 0.05)[0]:
        continue
    try:
        new = os.read(tty, 65536)
    except OSError:
        break
    shown += new
    # fish asks the terminal what it is, and waits for the answer.
    if b"\x1b[c" in new or b"\x1b[0c" in new:
        os.write(tty, b"\x1b[?62c")
    if not sent and b"READY>" in shown:
        os.write(tty, typed.encode() + b"\r")
        sent = True
os.kill(pid, 9)
# First: on macOS a process with output left on its terminal does not end.
os.close(tty)
os.waitpid(pid, 0)
if not os.path.exists(out):
    sys.exit(f"no answer from {argv[0]}; the terminal showed {shown!r}")
