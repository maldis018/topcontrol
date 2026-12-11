#!/usr/bin/env python3
"""Check that R8 left the release APK's JNA and UniFFI bindings usable.

JNA and the UniFFI Kotlin bindings are reached from native code by name,
which R8 can't see: libjnidispatch.so looks up JNA's own classes and members
with JNI, JNA binds the bindings' `external fun`s to the symbols of
libtopctl_android.so by name, reads Structure fields by the names in their
@Structure.FieldOrder annotation, creates structures through their no-arg
constructor, and invokes each Callback's `callback` method by reflection.
android/app/proguard-rules.pro keeps all of that; this script checks the
dex in the release APK against the same needs, so a rule that stops working
fails CI instead of the app on the phone:

- every JNA class (com.sun.jna and its subpackages) in the debug APK, and
  each of its fields and methods, is in the release APK with the same name
  and type (compiler-made synthetic classes and members, such as desugared
  lambdas, and static initializers, which nothing calls by name, aside);
- every native method outside JNA and AndroidX names a symbol that the
  release libtopctl_android.so exports, exists in the debug APK, and passes
  and returns the same kinds of values (primitive, Pointer, by-value or
  by-reference Structure, Callback) as there;
- every Structure subclass has @FieldOrder in its class chain, a public
  instance field for each name listed, and a public no-arg constructor;
- every Callback interface still declares `callback`, and every class that
  implements one still has it with the same descriptor.

Limits: the check is static. It can't catch R8 changing what a kept method
does, and it trusts dexdump's text output. The phone check covers runtime.

No warranty: provided as is, for this repository's CI.
Last modified: 2026-12-10. Python 3.12+, Linux (needs dexdump from the
Android build-tools). Standard library only.
Naming conventions: snake_case for functions/variables, PascalCase for
classes, UPPER_CASE for constants.

Usage: check-r8-jna.py DEBUG_APK RELEASE_APK
Environment: DEXDUMP (default: dexdump from the newest build-tools in
$ANDROID_HOME/build-tools).
"""

import argparse
import os
import re
import struct
import subprocess
import sys
import zipfile
from collections.abc import Iterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Final

__all__ = [
    "DexClass",
    "Member",
    "check_all",
    "exported_functions",
    "parse_dexdump",
    "read_apk",
]

# JNA's descriptors.
STRUCTURE: Final[str] = "Lcom/sun/jna/Structure;"
BY_VALUE: Final[str] = "Lcom/sun/jna/Structure$ByValue;"
CALLBACK: Final[str] = "Lcom/sun/jna/Callback;"
FIELD_ORDER: Final[str] = "Lcom/sun/jna/Structure$FieldOrder;"
# JNA's classes: proguard-rules.pro keeps them all.
JNA_PREFIX: Final[str] = "Lcom/sun/jna/"
# Native methods in these packages belong to JNA itself or to AndroidX
# libraries with their own .so files.
OTHER_NATIVES: Final[tuple[str, ...]] = (JNA_PREFIX, "Landroidx/")
# The UniFFI library in the APK.
RUST_LIBRARY: Final[str] = "lib/arm64-v8a/libtopctl_android.so"

# Dex access flags.
ACC_PUBLIC: Final[int] = 0x1
ACC_STATIC: Final[int] = 0x8
ACC_NATIVE: Final[int] = 0x100
ACC_SYNTHETIC: Final[int] = 0x1000
ACC_INTERFACE: Final[int] = 0x200

# ELF constants for reading .dynsym.
SHT_DYNSYM: Final[int] = 11
STB_GLOBAL: Final[int] = 1
STB_WEAK: Final[int] = 2
STT_FUNC: Final[int] = 2


@dataclass
class Member:
    """A field or method of a dex class.

    Attributes:
        name: The member's name.
        type: Its dex type descriptor (a method's is "(params)return").
        access: Its dex access flags.
    """

    name: str
    type: str
    access: int


@dataclass
class DexClass:
    """One class as dexdump prints it.

    Attributes:
        descriptor: The class descriptor, such as "Lcom/sun/jna/Native;".
        access: The class access flags.
        superclass: The superclass descriptor, or "" for none.
        interfaces: Descriptors of the directly implemented interfaces.
        fields: Static and instance fields.
        methods: Direct and virtual methods.
        field_order: The names in the class's @Structure.FieldOrder, or
            None if it has none.
    """

    descriptor: str
    access: int = 0
    superclass: str = ""
    interfaces: list[str] = field(default_factory=list)
    fields: list[Member] = field(default_factory=list)
    methods: list[Member] = field(default_factory=list)
    field_order: list[str] | None = None


