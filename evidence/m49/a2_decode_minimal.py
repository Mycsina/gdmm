#!/usr/bin/env python3
"""Read current save header, equipped records, and skill allocations.

Minimal read-only translation of codeberg.org/alex-ilchukov/gdcx/v2 tag
v2.0.0. It intentionally implements only Header v2, Archive v8 framing,
Block2 v8, Block3 v4/v11, and Block8 v5/v6/v8; other top-level block
bodies are cipher-skipped.
It never writes to an input save.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import struct
from pathlib import Path

MASK = 0xFFFFFFFF
MAGIC = 0x58434447  # 'GDCX' little-endian; upstream magic.go
MAX_BLOCK = 64 * 1024 * 1024
MAX_COUNT = 1_000_000
MAX_STRING = 1 * 1024 * 1024
BLOCK_ORDER = (1, 2, 3, 4, 5, 6, 7, 17, 8, 12, 13, 14, 15, 16, 10)


class DecodeError(ValueError):
    pass


class Reader:
    def __init__(self, data: bytes):
        if len(data) < 4:
            raise DecodeError("missing seed")
        self.data = data
        self.pos = 4
        self.seed = struct.unpack_from("<I", data)[0]
        self.state = (self.seed ^ 0x55555555) & MASK
        self.table = []
        v = self.state
        for _ in range(256):
            v = ((((v >> 1) | (v << 31)) & MASK) * 39916801) & MASK
            self.table.append(v)

    def take(self, n: int) -> bytes:
        if n < 0 or n > MAX_BLOCK or self.pos + n > len(self.data):
            raise DecodeError(f"bounded read failed at {self.pos}: {n} bytes")
        b = self.data[self.pos:self.pos + n]
        self.pos += n
        return b

    def raw_u32(self) -> int:
        return struct.unpack("<I", self.take(4))[0]

    def byte(self) -> int:
        raw = self.take(1)[0]
        value = raw ^ (self.state & 0xFF)
        self.state ^= self.table[raw]
        return value

    def u32(self) -> int:
        raw = self.take(4)
        value = struct.unpack("<I", raw)[0] ^ self.state
        for b in raw:
            self.state ^= self.table[b]
        return value

    def boolean(self) -> bool:
        x = self.byte()
        if x not in (0, 1):
            raise DecodeError(f"invalid bool {x} at {self.pos - 1}")
        return bool(x)

    def string(self) -> str:
        n = self.u32()
        if n > MAX_STRING:
            raise DecodeError(f"string too long: {n}")
        return bytes(self.byte() for _ in range(n)).decode("ascii", "strict")

    def utf16(self) -> str:
        n = self.u32()
        if n > MAX_STRING // 2:
            raise DecodeError(f"UTF-16 string too long: {n}")
        raw = bytes(self.byte() for _ in range(2 * n))
        return raw.decode("utf-16le", "strict")

    def count(self) -> int:
        n = self.u32()
        if n > MAX_COUNT:
            raise DecodeError(f"count too large: {n}")
        return n

    def state_marker(self) -> int:
        marker = self.raw_u32()
        self.state = marker
        return marker

    def begin_block(self, expected_kind: int) -> tuple[int, int, int]:
        kind = self.u32()
        if kind != expected_kind:
            raise DecodeError(f"block kind {kind}, expected {expected_kind}")
        state_after_kind = self.state
        size = self.u32()
        self.state = state_after_kind  # upstream pop.Block restores state after size
        if size > MAX_BLOCK or self.pos + size + 4 > len(self.data):
            raise DecodeError(f"block {kind} length out of bounds: {size}")
        return kind, size, self.pos + size

    def end_block(self, end: int) -> None:
        if self.pos != end:
            raise DecodeError(f"block body has {end - self.pos} unread bytes")
        self.state_marker()  # upstream pop.State consumes the raw state marker

    def skip_block(self, expected_kind: int) -> int:
        _, size, end = self.begin_block(expected_kind)
        raw_body = self.take(size)
        for b in raw_body:
            self.state ^= self.table[b]
        marker = self.state_marker()
        return marker

    def item_v2_name(self) -> str:
        # Upstream item.go Decodev2; consume each schema field to preserve
        # cipher state, returning only the base record name.
        name = self.string()
        for _ in range(4):
            self.string()  # prefix, suffix, crafting bonus, illusion
        self.u32()  # seed
        self.string()  # component
        self.string()  # relic bonus
        self.u32()  # component seed
        self.string()  # augment
        self.u32()  # unknown1
        self.u32()  # augment seed
        self.string()  # ascended
        self.string()  # unknown2
        self.u32()  # completion
        self.u32()  # amount
        self.u32()  # seed rerolls
        self.u32()  # affix rerolls
        return name

    def item_v1_name(self) -> str:
        # Upstream item.go Decodev1.
        name = self.string()
        for _ in range(4):
            self.string()  # prefix, suffix, crafting bonus, illusion
        self.u32()  # seed
        self.string()  # component
        self.string()  # relic bonus
        self.u32()  # component seed
        self.string()  # augment
        self.u32()  # unknown1
        self.u32()  # augment seed
        self.u32()  # completion
        self.u32()  # amount
        return name

    def sack(self, version: int) -> None:
        _, _, end = self.begin_block(0)
        self.boolean()
        for _ in range(self.count()):
            (self.item_v2_name if version == 11 else self.item_v1_name)()
            self.u32()  # x
            self.u32()  # y
        self.end_block(end)

    def equipment(self, version: int) -> str:
        name = (self.item_v2_name if version == 11 else self.item_v1_name)()
        self.boolean()  # attached
        return name

    def block3(self) -> dict:
        _, _, end = self.begin_block(3)
        version = self.u32()
        if version not in (4, 11):
            raise DecodeError(f"unsupported Block3 version {version}")
        present = self.boolean()
        if not present:
            self.end_block(end)
            return {"version": version, "present": False, "equipped": {}}
        sacks_n = self.count()
        if sacks_n > 65536:
            raise DecodeError(f"unreasonable sack count: {sacks_n}")
        self.u32()  # focused sack
        self.u32()  # selected sack
        for _ in range(sacks_n):
            self.sack(version)
        self.byte()  # selected weapon set
        slots = (
            "Head", "Necklace", "Torso", "Legs", "Feet", "Hands",
            "RightRing", "LeftRing", "Waist", "Shoulders", "Medal", "Relic",
        )
        equipped = {slot: self.equipment(version) for slot in slots}
        self.byte()  # weapon set index 1
        equipped["RightHand1"] = self.equipment(version)
        equipped["LeftHand1"] = self.equipment(version)
        self.byte()  # weapon set index 2
        equipped["RightHand2"] = self.equipment(version)
        equipped["LeftHand2"] = self.equipment(version)
        self.end_block(end)
        return {"version": version, "present": True, "equipped": equipped}

    def block2_v8(self) -> dict:
        _, _, end = self.begin_block(2)
        version = self.u32()
        if version != 8:
            raise DecodeError(f"Block2 version {version}, expected 8")
        level = self.u32()
        for _ in range(5):
            self.u32()  # experience and point fields
        for _ in range(5):
            self.u32()  # five float32 values
        self.end_block(end)
        return {"version": version, "level": level}

    def skip_skill_v2(self) -> dict:
        name = self.string()
        level = self.u32()
        enabled = self.boolean()
        locked = self.boolean()
        devotion_level = self.u32()
        self.u32()  # devotion experience
        self.u32()  # sublevel
        self.boolean()  # aura
        self.byte()  # unknown1
        self.string()  # autocast
        self.string()  # controller
        return {"record": name, "level": level, "enabled": enabled,
                "locked": locked, "devotion_level": devotion_level}

    def skip_skill_v1(self) -> dict:
        name = self.string()
        level = self.u32()
        enabled = self.boolean()
        devotion_level = self.u32()
        self.u32()  # devotion experience
        self.u32()  # sublevel
        self.boolean()  # aura
        self.byte()  # unknown1
        self.string()  # autocast
        self.string()  # controller
        return {"record": name, "level": level, "enabled": enabled,
                "devotion_level": devotion_level}

    def skip_item_skill_v1(self) -> None:
        self.string(); self.string(); self.string(); self.u32(); self.string()

    def skip_subskill_v1(self) -> None:
        self.string(); self.string(); self.string(); self.string()

    def block8_v8(self) -> dict:
        _, _, end = self.begin_block(8)
        version = self.u32()
        if version not in (5, 6, 8):
            raise DecodeError(f"unsupported Block8 version {version}")
        skill_reader = self.skip_skill_v2 if version == 8 else self.skip_skill_v1
        skills = [skill_reader() for _ in range(self.count())]
        masteries_allowed = self.u32()
        self.u32()  # skill points reclaimed
        self.u32()  # devotion points reclaimed
        for _ in range(self.count()):
            self.skip_item_skill_v1()
        if version in (6, 8):
            for _ in range(self.count()):
                self.skip_subskill_v1()
        self.end_block(end)
        return {"version": version, "masteries_allowed": masteries_allowed,
                "skills": skills}

    def decode(self) -> dict:
        if self.u32() != MAGIC:
            raise DecodeError("GDCX magic mismatch")
        header_version = self.u32()
        if header_version != 2:
            raise DecodeError(f"header version {header_version}, expected 2")
        name = self.utf16()
        male = self.boolean()
        tag = self.string()
        level = self.u32()
        hardcore = self.boolean()
        expansion = self.byte()
        self.state_marker()  # header state marker, upstream Header.Decode
        archive_version = self.u32()
        if archive_version != 8:
            raise DecodeError(f"archive version {archive_version}, expected 8")
        for _ in range(16):
            self.byte()  # Archive v8 UUID
        blocks = {}
        for kind in BLOCK_ORDER:
            if kind == 2:
                blocks[2] = self.block2_v8()
            elif kind == 3:
                blocks[3] = self.block3()
            elif kind == 8:
                blocks[8] = self.block8_v8()
            else:
                self.skip_block(kind)
        if self.pos != len(self.data):
            raise DecodeError(f"{len(self.data) - self.pos} bytes after final archive block")
        return {"seed": self.seed, "header_version": header_version,
                "archive_version": archive_version,
                "header": {"name": name, "male": male, "tag": tag,
                           "level": level, "hardcore": hardcore,
                           "expansion": expansion},
                "block2": blocks[2], "block3": blocks[3], "block8": blocks[8]}


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("files", nargs="+", type=Path)
    args = ap.parse_args()
    for path in args.files:
        data = path.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        decoded = Reader(data).decode()
        header = {k: v for k, v in decoded["header"].items() if k != "name"}
        output = {
            "source_label": path.parent.name,
            "bytes": len(data),
            "sha256": digest,
            "header_version": decoded["header_version"],
            "archive_version": decoded["archive_version"],
            "header": header,
            "block3": decoded["block3"],
            "block2": decoded["block2"],
            "block8": decoded["block8"],
        }
        print(json.dumps(output, sort_keys=True))


if __name__ == "__main__":
    main()
