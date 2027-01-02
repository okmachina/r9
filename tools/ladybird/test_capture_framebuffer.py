"""Unit-test capture validation only; synthetic PPM bytes are not evidence."""
import struct
import unittest
import zlib
from capture_framebuffer import WIDTH, HEIGHT, parse_scanout, encode_png


def expected_fixture():
    # Independent row construction, separate from rgb_at.
    edge = bytes(3 * WIDTH)
    black = bytes(3 * 4)
    half = WIDTH // 2 - 4
    top = (black + bytes((248, 0, 0)) * 36 + bytes((128, 0, 0)) * 40
           + bytes((64, 0, 0)) * 40 + bytes(3 * 40) + bytes((0, 252, 0)) * half + black)
    bottom = black + bytes((0, 0, 248)) * half + bytes((248, 252, 248)) * half + black
    return edge * 4 + top * (HEIGHT // 2 - 4) + bottom * (HEIGHT // 2 - 4) + edge * 4


class TestCapture(unittest.TestCase):
    def setUp(self):
        self.rgb = expected_fixture()
        self.ppm = f"P6\n{WIDTH} {HEIGHT}\n255\n".encode() + self.rgb

    def test_exact_capture(self):
        self.assertEqual(parse_scanout(self.ppm), self.rgb)

    def test_reject_mutations(self):
        corrupted = bytearray(self.ppm)
        corrupted[-1] = 1
        for candidate in (bytes(corrupted), self.ppm[:-1], self.ppm + b"x",
                          self.ppm.replace(b"P6", b"P3", 1)):
            with self.assertRaises(ValueError):
                parse_scanout(candidate)

    def test_surface_scene_distinct_and_rejects_mutations(self):
        edge = bytes(3 * WIDTH)
        black = bytes(3 * 4)
        top = black + bytes((0, 252, 0)) * 156 + bytes((128, 0, 0)) * 156 + black
        bottom = black + bytes((0, 0, 248)) * 156 + bytes((248, 252, 248)) * 156 + black
        rgb = edge * 4 + top * 116 + bottom * 116 + edge * 4
        ppm = f"P6\n{WIDTH} {HEIGHT}\n255\n".encode() + rgb
        self.assertEqual(parse_scanout(ppm, "surface"), rgb)
        with self.assertRaises(ValueError):
            parse_scanout(self.ppm, "surface")
        with self.assertRaises(ValueError):
            parse_scanout(ppm, "kernel")
        with self.assertRaises(ValueError):
            parse_scanout(ppm[:-1] + b"x", "surface")

    def test_png_preserves_captured_pixels(self):
        png = encode_png(self.rgb)
        self.assertEqual(png[:8], b"\x89PNG\r\n\x1a\n")
        offset = 8
        compressed = bytearray()
        while offset < len(png):
            length = struct.unpack(">I", png[offset:offset+4])[0]
            kind = png[offset+4:offset+8]
            data = png[offset+8:offset+8+length]
            crc = struct.unpack(">I", png[offset+8+length:offset+12+length])[0]
            self.assertEqual(zlib.crc32(kind+data) & 0xffffffff, crc)
            if kind == b"IHDR":
                self.assertEqual(struct.unpack(">IIBBBBB", data), (WIDTH, HEIGHT, 8, 2, 0, 0, 0))
            elif kind == b"IDAT":
                compressed.extend(data)
            elif kind == b"IEND":
                self.assertEqual(length, 0)
                self.assertEqual(offset+12, len(png))
            offset += 12+length
        raw = zlib.decompress(compressed)
        stride = WIDTH * 3
        self.assertEqual(len(raw), HEIGHT*(stride+1))
        self.assertTrue(all(raw[y*(stride+1)] == 0 for y in range(HEIGHT)))
        self.assertEqual(b"".join(raw[y*(stride+1)+1:(y+1)*(stride+1)] for y in range(HEIGHT)), self.rgb)


if __name__ == "__main__":
    unittest.main()