# dexdump line patterns.
_CLASS_ANNOTATIONS = re.compile(r"^Class #(\d+) annotations:$")
_CLASS_START = re.compile(r"^Class #(\d+)\s+-$")
_KEY_VALUE = re.compile(r"^\s+(#\d+|[A-Za-z_ ]+?)\s+: (.*)$")
_SECTION = re.compile(r"^  (Interfaces|Static fields|Instance fields|"
                      r"Direct methods|Virtual methods)\s+-$")
_QUOTED = re.compile(r'"((?:[^"\\]|\\.)*)"')


def _quoted(value: str) -> str:
    """Strip the single quotes dexdump puts around names and types.

    Args:
        value: A value such as "'name'".

    Returns:
        The value without the quotes.
    """
    return value[1:-1] if len(value) >= 2 and value[0] == value[-1] == "'" else value


def _flags(value: str) -> int:
    """Parse an access value such as "0x0011 (PUBLIC FINAL)".

    Args:
        value: dexdump's access text.

    Returns:
        The flags as an int.
    """
    return int(value.split()[0], 16)


def _field_order(line: str) -> list[str] | None:
    """Read a @Structure.FieldOrder annotation line, if it is one.

    Args:
        line: One line of an "Annotations on class" block.

    Returns:
        The names listed, or None if the line is another annotation.
    """
    if "VISIBILITY_RUNTIME " + FIELD_ORDER not in line:
        return None
    return _QUOTED.findall(line.split("value=", 1)[1])


def parse_dexdump(text: str) -> dict[str, DexClass]:
    """Parse `dexdump -a` output of one or more dex files.

    Args:
        text: dexdump's standard output.

    Returns:
        The classes by descriptor.
    """
    classes: dict[str, DexClass] = {}
    # FieldOrder annotations come in a block before the class they belong
    # to, keyed by its number in its dex file.
    pending: dict[str, list[str]] = {}
    annotated: str | None = None
    in_class_annotations = False
    current: DexClass | None = None
    section = ""
    member: Member | None = None
    for line in text.splitlines():
        if line.startswith("Opened "):
            pending, annotated, current = {}, None, None
            continue
        if match := _CLASS_ANNOTATIONS.match(line):
            annotated, in_class_annotations, current = match.group(1), False, None
            continue
        if annotated is not None and current is None:
            if line == "Annotations on class":
                in_class_annotations = True
                continue
            if line.startswith("Annotations on "):
                in_class_annotations = False
            elif in_class_annotations and (names := _field_order(line)) is not None:
                pending[annotated] = names
        if match := _CLASS_START.match(line):
            current = DexClass(descriptor="", field_order=pending.pop(match.group(1), None))
            annotated, section, member = None, "", None
            continue
        if current is None:
            continue
        if match := _SECTION.match(line):
            section, member = match.group(1), None
            continue
        if not (match := _KEY_VALUE.match(line)):
            continue
        key, value = match.group(1), match.group(2)
        member = _apply(current, section, member, key, value, classes)
    return classes


def _apply(current: DexClass, section: str, member: Member | None, key: str,
           value: str, classes: dict[str, DexClass]) -> Member | None:
    """Record one "key : value" line of a class block.

    Args:
        current: The class being read.
        section: The member section the line is in ("" for the header).
        member: The member being read, if any.
        key: The line's key, such as "name" or "Superclass".
        value: The line's value.
        classes: All classes so far; the class is added once its
            descriptor is known.

    Returns:
        The member being read after this line.
    """
    if section == "":
        if key == "Class descriptor":
            current.descriptor = _quoted(value)
            classes[current.descriptor] = current
        elif key == "Access flags":
            current.access = _flags(value)
        elif key == "Superclass":
            current.superclass = _quoted(value)
        return member
    if section == "Interfaces":
        if key.startswith("#"):
            current.interfaces.append(_quoted(value))
        return member
    if key.startswith("#"):
        # A new member: "(in Lthe/Class;)".
        member = Member(name="", type="", access=0)
        is_field = section.endswith("fields")
        (current.fields if is_field else current.methods).append(member)
        return member
    if member is not None:
        if key == "name":
            member.name = _quoted(value)
        elif key == "type":
            member.type = _quoted(value)
        elif key == "access":
            member.access = _flags(value)
    return member


