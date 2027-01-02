#!/usr/bin/env python3
"""Inject actual QEMU q35 input events; assert the guest's i8042 byte decoder.

QMP is host test control only. No serial input or host guest-service shim.
The existing ordinary boot smoke remains a separate required step.
"""
import argparse
import json
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time


class Qmp:
    def __init__(self, proc):
        self.proc = proc
        self.buffer = bytearray()

    def read(self, deadline):
        while b"\n" not in self.buffer:
            remain = deadline - time.monotonic()
            if remain <= 0 or not select.select([self.proc.stdout], [], [], remain)[0]:
                raise TimeoutError("QMP response timeout")
            chunk = os.read(self.proc.stdout.fileno(), 4096)
            if not chunk:
                raise RuntimeError("QMP closed before reply")
            self.buffer.extend(chunk)
            if len(self.buffer) > 64 * 1024:
                raise RuntimeError("oversize QMP response")
        line, _, rest = self.buffer.partition(b"\n")
        self.buffer[:] = rest
        return json.loads(line)

    def command(self, command, args=None):
        request = {"execute": command, "id": command}
        if args is not None:
            request["arguments"] = args
        self.proc.stdin.write(json.dumps(request).encode() + b"\n")
        self.proc.stdin.flush()
        deadline = time.monotonic() + 10
        while True:
            reply = self.read(deadline)
            if reply.get("id") == command:
                if "error" in reply:
                    raise RuntimeError(f"QMP {command}: {reply['error']}")
                if "return" not in reply:
                    raise RuntimeError(f"QMP {command}: missing return")
                return reply["return"]


def wait_serial(proc, log, marker, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        data = log.read_bytes() if log.exists() else b""
        if marker in data:
            return
        if b"x86-64 i8042: native input witness failed:" in data:
            raise RuntimeError("guest rejected input while awaiting success")
        if proc.poll() is not None:
            raise RuntimeError(f"QEMU exited before {marker!r}")
        if len(data) > 2 * 1024 * 1024:
            raise RuntimeError("oversize boot log")
        time.sleep(0.015)
    raise TimeoutError(f"guest did not report {marker!r}")


def run(kernel, reject_wrong=False, reject_pointer=False):
    with tempfile.TemporaryDirectory() as tmp:
        log, err = Path(tmp) / "serial.log", Path(tmp) / "qemu.err"
        with err.open("wb") as err_out:
            proc = subprocess.Popen([
                "qemu-system-x86_64", "-M", "q35", "-cpu",
                "qemu64,pdpe1gb,xsaveopt,fsgsbase,apic,msr", "-smp", "2", "-m", "1024",
                "-nic", "none", "-display", "none", "-monitor", "none", "-no-reboot",
                "-serial", f"file:{log}", "-qmp", "stdio", "-kernel", str(kernel),
            ], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err_out)
            try:
                qmp = Qmp(proc)
                greeting = qmp.read(time.monotonic() + 10)
                if "QMP" not in greeting:
                    raise RuntimeError("missing QMP greeting")
                qmp.command("qmp_capabilities")
                wait_serial(proc, log, b"x86-64 i8042: keyboard ready, translated set 1, polling")
                if reject_wrong:
                    qmp.command("input-send-event", {"events": [{"type": "key", "data": {
                        "down": True, "key": {"type": "qcode", "data": "b"},
                    }}]})
                    wait_serial(proc, log, b"x86-64 i8042: native input witness failed: UnexpectedEvent")
                    data = log.read_bytes()
                    if b"native make/break + extended key witness ok" in data:
                        raise RuntimeError("negative input produced a success marker")
                    print("verified unexpected actual i8042 key is rejected")
                    return
                # Wait after every actual hardware event so input cannot be
                # accidentally collapsed into a simultaneous/missing event.
                for qcode, key in [("a", "A"), ("shift", "LeftShift"), ("up", "Up")]:
                    for down, transition in [(True, "Press"), (False, "Release")]:
                        qmp.command("input-send-event", {"events": [{"type": "key", "data": {
                            "down": down, "key": {"type": "qcode", "data": qcode},
                        }}]})
                        wait_serial(proc, log, f"x86-64 i8042: KeyEvent {{ key: {key}, transition: {transition} }}".encode())
                wait_serial(proc, log, b"x86-64 i8042: native make/break + extended key witness ok")
                wait_serial(proc, log, b"x86-64 i8042: pointer ready, standard 3-byte streaming, polling")
                if reject_pointer:
                    qmp.command("input-send-event", {"events": [{"type": "rel", "data": {"axis": "x", "value": 4}}]})
                    wait_serial(proc, log, b"x86-64 i8042: native input witness failed: UnexpectedPointerEvent")
                    if b"native pointer motion + button witness ok" in log.read_bytes():
                        raise RuntimeError("negative pointer input produced a success marker")
                    print("verified unexpected actual i8042 pointer delta is rejected")
                    return
                pointer_events = [
                    ({"type": "rel", "data": {"axis": "x", "value": 5}}, 5, 0, False),
                    ({"type": "rel", "data": {"axis": "y", "value": 3}}, 0, 3, False),
                    ({"type": "rel", "data": {"axis": "x", "value": -7}}, -7, 0, False),
                    ({"type": "rel", "data": {"axis": "y", "value": -2}}, 0, -2, False),
                    ({"type": "btn", "data": {"button": "left", "down": True}}, 0, 0, True),
                    ({"type": "btn", "data": {"button": "left", "down": False}}, 0, 0, False),
                ]
                # Avoid false positives for repeated coordinates: each complete
                # marker includes the actual delta and physical button state.
                for event, dx, dy, left in pointer_events:
                    qmp.command("input-send-event", {"events": [event]})
                    marker = f"x86-64 i8042: PointerEvent {{ dx: {dx}, dy: {dy}, buttons: Buttons {{ left: {str(left).lower()}, right: false, middle: false }} }}"
                    wait_serial(proc, log, marker.encode())
                wait_serial(proc, log, b"x86-64 i8042: native pointer motion + button witness ok")
                wait_serial(proc, log, b"x86-64 userspace: resumed original kernel context")
                for line in log.read_text(errors="replace").splitlines():
                    if line.startswith("x86-64 i8042:"):
                        print(line)
                print("verified actual i8042 keyboard and pointer events and guest boot continuation")
            except BaseException:
                print(log.read_text(errors="replace")[-6000:] if log.exists() else "no guest serial output")
                print(err.read_text(errors="replace")[-2000:])
                raise
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", type=Path, required=True)
    kernel = parser.parse_args().kernel
    run(kernel)
    run(kernel, reject_wrong=True)
    run(kernel, reject_pointer=True)
