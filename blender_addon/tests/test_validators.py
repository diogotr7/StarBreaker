from __future__ import annotations

import unittest

import fake_nodes

bpy = fake_nodes.install()

from starbreaker_addon.runtime.validators import (  # noqa: E402
    _purge_orphaned_file_backed_images,
)


class FakeImage:
    def __init__(self, name: str, *, users: int, filepath: str, **props: object) -> None:
        self.name = name
        self.users = users
        self.filepath = filepath
        self.props = dict(props)

    def get(self, key, default=None):
        return self.props.get(key, default)


class OrphanPurgeTests(unittest.TestCase):
    def setUp(self) -> None:
        self.removed: list[object] = []
        self.calls = 0

        def batch_remove(ids) -> None:
            self.calls += 1
            self.removed.extend(ids)

        bpy.data.batch_remove = batch_remove

    def test_only_addon_stamped_images_are_purged(self) -> None:
        addon_image = FakeImage(
            "ship_diff.dds", users=0, filepath="//ship_diff.dds",
            starbreaker_source_mtime_ns="123",
        )
        gobo_image = FakeImage(
            "cookie.dds", users=0, filepath="//cookie.dds",
            starbreaker_gobo_mean_luminance=0.5,
        )
        user_image = FakeImage("my_reference.png", users=0, filepath="//my_reference.png")
        in_use = FakeImage(
            "used.dds", users=2, filepath="//used.dds", starbreaker_source_mtime_ns="9",
        )
        bpy.data.images = [addon_image, gobo_image, user_image, in_use]

        self.assertEqual(_purge_orphaned_file_backed_images(), 2)
        self.assertEqual(self.removed, [addon_image, gobo_image])
        self.assertEqual(self.calls, 1, "one removal for all: each one walks the whole file")

if __name__ == "__main__":
    unittest.main()