def exported_functions(elf: bytes) -> set[str]:
    """List the functions a 64-bit little-endian ELF shared library exports.

    Args:
        elf: The library's bytes.

    Returns:
        Names of the defined global or weak functions in .dynsym.

    Raises:
        ValueError: If the file isn't a 64-bit little-endian ELF.
    """
    if elf[:4] != b"\x7fELF" or elf[4] != 2 or elf[5] != 1:
        raise ValueError("not a 64-bit little-endian ELF file")
    shoff = struct.unpack_from("<Q", elf, 0x28)[0]
    shentsize, shnum = struct.unpack_from("<HH", elf, 0x3A)
    sections = [struct.unpack_from("<IIQQQQIIQQ", elf, shoff + i * shentsize)
                for i in range(shnum)]
    names: set[str] = set()
    for _, sh_type, _, _, offset, size, link, _, _, entsize in sections:
        if sh_type != SHT_DYNSYM:
            continue
        strtab_offset = sections[link][4]
        for start in range(offset, offset + size, entsize):
            st_name, st_info, _, st_shndx = struct.unpack_from("<IBBH", elf, start)
            if st_shndx == 0 or st_info & 0xF != STT_FUNC:
                continue
            if st_info >> 4 not in (STB_GLOBAL, STB_WEAK):
                continue
            end = elf.index(b"\0", strtab_offset + st_name)
            names.add(elf[strtab_offset + st_name:end].decode())
    return names


def _chain(classes: dict[str, DexClass], descriptor: str) -> Iterator[DexClass]:
    """Walk a class and its superclasses that are in the dex.

    Args:
        classes: All classes.
        descriptor: Where to start.

    Yields:
        The class, then each superclass found in `classes`.
    """
    seen: set[str] = set()
    while descriptor in classes and descriptor not in seen:
        seen.add(descriptor)
        yield classes[descriptor]
        descriptor = classes[descriptor].superclass


def _extends(classes: dict[str, DexClass], descriptor: str, target: str) -> bool:
    """Tell whether a class or interface extends or implements `target`.

    Args:
        classes: All classes.
        descriptor: The class to look at.
        target: The superclass or interface descriptor.

    Returns:
        True if `target` is in its superclass chain or among the interfaces
        that it or a superclass implements, directly or through other
        interfaces.
    """
    todo, seen = [descriptor], set()
    while todo:
        current = todo.pop()
        if current == target:
            return True
        if current in seen or current not in classes:
            continue
        seen.add(current)
        dex_class = classes[current]
        todo.append(dex_class.superclass)
        todo.extend(dex_class.interfaces)
    return False


def _parameter_types(descriptor: str) -> list[str]:
    """Split a method descriptor into its parameter types and return type.

    Args:
        descriptor: Such as "(JLcom/sun/jna/Pointer;)V".

    Returns:
        The parameter types followed by the return type.
    """
    params, ret = descriptor[1:].split(")", 1)
    return re.findall(r"\[*(?:L[^;]+;|[ZBSCIJFDV])", params) + [ret]


def _kind(classes: dict[str, DexClass], type_descriptor: str) -> str:
    """Name how JNA marshals a parameter or return type.

    Args:
        classes: All classes of the dex the type comes from.
        type_descriptor: The type.

    Returns:
        A name that doesn't depend on R8's renaming: the type itself for
        primitives and JNA's or the platform's classes, else one of
        "struct-by-value", "struct", "callback" or "other".
    """
    if not type_descriptor.startswith("L") or type_descriptor.startswith(JNA_PREFIX):
        return type_descriptor
    if type_descriptor.startswith(("Ljava/", "Landroid/", "Lkotlin/")):
        return type_descriptor
    if _extends(classes, type_descriptor, STRUCTURE):
        return "struct-by-value" if _extends(classes, type_descriptor, BY_VALUE) else "struct"
    if _extends(classes, type_descriptor, CALLBACK):
        return "callback"
    return "other"


