#!/usr/bin/env python3
"""Tests for check-r8-jna.py, on real APKs and on copies with one thing broken.

Reads a debug and a release APK once, checks that the real pair passes, then
breaks the release side one way at a time (a JNA member gone, a native method
renamed, a Structure without its @FieldOrder, a Callback without `callback`,
...) and checks that exactly the matching failure comes out. Every guard in
check-r8-jna.py has a case here that fails if the guard is removed.

No warranty: provided as is, for this repository's CI.
Last modified: 2026-12-10. Python 3.12+, Linux (needs dexdump, see
check-r8-jna.py). Standard library only.

Usage: test-check-r8-jna.py DEBUG_APK RELEASE_APK
"""

import copy
import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from types import ModuleType
from typing import Final

HERE: Final[Path] = Path(__file__).resolve().parent
SCRIPT: Final[Path] = HERE / "check-r8-jna.py"


def load_checker() -> ModuleType:
    """Import check-r8-jna.py, whose name isn't a valid module name.

    Returns:
        The module.
    """
    # No __pycache__ next to the scripts.
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("check_r8_jna", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


check = load_checker()
# Set by main() before the tests run: (debug classes, release classes,
# exported functions, release APK path).
DATA: dict[str, object] = {}


class CheckR8JnaTest(unittest.TestCase):
    """Each check against the real APKs and against one broken copy."""

    def setUp(self) -> None:
        """Give each test its own copy of the release classes to break."""
        self.debug = DATA["debug"]
        self.release = copy.deepcopy(DATA["release"])
        self.symbols = set(DATA["symbols"])

    def failures(self) -> list[str]:
        """Run every check on the (possibly broken) release classes.

        Returns:
            The failure messages.
        """
        return check.check_all(self.debug, self.release, self.symbols)

    def assert_only(self, *wanted: str) -> None:
        """Assert one failure per substring given, each matching its own.

        Args:
            wanted: A substring of each expected failure, in order.
        """
        failures = self.failures()
        self.assertEqual(len(failures), len(wanted), failures)
        for failure, text in zip(failures, wanted):
            self.assertIn(text, failure)

    def app_native(self) -> tuple[object, object]:
        """Find the release APK's first UniFFI native method.

        Returns:
            (class, method).
        """
        return next(iter(check._app_natives(self.release)))

    def structures(self) -> list[object]:
        """List the bindings' Structure subclasses that carry @FieldOrder.

        Returns:
            The classes, sorted by descriptor.
        """
        return sorted((c for c in self.release.values()
                       if c.field_order and not c.descriptor.startswith(check.JNA_PREFIX)),
                      key=lambda c: c.descriptor)

    def callback_interfaces(self) -> list[object]:
        """List the bindings' Callback interfaces that have an implementation.

        Returns:
            The interfaces, sorted by descriptor.
        """
        found = []
        for c in sorted(self.release.values(), key=lambda c: c.descriptor):
            if not (c.access & check.ACC_INTERFACE) or c.descriptor.startswith(check.JNA_PREFIX):
                continue
            if not check._extends(self.release, c.descriptor, check.CALLBACK):
                continue
            if any(not (i.access & check.ACC_INTERFACE)
                   and check._extends(self.release, i.descriptor, c.descriptor)
                   for i in self.release.values()):
                found.append(c)
        return found

    def implementation(self, interface: object) -> object:
        """Find a class that implements a Callback interface directly.

        Args:
            interface: The interface.

        Returns:
            The implementing class.
        """
        return next(c for c in sorted(self.release.values(), key=lambda c: c.descriptor)
                    if interface.descriptor in c.interfaces
                    and not c.access & check.ACC_INTERFACE)

    # The real APKs.

    def test_release_apk_passes(self) -> None:
        """The real release APK passes (R8 dropped JNA lambdas and a <clinit>)."""
        self.assertEqual(self.failures(), [])

    def test_debug_apk_passes_as_release(self) -> None:
        """The unminified debug APK meets the same invariants."""
        self.release = copy.deepcopy(DATA["debug"])
        self.symbols = check.exported_functions(DATA["debug_lib"])
        self.assertEqual(self.failures(), [])

    # JNA.

    def test_jna_member_missing(self) -> None:
        """A JNA method that R8 removed or renamed fails."""
        native = self.release["Lcom/sun/jna/Native;"]
        native.methods = [m for m in native.methods if m.name != "getNativeSize"]
        self.assertTrue(self.failures())
        for failure in self.failures():
            self.assertIn("JNA member Lcom/sun/jna/Native;->getNativeSize:", failure)

    def test_jna_class_missing(self) -> None:
        """A JNA class that R8 removed or renamed fails."""
        del self.release["Lcom/sun/jna/CallbackReference$AttachOptions;"]
        self.assert_only("JNA class Lcom/sun/jna/CallbackReference$AttachOptions; is missing")

    # Native methods.

    def test_native_renamed(self) -> None:
        """A native method R8 renamed names no symbol and isn't in the debug APK."""
        _, method = self.app_native()
        method.name = "a"
        self.assert_only("names no function libtopctl_android.so exports",
                         "is not in the debug APK")

    def test_native_symbol_missing(self) -> None:
        """A native method whose function the library doesn't export fails."""
        _, method = self.app_native()
        self.symbols.discard(method.name)
        self.assert_only(f"{method.name} names no function")

    def test_native_by_value_lost(self) -> None:
        """A by-value structure parameter that is no longer ByValue fails."""
        by_value = [c for c in self.release.values()
                    if check.BY_VALUE in c.interfaces and c.descriptor.startswith("Ldev/")]
        self.assertTrue(by_value)
        for c in by_value:
            c.interfaces.remove(check.BY_VALUE)
        failures = self.failures()
        self.assertTrue(failures)
        for failure in failures:
            self.assertIn("takes or returns", failure)
            self.assertIn("'struct'", failure)

    def test_no_natives(self) -> None:
        """No UniFFI native methods at all fails (and so the checks can't pass empty)."""
        for _, method in list(check._app_natives(self.release)):
            method.access &= ~check.ACC_NATIVE
        self.assert_only("no UniFFI native methods in the release APK")

    # Structures.

    def test_structure_without_field_order(self) -> None:
        """A Structure that lost @FieldOrder fails, with its subclasses."""
        structure = self.structures()[0]
        structure.field_order = None
        failures = self.failures()
        self.assertTrue(failures)
        self.assertIn(f"Structure {structure.descriptor} has no @Structure.FieldOrder",
                      failures)
        for failure in failures:
            self.assertIn("has no @Structure.FieldOrder", failure)

    def test_structure_field_missing(self) -> None:
        """A field named in @FieldOrder that R8 removed or renamed fails."""
        structure = self.structures()[0]
        name = structure.field_order[-1]
        structure.fields = [f for f in structure.fields if f.name != name]
        failures = self.failures()
        self.assertIn(f"Structure {structure.descriptor} has no public field {name}", failures)
        for failure in failures:
            self.assertIn(f"has no public field {name}", failure)

    def test_structure_field_not_public(self) -> None:
        """A field named in @FieldOrder that isn't public fails."""
        structure = self.structures()[0]
        name = structure.field_order[0]
        for f in structure.fields:
            if f.name == name:
                f.access &= ~check.ACC_PUBLIC
        self.assertIn(f"Structure {structure.descriptor} has no public field {name}",
                      self.failures())

    def test_structure_field_static(self) -> None:
        """A static field doesn't count as the structure's field."""
        structure = self.structures()[0]
        name = structure.field_order[0]
        for f in structure.fields:
            if f.name == name:
                f.access |= check.ACC_STATIC
        self.assertIn(f"Structure {structure.descriptor} has no public field {name}",
                      self.failures())

    def test_structure_constructor_missing(self) -> None:
        """A Structure without a public no-arg constructor fails."""
        structure = self.structures()[0]
        structure.methods = [m for m in structure.methods
                             if not (m.name == "<init>" and m.type == "()V")]
        self.assert_only(f"Structure {structure.descriptor} has no public no-arg constructor")

    def test_no_structures(self) -> None:
        """No Structure subclasses at all fails."""
        for c in self.release.values():
            if (not c.descriptor.startswith(check.JNA_PREFIX)
                    and check._extends(self.release, c.descriptor, check.STRUCTURE)):
                c.superclass = "Ljava/lang/Object;"
        failures = self.failures()
        self.assertIn("no JNA Structure subclasses in the release APK", failures)

    # Callbacks.

    def test_callback_interface_without_method(self) -> None:
        """A Callback interface whose callback R8 removed fails."""
        interface = self.callback_interfaces()[0]
        interface.methods = [m for m in interface.methods if m.name != "callback"]
        self.assert_only(f"Callback interface {interface.descriptor} has no callback method")

    def test_callback_implementation_without_method(self) -> None:
        """A class implementing a Callback without its callback fails."""
        interface = self.callback_interfaces()[0]
        implementation = self.implementation(interface)
        implementation.methods = [m for m in implementation.methods if m.name != "callback"]
        self.assert_only(f"{implementation.descriptor} implements {interface.descriptor} "
                         "without callback")

    def test_callback_implementation_other_descriptor(self) -> None:
        """A callback with another descriptor than the interface's fails."""
        interface = self.callback_interfaces()[0]
        implementation = self.implementation(interface)
        for m in implementation.methods:
            if m.name == "callback":
                m.type = "()V"
        self.assert_only(f"{implementation.descriptor} implements {interface.descriptor} "
                         "without callback")

    def test_no_callbacks(self) -> None:
        """No Callback interfaces at all fails."""
        for c in self.release.values():
            if not c.descriptor.startswith(check.JNA_PREFIX):
                c.interfaces = [i for i in c.interfaces if i != check.CALLBACK]
        self.assertIn("no JNA Callback interfaces in the release APK", self.failures())

    # Inputs.

    def test_exported_functions_rejects_non_elf(self) -> None:
        """Anything but a 64-bit little-endian ELF file is refused."""
        with self.assertRaises(ValueError):
            check.exported_functions(b"PK\x03\x04" + bytes(60))

    def test_exported_functions_reads_the_library(self) -> None:
        """The library's UniFFI entry points are read, undefined imports aren't."""
        self.assertIn("ffi_topctl_android_uniffi_contract_version", self.symbols)
        # libc functions the library imports are undefined in .dynsym.
        self.assertNotIn("malloc", self.symbols)

    def test_find_dexdump_without_build_tools(self) -> None:
        """No DEXDUMP and no build-tools with dexdump is an error."""
        saved = {k: os.environ.get(k) for k in ("DEXDUMP", "ANDROID_HOME")}
        with tempfile.TemporaryDirectory() as empty:
            os.environ.pop("DEXDUMP", None)
            os.environ["ANDROID_HOME"] = empty
            try:
                with self.assertRaises(FileNotFoundError):
                    check.find_dexdump()
            finally:
                for k, v in saved.items():
                    if v is None:
                        os.environ.pop(k, None)
                    else:
                        os.environ[k] = v

    def test_missing_apk_exits_2(self) -> None:
        """A path that isn't a file exits 2 before anything runs."""
        result = subprocess.run([sys.executable, str(SCRIPT), "/nonexistent.apk",
                                 str(DATA["release_apk"])], capture_output=True, text=True)
        self.assertEqual(result.returncode, 2, result.stderr)

    def test_broken_apk_prints_fail_and_exits_1(self) -> None:
        """The command line prints FAIL lines and exits 1 on a bad release APK."""
        # The release APK with its Rust library swapped for JNA's, which
        # exports nothing the bindings name: every native method fails.
        with tempfile.TemporaryDirectory() as tmp:
            bad = Path(tmp) / "bad.apk"
            with zipfile.ZipFile(DATA["release_apk"]) as src, zipfile.ZipFile(bad, "w") as dst:
                jna = src.read("lib/arm64-v8a/libjnidispatch.so")
                for item in src.infolist():
                    data = jna if item.filename == check.RUST_LIBRARY else src.read(item)
                    dst.writestr(item, data)
            result = subprocess.run([sys.executable, str(SCRIPT), str(DATA["debug_apk"]),
                                     str(bad)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("FAIL: native method", result.stdout)


def main() -> None:
    """Read the two APKs and run the tests."""
    if len(sys.argv) != 3 or not all(Path(a).is_file() for a in sys.argv[1:]):
        print(f"usage: {Path(sys.argv[0]).name} DEBUG_APK RELEASE_APK", file=sys.stderr)
        sys.exit(2)
    debug_apk, release_apk = (Path(a) for a in sys.argv[1:])
    dexdump = check.find_dexdump()
    DATA["debug"] = check.read_apk(debug_apk, dexdump)
    DATA["release"] = check.read_apk(release_apk, dexdump)
    DATA["debug_apk"], DATA["release_apk"] = debug_apk, release_apk
    with zipfile.ZipFile(release_apk) as apk:
        DATA["symbols"] = check.exported_functions(apk.read(check.RUST_LIBRARY))
    with zipfile.ZipFile(debug_apk) as apk:
        DATA["debug_lib"] = apk.read(check.RUST_LIBRARY)
    program = unittest.main(argv=[sys.argv[0], "-v"], exit=False)
    sys.exit(0 if program.result.wasSuccessful() else 1)


if __name__ == "__main__":
    main()
