"""Capture QEMU's actual guest scanout, not a generated or offscreen scene.

The native kernel writes a mailbox-allocated RGB565 framebuffer. QMP
screendump captures the display device itself. Validate every returned PPM
pixel before losslessly encoding those same bytes as PNG. The regular dual
std smoke still independently checks complete guest execution.
"""
import argparse
from pathlib import Path
import json
import os
import select
import struct
import subprocess
import tempfile
import time
import zlib

WIDTH, HEIGHT = 320, 240
MARKER = b"native framebuffer scanout ready: 320x240 RGB565 pitch 640"
SURFACE_MARKER = b"native 9P surface private scanout: 320x240 RGB565 complete frame, invalid writes and teardown ok"


def rgb_at(x, y):
    # Independent expected display colors after RGB565 expansion in QEMU.
    # Accept exactly its 5/6-bit left-shifted values, not an offscreen image.
    if x < 4 or y < 4 or x >= WIDTH - 4 or y >= HEIGHT - 4:
        return (0, 0, 0)
    return (
        ((248, 0, 0), (128, 0, 0), (64, 0, 0), (0, 0, 0))[x // 40] if x < WIDTH // 2 else (0, 252, 0)
    ) if y < HEIGHT // 2 else (
        (0, 0, 248) if x < WIDTH // 2 else (248, 252, 248)
    )


def surface_rgb_at(x, y):
    if x < 4 or y < 4 or x >= WIDTH - 4 or y >= HEIGHT - 4:
        return (0, 0, 0)
    if y < HEIGHT // 2:
        return (0, 252, 0) if x < WIDTH // 2 else (128, 0, 0)
    return (0, 0, 248) if x < WIDTH // 2 else (248, 252, 248)


def parse_scanout(ppm, scene="kernel"):
    # QMP screendump uses a binary P6 PPM with one exact RGB triplet/pixel.
    # Read only a bounded header and fixed-size payload; never create pixels.
    parts = ppm.split(b"\n", 3)
    if parts[:3] != [b"P6", f"{WIDTH} {HEIGHT}".encode(), b"255"]:
        raise ValueError("unexpected QEMU scanout header")
    if len(parts) != 4 or len(parts[3]) != WIDTH * HEIGHT * 3:
        raise ValueError("unexpected QEMU scanout byte count")
    rgb = parts[3]
    oracle = {"kernel": rgb_at, "surface": surface_rgb_at}[scene]
    for y in range(HEIGHT):
        for x in range(WIDTH):
            offset = (y * WIDTH + x) * 3
            if tuple(rgb[offset:offset + 3]) != oracle(x, y):
                raise ValueError(f"scanout pixel {x},{y} differs")
    return rgb


def encode_png(rgb):
    # Lossless PNG of captured PPM RGB bytes, no host rendering.
    def chunk(kind, data):
        return (struct.pack(">I", len(data)) + kind + data
                + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff))
    stride = WIDTH * 3
    rows = b"".join(b"\0" + rgb[y * stride:(y + 1) * stride] for y in range(HEIGHT))
    header = struct.pack(">IIBBBBB", WIDTH, HEIGHT, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


class Qmp:
    def __init__(self, proc):
        self.proc = proc
        self.buffer = bytearray()

    def read(self, deadline):
        while b"\n" not in self.buffer:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([self.proc.stdout], [], [], remaining)[0]:
                raise TimeoutError("QMP response timeout")
            data = os.read(self.proc.stdout.fileno(), 4096)
            if not data:
                raise RuntimeError("QMP closed before reply")
            self.buffer.extend(data)
            if len(self.buffer) > 64 * 1024:
                raise RuntimeError("oversize QMP response")
        line, _, rest = self.buffer.partition(b"\n")
        self.buffer[:] = rest
        return json.loads(line)

    def command(self, name, args=None):
        request = {"execute": name, "id": name}
        if args is not None:
            request["arguments"] = args
        self.proc.stdin.write(json.dumps(request).encode() + b"\n")
        self.proc.stdin.flush()
        deadline = time.monotonic() + 5
        while True:
            response = self.read(deadline)
            if response.get("id") != name:
                continue
            if "error" in response or "return" not in response:
                raise RuntimeError(f"QMP {name} failed: {response}")
            return response["return"]


def capture(kernel, dtb, output, scene="kernel"):
    marker = {"kernel": MARKER, "surface": SURFACE_MARKER}[scene]
    with tempfile.TemporaryDirectory(prefix="r9-scanout-") as tmp:
        root = Path(tmp)
        serial = root / "serial.log"
        ppm = root / "scanout.ppm"
        args = [
            "qemu-system-aarch64", "-M", "raspi4b", "-dtb", str(dtb.resolve()),
            "-display", "none", "-monitor", "none", "-serial", "null",
            "-serial", f"file:{serial}", "-kernel", str(kernel.resolve()),
            "-semihosting-config", "enable=on,target=native", "-qmp", "stdio",
        ]
        with (root / "qemu.stderr").open("wb") as err:
            proc = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err)
            try:
                qmp = Qmp(proc)
                if "QMP" not in qmp.read(time.monotonic() + 5):
                    raise RuntimeError("QMP handshake missing")
                qmp.command("qmp_capabilities")
                deadline = time.monotonic() + 30
                while time.monotonic() < deadline:
                    if proc.poll() is not None:
                        raise RuntimeError("guest exited before live scanout")
                    if serial.exists():
                        if serial.stat().st_size > 4 * 1024 * 1024:
                            raise RuntimeError("serial too large before marker")
                        if marker in serial.read_bytes().splitlines():
                            break
                    time.sleep(.05)
                else:
                    raise TimeoutError("native scanout marker missing")
                qmp.command("screendump", {"filename": str(ppm)})
                if not ppm.is_file() or ppm.stat().st_size > WIDTH * HEIGHT * 3 + 128:
                    raise ValueError("missing/oversize QMP screenshot")
                rgb = parse_scanout(ppm.read_bytes(), scene)
                output.parent.mkdir(parents=True, exist_ok=True)
                output.write_bytes(encode_png(rgb))
            except (OSError, RuntimeError, ValueError):
                if serial.exists():
                    print(serial.read_bytes()[-4000:].decode(errors="replace"))
                print((root / "qemu.stderr").read_bytes()[-4000:].decode(errors="replace"))
                raise
            finally:
                # This *capture-only* boot ends here. We do not report boot
                # success from termination; the ordinary smoke proves it.
                proc.terminate()
                try:
                    proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
        print(f"verified real QEMU scanout {WIDTH}x{HEIGHT}: {output}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", type=Path, required=True)
    parser.add_argument("--dtb", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--scene", choices=("kernel", "surface"), default="kernel")
    args = parser.parse_args()
    args.output.unlink(missing_ok=True)  # no stale successful artifact
    capture(args.kernel, args.dtb, args.output, args.scene)


if __name__ == "__main__":
    main()