def check_jna(debug: dict[str, DexClass], release: dict[str, DexClass]) -> list[str]:
    """Check that JNA came through R8 with every name and type unchanged.

    Args:
        debug: Classes of the debug APK (not minified).
        release: Classes of the release APK.

    Returns:
        One message per missing class or member.
    """
    failures = []
    for descriptor, dex_class in sorted(debug.items()):
        if not descriptor.startswith(JNA_PREFIX) or dex_class.access & ACC_SYNTHETIC:
            continue
        if descriptor not in release:
            failures.append(f"JNA class {descriptor} is missing")
            continue
        have = {(m.name, m.type) for m in release[descriptor].fields + release[descriptor].methods}
        for wanted in dex_class.fields + dex_class.methods:
            if wanted.access & ACC_SYNTHETIC or wanted.name == "<clinit>":
                continue
            if (wanted.name, wanted.type) not in have:
                failures.append(f"JNA member {descriptor}->{wanted.name}:{wanted.type} is missing")
    return failures


def _app_natives(classes: dict[str, DexClass]) -> Iterator[tuple[DexClass, Member]]:
    """List the native methods JNA binds to libtopctl_android.so.

    Args:
        classes: All classes.

    Yields:
        (class, method) for each native method outside JNA and AndroidX.
    """
    for dex_class in classes.values():
        if dex_class.descriptor.startswith(OTHER_NATIVES):
            continue
        for method in dex_class.methods:
            if method.access & ACC_NATIVE:
                yield dex_class, method


def check_natives(debug: dict[str, DexClass], release: dict[str, DexClass],
                  symbols: set[str]) -> list[str]:
    """Check the bindings' native methods against the library and the debug APK.

    Args:
        debug: Classes of the debug APK.
        release: Classes of the release APK.
        symbols: Functions the release libtopctl_android.so exports.

    Returns:
        One message per problem.
    """
    failures = []
    debug_kinds = {m.name: [_kind(debug, t) for t in _parameter_types(m.type)]
                   for _, m in _app_natives(debug)}
    natives = list(_app_natives(release))
    if not natives:
        failures.append("no UniFFI native methods in the release APK")
    for dex_class, method in natives:
        where = f"native method {dex_class.descriptor}->{method.name}"
        if method.name not in symbols:
            failures.append(f"{where} names no function libtopctl_android.so exports")
        if method.name not in debug_kinds:
            failures.append(f"{where} is not in the debug APK")
            continue
        kinds = [_kind(release, t) for t in _parameter_types(method.type)]
        if kinds != debug_kinds[method.name]:
            failures.append(f"{where} takes or returns {kinds}, "
                            f"the debug APK {debug_kinds[method.name]}")
    return failures


def check_structures(release: dict[str, DexClass]) -> list[str]:
    """Check every Structure subclass outside JNA for what JNA reads by reflection.

    Args:
        release: Classes of the release APK.

    Returns:
        One message per problem.
    """
    failures = []
    structures = [c for c in release.values()
                  if not c.descriptor.startswith(JNA_PREFIX)
                  and _extends(release, c.descriptor, STRUCTURE)]
    if not structures:
        failures.append("no JNA Structure subclasses in the release APK")
    for structure in structures:
        chain = [c for c in _chain(release, structure.descriptor) if c.descriptor != STRUCTURE]
        orders = [c.field_order for c in chain if c.field_order is not None]
        where = f"Structure {structure.descriptor}"
        if not orders:
            failures.append(f"{where} has no @Structure.FieldOrder")
        public_fields = {f.name for c in chain for f in c.fields
                         if f.access & ACC_PUBLIC and not f.access & ACC_STATIC}
        for name in (n for order in orders for n in order):
            if name not in public_fields:
                failures.append(f"{where} has no public field {name}")
        if not any(m.name == "<init>" and m.type == "()V" and m.access & ACC_PUBLIC
                   for m in structure.methods):
            failures.append(f"{where} has no public no-arg constructor")
    return failures


