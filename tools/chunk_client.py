import socket
import struct
import time
import uuid
import zlib

PROTOCOL = 777
VERSION = "26.3"
PLAY = {0x32: "login", 0x60: "center", 0x61: "radius", 0x71: "simulation", 0x2E: "chunk", 0x26: "forget",
        0x0C: "batch_start", 0x0B: "batch_end", 0x49: "position", 0x27: "game_event", 0x2D: "keep_alive",
        0x3E: "ping", 0x20: "disconnect", 0x08: "block_update", 0x56: "section_update", 0x54: "respawn"}


def varint(value):
    value &= 0xFFFFFFFF
    out = bytearray()
    while value > 127:
        out.append(value & 127 | 128)
        value >>= 7
    out.append(value)
    return bytes(out)


def read_varint(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 127) << shift
        shift += 7
        if byte < 128:
            return (value - (1 << 32) if value >> 31 else value), at


def text(value):
    raw = value.encode()
    return varint(len(raw)) + raw


def information(distance):
    return (text("fr_fr") + struct.pack(">b", distance) + varint(0) + b"\x01\x7f" + varint(1) + b"\x00\x01"
            + varint(0))


class Client:
    def __init__(self, port, name, distance=10, rate=25.0, moves=True):
        self.link = socket.create_connection(("127.0.0.1", port))
        self.link.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.data = bytearray()
        self.threshold = None
        self.rate = rate
        self.answers = True
        self.confirms = True
        self.events = []
        self.at = None
        self.closed = False
        self.start = time.monotonic()
        self.send(0, varint(PROTOCOL) + text("127.0.0.1") + struct.pack(">H", port) + varint(2))
        self.send(0, text(name) + uuid.uuid4().bytes)
        self.log_in()
        self.configure(distance)

    def send(self, packet, body=b""):
        raw = varint(packet) + body
        if self.threshold is not None:
            packed = len(raw) >= self.threshold
            raw = varint(len(raw)) + zlib.compress(raw) if packed else b"\x00" + raw
        self.link.sendall(varint(len(raw)) + raw)

    def receive(self, limit):
        while True:
            try:
                size, start = read_varint(self.data, 0)
            except IndexError:
                size, start = 1 << 30, 0
            if len(self.data) >= start + size:
                raw = bytes(self.data[start:start + size])
                del self.data[:start + size]
                if self.threshold is not None:
                    full, at = read_varint(raw, 0)
                    raw = zlib.decompress(raw[at:]) if full else raw[at:]
                packet, at = read_varint(raw, 0)
                return packet, raw[at:]
            left = limit - time.monotonic()
            if left <= 0:
                return None
            self.link.settimeout(left)
            try:
                block = self.link.recv(1 << 18)
            except (TimeoutError, BlockingIOError):
                return None
            except ConnectionError:
                block = b""
            if not block:
                self.closed = True
                return None
            self.data += block

    def expect(self):
        found = self.receive(time.monotonic() + 60)
        if found is None:
            raise SystemExit("connexion rompue ou muette")
        return found

    def log_in(self):
        while True:
            packet, body = self.expect()
            if packet == 3:
                self.threshold = read_varint(body, 0)[0]
            elif packet == 2:
                return self.send(3)
            else:
                raise SystemExit(f"login refuse: {packet} {body[:200]}")

    def configure(self, distance):
        if distance is not None:
            self.send(0, information(distance))
        while True:
            packet, body = self.expect()
            if packet == 0x0F:
                self.send(7, varint(1) + text("minecraft") + text("core") + text(VERSION))
            elif packet == 4:
                self.send(4, body)
            elif packet == 5:
                self.send(5, body)
            elif packet == 3:
                return self.send(3)
            elif packet == 2:
                raise SystemExit(f"configuration refusee: {body[:200]}")

    def pump(self, seconds, until=None):
        limit = time.monotonic() + seconds
        while (found := self.receive(limit)) is not None:
            name = PLAY.get(found[0])
            if name:
                event = self.handle(name, found[1])
                self.events.append((time.monotonic() - self.start, name, event))
                if until and until(name, event):
                    return True
        return False

    def handle(self, name, body):
        if name == "login":
            at = 5
            worlds, at = read_varint(body, at)
            for _ in range(worlds):
                size, at = read_varint(body, at)
                at += size
            _, at = read_varint(body, at)
            distance, at = read_varint(body, at)
            return [distance, read_varint(body, at)[0]]
        if name == "center":
            x, at = read_varint(body, 0)
            return [x, read_varint(body, at)[0]]
        if name in ("radius", "simulation", "batch_end"):
            if name == "batch_end" and self.answers:
                self.send(0x0B, struct.pack(">f", self.rate))
            return read_varint(body, 0)[0]
        if name == "chunk":
            return list(struct.unpack(">ii", body[:8]))
        if name == "forget":
            packed = struct.unpack(">Q", body)[0]
            return [value - (1 << 32) if value >> 31 else value for value in (packed & 0xFFFFFFFF, packed >> 32)]
        if name == "position":
            ident, at = read_varint(body, 0)
            self.at = list(struct.unpack(">ddd", body[at:at + 24]))
            if self.confirms:
                self.send(0, varint(ident) + body[at:at + 24] + body[at + 48:at + 56])
            return self.at
        if name == "game_event":
            return [body[0], struct.unpack(">f", body[1:5])[0]]
        if name == "keep_alive":
            self.send(0x1C, body)
        if name == "ping":
            self.send(0x2D, body)
        if name == "disconnect":
            return body[:200].hex()
        return len(body)

    def loaded(self):
        self.send(0x2C)

    def move(self, x, y, z):
        self.send(0x1E, struct.pack(">ddd", x, y, z) + b"\x00")
        self.at = [x, y, z]

    def tick_end(self):
        self.send(0x0D)

    def see(self, distance):
        self.send(0x0E, information(distance))

    def close(self):
        self.link.close()
