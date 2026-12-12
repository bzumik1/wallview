import importlib.util
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("version_watch", Path(__file__).with_name("version-watch.py"))
watch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(watch)


def result(key="linux", pinned="6.18.63", newest="6.18.67", behind=True, notify_only=""):
    pins = [watch.Pin(".github/workflows/boot-image.yml", "LINUX_VERSION", pinned)]
    return watch.Result(key, "Linux kernel", pinned, newest, behind, pins, ["Changelog: x"], [], notify_only)


def issue(number, key, title="Linux kernel: 6.18.63 → 6.18.67", body=None):
    return {"number": number, "title": title, "body": body if body is not None else watch.MARKER.format(key)}


class Versions(unittest.TestCase):
    def test_numeric_order(self):
        self.assertGreater(watch.numeric("6.18.67"), watch.numeric("6.18.63"))
        self.assertGreater(watch.numeric("6.18.100"), watch.numeric("6.18.99"))
        self.assertGreater(watch.numeric("2026.02.3"), watch.numeric("2026.02"))
        self.assertGreater(watch.numeric("v2.16.0"), watch.numeric("v2.15.0"))

    def test_newest_matching_skips_candidates(self):
        tags = ["2026.02", "2026.02.1", "2026.02.10", "2026.02.2", "2026.05", "2026.02-rc3", "2027.02-rc1"]
        self.assertEqual(watch.newest_matching(tags, r"2026\.02(\.\d+)?"), "2026.02.10")
        self.assertEqual(watch.newest_matching(tags, r"\d{4}\.02(\.\d+)?"), "2026.02.10")
        self.assertEqual(watch.newest_matching(["v2027.01-rc4", "v2026.10", "v2026.07"], r"v\d{4}\.\d{2}"), "v2026.10")
        with self.assertRaises(LookupError):
            watch.newest_matching(["2026.02-rc1"], r"2026\.02(\.\d+)?")

    def test_debian_compare(self):
        cases = [
            ("156.0.8078.129-1~deb13u1", "156.0.8078.114-1~deb13u1", 1),
            ("156.0.8078.114-1~deb13u1", "156.0.8078.114-1", -1),
            ("1.0~rc1-1", "1.0-1", -1),
            ("1:1.0-1", "2.0-1", 1),
            ("3.5.10-1~deb13u1", "3.5.9-1~deb13u1", 1),
            ("1.0a-1", "1.0-1", 1),
            ("1.0+b1", "1.0", 1),
            ("1.0", "1.0", 0),
            ("1.01", "1.1", 0),
        ]
        for a, b, sign in cases:
            with self.subTest(a=a, b=b):
                compared = watch.debian_compare(a, b)
                self.assertEqual((compared > 0) - (compared < 0), sign)
        self.assertEqual(watch.newest_debian(["1.0-1", "1.0-1~deb13u1", "1.0-2~deb13u1"]), "1.0-2~deb13u1")

    def test_wake_word_order(self):
        self.assertGreater(watch.wake_word_key("okay_nabu_20250101"), watch.wake_word_key("okay_nabu_20241226.3"))
        self.assertGreater(watch.wake_word_key("okay_nabu_20241226.4"), watch.wake_word_key("okay_nabu_20241226.3"))


class Pins(unittest.TestCase):
    def test_every_pin_is_found(self):
        readers = [
            lambda: watch.workflow_env(".github/workflows/boot-image.yml", "LINUX_VERSION"),
            lambda: watch.workflow_env(".github/workflows/boot-image.yml", "LINUX_FIRMWARE_TAG"),
            lambda: watch.workflow_env(".github/workflows/boot-image.yml", "RTW8723D_FW_SHA256"),
            watch.buildroot_pins,
            lambda: watch.shell_var("buildroot/board/wallview/chromium/pin", "SNAPSHOT"),
            lambda: watch.shell_var("tools/build-chromium-root.sh", "SUITE"),
            lambda: watch.workflow_env(".github/workflows/radio-firmware.yml", "BUILDER_REF"),
            lambda: watch.shell_var("tools/build-bootloader.sh", "UBOOT_TAG"),
            lambda: watch.shell_var("tools/build-bootloader.sh", "TFA_TAG"),
            lambda: watch.workflow_env(".github/workflows/bootloader.yml", "RKBIN_COMMIT"),
            lambda: watch.workflow_env(".github/workflows/agent.yml", "RUST_TOOLCHAIN"),
            lambda: watch.workflow_env(".github/workflows/panel-ui.yml", "INTER_VERSION"),
            lambda: watch.make_var("buildroot/package/wallview-wake-words/wallview-wake-words.mk", "WALLVIEW_WAKE_WORDS_VERSION"),
        ]
        for reader in readers:
            pins = reader()
            self.assertTrue(pins)
            for pin in pins:
                self.assertRegex(pin.value, r"^[\w.~+-]+$")
        self.assertEqual(len(watch.buildroot_pins()), len(watch.BUILDROOT_WORKFLOWS))

    def test_single_rejects_disagreeing_pins(self):
        pins = [watch.Pin("a", "X", "1.0"), watch.Pin("b", "X", "1.1")]
        with self.assertRaises(ValueError):
            watch.single(pins)
        self.assertEqual(watch.oldest(pins), "1.0")
        self.assertTrue(watch.mismatch_note(pins))


class Planning(unittest.TestCase):
    def test_creates_when_behind_and_no_issue(self):
        actions = watch.plan([result()], [])
        self.assertEqual([action.kind for action in actions], ["create"])
        self.assertEqual(actions[0].title, "Linux kernel: 6.18.63 → 6.18.67")
        self.assertIn(watch.MARKER.format("linux"), actions[0].body)

    def test_leaves_an_unchanged_issue_alone(self):
        current = result()
        self.assertEqual(watch.plan([current], [issue(5, "linux", current.title, watch.render(current))]), [])

    def test_updates_and_comments_when_newest_moves(self):
        actions = watch.plan([result(newest="6.18.70")], [issue(5, "linux")])
        self.assertEqual(len(actions), 1)
        self.assertEqual((actions[0].kind, actions[0].number), ("update", 5))
        self.assertEqual(actions[0].title, "Linux kernel: 6.18.63 → 6.18.70")
        self.assertIn("6.18.70", actions[0].comment)

    def test_updates_body_without_comment_when_title_is_the_same(self):
        actions = watch.plan([result()], [issue(5, "linux")])
        self.assertEqual((actions[0].kind, actions[0].comment), ("update", ""))

    def test_closes_when_caught_up(self):
        actions = watch.plan([result(pinned="6.18.67", behind=False)], [issue(5, "linux")])
        self.assertEqual((actions[0].kind, actions[0].number), ("close", 5))

    def test_nothing_when_current_and_no_issue(self):
        self.assertEqual(watch.plan([result(behind=False)], []), [])

    def test_ignores_issues_of_other_components_and_without_marker(self):
        issues = [issue(5, "rust"), issue(6, "linux", body="no marker here")]
        actions = watch.plan([result()], issues)
        self.assertEqual([action.kind for action in actions], ["create"])

    def test_uses_the_oldest_issue_of_a_component(self):
        actions = watch.plan([result(newest="6.18.70")], [issue(9, "linux"), issue(4, "linux")])
        self.assertEqual(actions[0].number, 4)

    def test_notify_only_text(self):
        body = watch.render(result(key="u-boot", notify_only="boot loader"))
        self.assertIn("Notify only", body)
        self.assertIn("proven on the development panel", body)
        self.assertNotIn("Notify only", watch.render(result()))


if __name__ == "__main__":
    unittest.main()