def check_callbacks(release: dict[str, DexClass]) -> list[str]:
    """Check that every Callback interface and implementation keeps `callback`.

    Args:
        release: Classes of the release APK.

    Returns:
        One message per problem.
    """
    failures = []
    interfaces = {c.descriptor: c for c in release.values()
                  if c.access & ACC_INTERFACE and not c.descriptor.startswith(JNA_PREFIX)
                  and _extends(release, c.descriptor, CALLBACK)}
    if not interfaces:
        failures.append("no JNA Callback interfaces in the release APK")
    wanted: dict[str, str] = {}
    for descriptor, interface in interfaces.items():
        types = [m.type for m in interface.methods if m.name == "callback"]
        if types:
            wanted[descriptor] = types[0]
        else:
            failures.append(f"Callback interface {descriptor} has no callback method")
    for dex_class in release.values():
        if dex_class.access & ACC_INTERFACE:
            continue
        for descriptor, method_type in wanted.items():
            if not _extends(release, dex_class.descriptor, descriptor):
                continue
            if not any(m.name == "callback" and m.type == method_type
                       for c in _chain(release, dex_class.descriptor) for m in c.methods):
                failures.append(f"{dex_class.descriptor} implements {descriptor} "
                                f"without callback{method_type}")
    return failures


def check_all(debug: dict[str, DexClass], release: dict[str, DexClass],
              symbols: set[str]) -> list[str]:
    """Run every check.

    Args:
        debug: Classes of the debug APK.
        release: Classes of the release APK.
        symbols: Functions the release libtopctl_android.so exports.

    Returns:
        Every failure message; empty if the release APK is fine.
    """
    return (check_jna(debug, release) + check_natives(debug, release, symbols)
            + check_structures(release) + check_callbacks(release))


def find_dexdump() -> Path:
    """Find dexdump: $DEXDUMP, else the newest build-tools' copy.

    Returns:
        The dexdump path.

    Raises:
        FileNotFoundError: If there is none.
    """
    if env := os.environ.get("DEXDUMP"):
        return Path(env)
    tools = Path(os.environ.get("ANDROID_HOME", "")) / "build-tools"
    found = sorted((p for p in tools.glob("*/dexdump") if p.is_file()),
                   key=lambda p: [int(x) for x in re.findall(r"\d+", p.parent.name)])
    if not found:
        raise FileNotFoundError(f"no dexdump in {tools}; set DEXDUMP")
    return found[-1]


def read_apk(apk: Path, dexdump: Path) -> dict[str, DexClass]:
    """Dump and parse every dex file of an APK.

    Args:
        apk: The APK.
        dexdump: The dexdump binary.

    Returns:
        The APK's classes by descriptor.

    Raises:
        subprocess.CalledProcessError: If dexdump fails.
    """
    result = subprocess.run([str(dexdump), "-a", "-n", str(apk)], check=True,
                            capture_output=True)
    # String constants in annotations can hold any bytes (MUTF-8); none of
    # the names checked here do.
    return parse_dexdump(result.stdout.decode("utf-8", errors="replace"))


def build_parser() -> argparse.ArgumentParser:
    """Build the command line parser.

    Returns:
        The parser.
    """
    parser = argparse.ArgumentParser(
        description="Check that R8 kept what JNA and the UniFFI bindings reach "
                    "by name in the release APK.",
        epilog="Exits 0 if the release APK passes, 1 with one FAIL line per "
               "problem otherwise, 2 on bad input.")
    parser.add_argument("debug_apk", type=Path, help="the debug APK (not minified)")
    parser.add_argument("release_apk", type=Path, help="the release APK (R8)")
    return parser


def main() -> None:
    """Run the checks on two APKs and print the result."""
    args = build_parser().parse_args()
    for apk in (args.debug_apk, args.release_apk):
        if not apk.is_file():
            print(f"no APK at {apk}", file=sys.stderr)
            sys.exit(2)
    dexdump = find_dexdump()
    debug = read_apk(args.debug_apk, dexdump)
    release = read_apk(args.release_apk, dexdump)
    with zipfile.ZipFile(args.release_apk) as apk:
        symbols = exported_functions(apk.read(RUST_LIBRARY))
    failures = check_all(debug, release, symbols)
    for failure in failures:
        print(f"FAIL: {failure}")
    if failures:
        sys.exit(1)
    natives = sum(1 for _ in _app_natives(release))
    print(f"ok: JNA and {natives} UniFFI native methods, their structures and "
          f"callbacks survived R8")


if __name__ == "__main__":
    main()
