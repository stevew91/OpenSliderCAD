"""Writes app.res: the program's icon, version and manifest in the form the
Windows linker takes, so that building needs no resource compiler.
Run it only after changing the icon or the version."""
import struct, pathlib

HERE = pathlib.Path(__file__).parent
VERSION = (0, 1, 0, 0)

def pad(b):
    return b + b"\0" * (-len(b) % 4)

def entry(kind, name, data, lang=0x0409):
    head = struct.pack("<HHHH", 0xFFFF, kind, 0xFFFF, name) + struct.pack("<IHHII", 0, 0x1030, lang, 0, 0)
    return struct.pack("<II", len(data), len(head) + 8) + head + pad(data)

out = struct.pack("<II", 0, 32) + struct.pack("<HHHH", 0xFFFF, 0, 0xFFFF, 0) + bytes(16)

ico = (HERE.parent / "icon" / "icon.ico").read_bytes()
count = struct.unpack_from("<H", ico, 4)[0]
group = struct.pack("<HHH", 0, 1, count)
for i in range(count):
    w, h, colors, zero, planes, bits, size, offset = struct.unpack_from("<BBBBHHII", ico, 6 + 16 * i)
    out += entry(3, i + 1, ico[offset:offset + size])
    group += struct.pack("<BBBBHHIH", w, h, colors, zero, planes or 1, bits or 32, size, i + 1)
out += entry(14, 1, group)

def text(s):
    return s.encode("utf-16-le") + b"\0\0"

def block(key, value=b"", children=b"", is_text=False):
    length = len(value) // 2 if is_text else len(value)
    body = pad(b"\0" * 6 + text(key))[6:] + value
    if children:
        body = pad(b"\0" * 6 + body)[6:] + children
    return struct.pack("<HHH", len(body) + 6, length, int(is_text)) + body

def joined(blocks):
    return b"".join(pad(b) for b in blocks)

a, b, c, d = VERSION
number = f"{a}.{b}.{c}"
fixed = struct.pack("<13I", 0xFEEF04BD, 0x10000, a << 16 | b, c << 16 | d, a << 16 | b, c << 16 | d, 0x3F, 0, 0x40004, 1, 0, 0, 0)
strings = joined(block(k, text(v), is_text=True) for k, v in {
    "FileDescription": "Open Slider CAD",
    "FileVersion": number,
    "InternalName": "OpenSliderCAD",
    "OriginalFilename": "OpenSliderCAD.exe",
    "ProductName": "Open Slider CAD",
    "ProductVersion": number,
}.items())
info = joined([
    block("StringFileInfo", children=block("040904B0", children=strings, is_text=True), is_text=True),
    block("VarFileInfo", children=block("Translation", struct.pack("<HH", 0x0409, 0x04B0)), is_text=True),
])
out += entry(16, 1, block("VS_VERSION_INFO", fixed, info))
out += entry(24, 1, (HERE / "app.manifest").read_bytes())
(HERE / "app.res").write_bytes(out)
