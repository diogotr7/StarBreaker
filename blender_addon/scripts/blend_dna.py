"""Read the structs of an uncompressed Blender 5 ``.blend`` by field name. No bpy.

``BlendFile(path)`` reads the block list and the file's own struct table (SDNA).
``blocks(code)`` gives the blocks of a code (``NT`` = node trees), ``follow(pointer)`` the block
that an address in the file points to, ``items(listbase)`` the structs of a linked list. A
``Struct`` gives one field with ``struct["name"]`` and all of them with ``plain()``.

Only the file has a node's legacy number and its storage: Blender's Python API gives neither.
"""

from __future__ import annotations

import re
import struct
from pathlib import Path
from typing import Any, Iterator

_NUMBERS = {
    "char": "b", "uchar": "B", "short": "h", "ushort": "H", "int": "i", "float": "f", "double": "d",
    "int8_t": "b", "uint8_t": "B", "int64_t": "q", "uint64_t": "Q",
}
#: ``BLENDER``, header size 17, 8-byte pointers, format 1, little endian (Blender 5.0 and later).
_HEADER = b"BLENDER17-01v"
_HEADER_SIZE = 17
_BLOCK = struct.Struct("<4siQqq")  # code, struct index, old address, byte length, struct count


def short_float(value: float) -> float:
    """The shortest decimal that is the same 32-bit float."""
    packed = struct.pack("<f", value)
    return next(short for short in (float(f"{value:.{digits}g}") for digits in range(6, 10)) if struct.pack("<f", short) == packed)


class Struct:
    """One struct in the file: ``name`` is its type, ``self["field"]`` reads a field."""

    def __init__(self, file: BlendFile, name: str, offset: int) -> None:
        self.file, self.name, self.offset = file, name, offset

    def __getitem__(self, field: str) -> Any:
        type_name, pointer, shape, position = self.file.fields[self.name][field]
        start, data = self.offset + position, self.file.data
        count = 1
        for size in shape:
            count *= size
        if pointer:
            values = struct.unpack_from(f"<{count}Q", data, start)
        elif type_name == "char" and shape:
            return data[start:start + count].split(b"\0", 1)[0].decode()
        elif type_name in _NUMBERS:
            values = struct.unpack_from(f"<{count}{_NUMBERS[type_name]}", data, start)
            if type_name == "float":
                values = tuple(short_float(value) for value in values)
        else:
            values = tuple(Struct(self.file, type_name, start + index * self.file.sizes[type_name]) for index in range(count))
        return list(values) if shape else values[0]

    def plain(self) -> dict[str, Any]:
        """Every field but the padding. A pointer is ``None``, or the name of the struct it points to.

        A pointer to a type that the struct table does not have is left out: it is data of the
        running Blender (``bke::...``), and the saved address means nothing."""
        return {
            name: self._plain(self[name], pointer)
            for name, (type_name, pointer, _, _) in self.file.fields[self.name].items()
            if not name.startswith("_pad") and not (pointer and type_name != "void" and type_name not in self.file.fields and type_name not in _NUMBERS)
        }

    def _plain(self, value: Any, pointer: bool) -> Any:
        if isinstance(value, list):
            return [self._plain(item, pointer) for item in value]
        if isinstance(value, Struct):
            return value.plain()
        if pointer:
            return {"pointer_to": self.file.follow(value).name} if value else None
        return value


class BlendFile:
    def __init__(self, path: Path) -> None:
        self.data = path.read_bytes()
        if not self.data.startswith(_HEADER):
            raise ValueError(f"{path}: not an uncompressed Blender 5 file")
        self._blocks: list[tuple[str, int, int]] = []  # code, struct index, data offset
        self._by_address: dict[int, tuple[str, int, int]] = {}
        offset = _HEADER_SIZE
        while True:
            code, index, address, length, _ = _BLOCK.unpack_from(self.data, offset)
            offset += _BLOCK.size
            block = (code.rstrip(b"\0").decode(), index, offset)
            if block[0] == "ENDB":
                break
            if block[0] == "DNA1":
                self._read_dna(offset)
            self._blocks.append(block)
            self._by_address[address] = block
            offset += length

    def _read_dna(self, start: int) -> None:
        position = start + 4  # "SDNA"

        def count(tag: bytes) -> int:
            nonlocal position
            position = start + (position - start + 3 & ~3)
            if self.data[position:position + 4] != tag:
                raise ValueError(f"no {tag.decode()} table in the file's struct table")
            position += 8
            return struct.unpack_from("<i", self.data, position - 4)[0]

        def texts(tag: bytes) -> list[str]:
            nonlocal position
            result = []
            for _ in range(count(tag)):
                end = self.data.index(b"\0", position)
                result.append(self.data[position:end].decode())
                position = end + 1
            return result

        names, types = texts(b"NAME"), texts(b"TYPE")
        position = start + (position - start + 3 & ~3)
        lengths = struct.unpack_from(f"<{len(types)}H", self.data, position + 4)
        position += 4 + 2 * len(types)
        self.sizes = dict(zip(types, lengths))
        self.struct_names: list[str] = []
        #: Struct -> field -> (type, is a pointer, array sizes, offset).
        self.fields: dict[str, dict[str, tuple[str, bool, tuple[int, ...], int]]] = {}
        for _ in range(count(b"STRC")):
            struct_type, field_count = struct.unpack_from("<2H", self.data, position)
            position += 4
            fields, offset = {}, 0
            for _ in range(field_count):
                type_index, name_index = struct.unpack_from("<2H", self.data, position)
                position += 4
                raw = names[name_index]
                pointer = raw.startswith(("*", "(*"))
                shape = tuple(int(size) for size in re.findall(r"\[(\d+)\]", raw))
                fields[re.search(r"\w+", raw).group()] = (types[type_index], pointer, shape, offset)
                size = 8 if pointer else lengths[type_index]
                for length in shape:
                    size *= length
                offset += size
            self.struct_names.append(types[struct_type])
            self.fields[types[struct_type]] = fields

    def _struct(self, block: tuple[str, int, int]) -> Struct:
        return Struct(self, self.struct_names[block[1]], block[2])

    def blocks(self, code: str) -> list[Struct]:
        return [self._struct(block) for block in self._blocks if block[0] == code]

    def follow(self, address: int) -> Struct:
        return self._struct(self._by_address[address])

    def pointers(self, address: int, count: int) -> list[Struct]:
        """The structs that an array of ``count`` pointers at ``address`` points to."""
        offset = self._by_address[address][2] if count else 0
        return [self.follow(item) for item in struct.unpack_from(f"<{count}Q", self.data, offset)]

    def items(self, listbase: Struct) -> Iterator[Struct]:
        address = listbase["first"]
        while address:
            item = self.follow(address)
            yield item
            address = item["next"]
