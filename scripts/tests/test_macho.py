import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import macho
from macho_fixture import library, universal

PATCHES = ["cef_mellow_blocker_status_v2", "cef_mellow_background_v1"]


class Exports(unittest.TestCase):
    def test_finds_whole_names_behind_shared_prefixes(self):
        for legacy in (False, True):
            image = library(*PATCHES, "cef_mellow_background", legacy=legacy)
            wanted = {"cef_initialize", "cef_mellow_background", *PATCHES}
            asked = [*wanted, "cef_mellow", "cef_init", "cef_initialize_x", "other"]
            self.assertEqual(macho.exports(image, asked), wanted)
            # The reason not to search for the text.
            self.assertNotIn(PATCHES[0].encode(), image)

    def test_every_processor_needs_the_symbol(self):
        both = library(*PATCHES)
        self.assertEqual(macho.exports(universal(both, both), PATCHES), set(PATCHES))
        mixed = universal(both, library(PATCHES[0]))
        self.assertEqual(macho.exports(mixed, PATCHES), {PATCHES[0]})

    def test_anything_else_is_an_error_and_never_a_library_without_symbols(self):
        image = library(*PATCHES)
        for data in (b"", b"stock", b"\x7fELF" + bytes(64), image[:40], image[:-40]):
            with self.subTest(len(data)), self.assertRaises(ValueError):
                macho.exports(data, PATCHES)


if __name__ == "__main__":
    unittest.main()
