import importlib.util
import io
import unittest
import urllib.error
import urllib.request
from pathlib import Path

spec = importlib.util.spec_from_file_location("version_watch", Path(__file__).with_name("version-watch.py"))
watch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(watch)


def result(key="linux", pinned="6.18.63", newest="6.18.67", behind=True, notify_only=""):
    pins = [watch.Pin(".github/workflows/boot-image.yml", "LINUX_VERSION", pinned)]
    return watch.Result(key, "Linux kernel", pinned, newest, behind, pins, ["Changelog: x"], [], notify_only)


def issue(number, key, title="Linux kernel: 6.18.63 → 6.18.67", body=None):
    return {"number": number, "title": title, "body": body if body is not None else watch.MARKER.format(key) + "\n"}


class FakeUpstream:
    def __init__(self, responses, tags=(), blobs=None, head=None):
        self.responses = responses
        self.tag_list = list(tags)
        self.blobs = blobs or {}
        self.head = head

    def github(self, path):
        return self.responses[path]

    def github_head(self, repo):
        return "master", self.head

    def tags(self, url):
        return self.tag_list

    def get(self, url):
        return self.blobs[url]

    def text(self, url):
        return self.blobs[url].decode()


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
        single_valued = [
            lambda: watch.workflow_env(".github/workflows/boot-image.yml", "LINUX_VERSION"),
            lambda: watch.workflow_env(".github/workflows/boot-image.yml", "LINUX_FIRMWARE_TAG"),
            lambda: watch.workflow_env(".github/workflows/boot-image.yml", "RTW8723D_FW_SHA256"),
            lambda: watch.shell_var("buildroot/board/wallview/chromium/pin", "SNAPSHOT"),
            lambda: watch.shell_var("tools/build-chromium-root.sh", "SUITE"),
            lambda: watch.workflow_env(".github/workflows/radio-firmware.yml", "BUILDER_REF"),
            lambda: watch.shell_var("tools/build-bootloader.sh", "UBOOT_TAG"),
            lambda: watch.shell_var("tools/build-bootloader.sh", "TFA_TAG"),
            lambda: watch.workflow_env(".github/workflows/bootloader.yml", "RKBIN_COMMIT"),
            lambda: watch.workflow_env(".github/workflows/agent.yml", "RUST_TOOLCHAIN"),
            lambda: watch.workflow_env(".github/workflows/panel-ui.yml", "INTER_VERSION"),
        ]
        for reader in single_valued:
            watch.single(reader())
        for reader in single_valued + [watch.buildroot_pins, watch.sdk_pins, watch.rust_pins, watch.wake_word_pins]:
            pins = reader()
            self.assertTrue(pins)
            for pin in pins:
                self.assertTrue(watch.SAFE_VERSION.fullmatch(pin.value), pin)
        self.assertEqual(len(watch.buildroot_pins()), len(watch.BUILDROOT_WORKFLOWS))
        self.assertEqual(len(watch.rust_pins()), 3)
        self.assertEqual(len(watch.wake_word_pins()), 2)

    def test_component_keys_match_results(self):
        source = Path(watch.__file__).read_text()
        for key in watch.COMPONENTS:
            self.assertIn(f'Result("{key}"', source)

    def test_check_rejects_a_wrong_key_and_unsafe_versions(self):
        saved = watch.COMPONENTS
        watch.COMPONENTS = {
            "rust": lambda upstream: result(),
            "linux": lambda upstream: result(newest="@someone"),
            "inter": lambda upstream: watch.Result("inter", "Inter font", "4.1", "4.2", True, [], []),
        }
        try:
            results, errors = watch.check(None, set())
        finally:
            watch.COMPONENTS = saved
        self.assertEqual([item.key for item in results], ["inter"])
        self.assertEqual([key for key, _ in errors], ["rust", "linux"])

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

    def test_line_endings_and_trailing_space_are_no_change(self):
        current = result()
        stored = watch.render(current).rstrip().replace("\n", "\r\n")
        self.assertEqual(watch.plan([current], [issue(5, "linux", current.title, stored)]), [])

    def test_a_title_edited_by_hand_is_restored_without_comment(self):
        current = result()
        actions = watch.plan([current], [issue(5, "linux", "edited", watch.render(current))])
        self.assertEqual((actions[0].kind, actions[0].title, actions[0].comment), ("update", current.title, ""))

    def test_ahead_notes(self):
        self.assertEqual(len(watch.ahead_notes("main", {"ahead_by": 3, "status": "ahead"})), 1)
        self.assertIn("not an ancestor", watch.ahead_notes("main", {"ahead_by": 3, "status": "diverged"})[1])

    def test_updates_body_without_comment_when_the_versions_are_the_same(self):
        current = result()
        stored = watch.render(current).replace("Changelog: x", "Changelog: y")
        actions = watch.plan([current], [issue(5, "linux", current.title, stored)])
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

    def test_keeps_the_oldest_issue_and_closes_duplicates(self):
        actions = watch.plan([result(newest="6.18.70")], [issue(9, "linux"), issue(4, "linux")])
        self.assertEqual([(action.kind, action.number) for action in actions], [("close", 9), ("update", 4)])
        self.assertIn("#4", actions[0].comment)
        self.assertEqual(actions[0].reason, "completed")

    def test_closes_issues_of_components_no_longer_checked(self):
        actions = watch.plan([], [issue(5, "gone")], {"linux"})
        self.assertEqual([(action.kind, action.number) for action in actions], [("close", 5)])

    def test_failed_component_never_closes_its_issue(self):
        def failing(upstream):
            raise urllib.error.URLError("down")

        saved = watch.COMPONENTS
        watch.COMPONENTS = {"linux": failing}
        try:
            results, errors = watch.check(None, set())
        finally:
            watch.COMPONENTS = saved
        self.assertEqual((results, [key for key, _ in errors]), ([], ["linux"]))
        self.assertEqual(watch.plan(results, [issue(5, "linux")], {"linux"}), [])

    def test_the_last_marker_counts(self):
        spoofed = watch.MARKER.format("rust") + "\n- note\n" + watch.MARKER.format("linux")
        self.assertEqual(watch.issue_key({"body": spoofed}), "linux")
        self.assertEqual(watch.issue_key({"body": watch.MARKER.format("linux") + "\nadded by hand"}), "linux")
        self.assertIsNone(watch.issue_key({"body": "no marker"}))
        self.assertIsNone(watch.issue_key({"body": None}))

    def test_notify_only_text(self):
        body = watch.render(result(key="u-boot", notify_only="boot loader"))
        self.assertIn("Notify only", body)
        self.assertIn("proven on the development panel", body)
        self.assertNotIn("Notify only", watch.render(result()))
        self.assertNotIn("like any other change", body)
        self.assertIn("Do not move this pin until the new boot loader is proven", body)
        self.assertIn("like any other change", watch.render(result()))

    def test_a_declined_issue_stays_closed_until_its_hold_changes(self):
        declined_body = watch.render(result())
        rust = result(key="rust", pinned="1.100.0", newest="1.100.1")
        declined = watch.declined_holds([
            {"title": "x", "state_reason": "not_planned", "body": declined_body},
            {"title": "x", "state_reason": "completed", "body": watch.render(rust)},
            {"title": "x", "state_reason": "not_planned", "body": watch.MARKER.format("tf-a")},
        ])
        self.assertEqual(declined, {("linux", result().hold_id)})
        self.assertEqual(watch.plan([result()], [], {"linux"}, declined), [])
        self.assertEqual([action.kind for action in watch.plan([result(newest="6.18.70")], [], {"linux"}, declined)], ["create"])
        self.assertEqual([action.kind for action in watch.plan([rust], [], {"rust"}, declined)], ["create"])

    def test_a_held_head_tracking_pin_ignores_new_heads(self):
        held = result(key="silabs-firmware-builder", pinned="aaaa", newest="bbbb")
        held.hold = "aaaa" * 10
        declined = watch.declined_holds([{"title": held.title, "state_reason": "not_planned", "body": watch.render(held)}])
        newer = result(key="silabs-firmware-builder", pinned="aaaa", newest="cccc")
        newer.hold = held.hold
        self.assertEqual(watch.plan([newer], [], {"silabs-firmware-builder"}, declined), [])
        moved = result(key="silabs-firmware-builder", pinned="bbbb", newest="cccc")
        moved.hold = "bbbb" * 10
        self.assertEqual([action.kind for action in watch.plan([moved], [], {"silabs-firmware-builder"}, declined)], ["create"])

    def test_the_hold_line_precedes_the_marker(self):
        body = watch.render(result())
        self.assertTrue(body.rstrip().endswith(watch.HOLD.format(result().hold_id) + "\n" + watch.MARKER.format("linux")))

    def test_a_moving_head_updates_without_comment_until_the_pin_moves(self):
        old = result(key="rkbin", pinned="aaaa", newest="bbbb")
        old.tracks_head = True
        stored = issue(5, "rkbin", old.title, watch.render(old))
        moved_head = result(key="rkbin", pinned="aaaa", newest="cccc")
        moved_head.tracks_head = True
        actions = watch.plan([moved_head], [stored])
        self.assertEqual((actions[0].kind, actions[0].comment), ("update", ""))
        moved_pin = result(key="rkbin", pinned="bbbb", newest="cccc")
        moved_pin.tracks_head = True
        self.assertIn("bbbb", watch.plan([moved_pin], [stored])[0].comment)
        self.assertEqual(watch.stored_pin(stored), "aaaa")


class Writes(unittest.TestCase):
    def test_only_the_workflow_on_main_writes(self):
        good = {"GITHUB_ACTIONS": "true", "GITHUB_REF": "refs/heads/main", "GITHUB_EVENT_NAME": "schedule"}
        self.assertTrue(watch.writes_allowed(good))
        self.assertTrue(watch.writes_allowed({**good, "GITHUB_EVENT_NAME": "workflow_dispatch"}))
        self.assertFalse(watch.writes_allowed({**good, "GITHUB_EVENT_NAME": "pull_request"}))
        self.assertFalse(watch.writes_allowed({**good, "GITHUB_REF": "refs/heads/feature"}))
        self.assertFalse(watch.writes_allowed({**good, "GITHUB_ACTIONS": "false"}))
        self.assertFalse(watch.writes_allowed({}))


class UpstreamText(unittest.TestCase):
    def test_builder_sdk_versions_keep_only_version_text(self):
        url = "https://raw.githubusercontent.com/NabuCasa/silabs-firmware-builder/abc/Dockerfile"
        dockerfile = b'FROM x\nARG SDK_VERSIONS="2026.6.1 @org/team [x](https://e) 2026.6.2 \xc3\xa9"\n'
        self.assertEqual(watch.builder_sdks(FakeUpstream({}, blobs={url: dockerfile}), "abc"), ["2026.6.1", "2026.6.2"])

    def test_safe_version_is_ascii(self):
        self.assertTrue(watch.SAFE_VERSION.fullmatch("1.0~rc1+b2:3"))
        for text in ("1.0é", "@x", "`1`", "1 2", "<!--"):
            self.assertIsNone(watch.SAFE_VERSION.fullmatch(text))


class LinuxFirmware(unittest.TestCase):
    def upstream(self, blob):
        pinned = watch.single(watch.workflow_env(".github/workflows/boot-image.yml", "LINUX_FIRMWARE_TAG"))
        url = f"{watch.LINUX_FIRMWARE_GIT}/plain/rtw88/rtw8723d_fw.bin?h=29990101"
        return FakeUpstream({}, tags=[pinned, "29990101"], blobs={url: blob})

    def test_behind_only_when_the_file_differs(self):
        changed = watch.linux_firmware(self.upstream(b"\x01" * 4096))
        self.assertTrue(changed.behind)
        self.assertEqual(changed.newest, "29990101")
        expected = watch.single(watch.workflow_env(".github/workflows/boot-image.yml", "RTW8723D_FW_SHA256"))
        original = watch.digest
        try:
            watch.digest = lambda data: expected
            unchanged = watch.linux_firmware(self.upstream(b"\x01" * 4096))
        finally:
            watch.digest = original
        self.assertFalse(unchanged.behind)
        self.assertIn("nothing to update", unchanged.close_comment)
        self.assertNotEqual(changed.hold_id, unchanged.hold_id)
        self.assertIn("nothing to update", watch.plan([unchanged], [issue(5, "linux-firmware")])[0].comment)

    def test_no_download_when_the_pin_is_the_newest_tag(self):
        pinned = watch.single(watch.workflow_env(".github/workflows/boot-image.yml", "LINUX_FIRMWARE_TAG"))
        current = watch.linux_firmware(FakeUpstream({}, tags=[pinned], blobs={}))
        self.assertEqual((current.behind, current.newest, current.close_comment), (False, pinned, ""))

    def test_a_page_instead_of_firmware_is_an_error(self):
        for blob in (b"<html>challenge</html>" * 100, b"short"):
            with self.assertRaises(ValueError):
                watch.linux_firmware(self.upstream(blob))


class IssueListing(unittest.TestCase):
    def test_pages_and_keeps_only_bot_issues(self):
        bot = {"login": watch.BOT}
        pages = {
            1: [{"number": n, "user": bot} for n in range(99)] + [{"number": 99, "user": bot, "pull_request": {}}],
            2: [{"number": 100, "user": {"login": "someone"}}, {"number": 101, "user": bot}],
        }
        issues = watch.Issues("owner/repo", "token")
        requested = []

        def request(method, path, payload=None):
            requested.append(path)
            return pages[int(path.rsplit("=", 1)[1])]

        issues.request = request
        numbers = [item["number"] for item in issues.watch_issues()]
        self.assertEqual(numbers, list(range(99)) + [101])
        self.assertEqual(len(requested), 2)
        self.assertIn("creator=github-actions%5Bbot%5D", requested[0])


class IssueWrites(unittest.TestCase):
    def recorded(self):
        issues = watch.Issues("owner/repo", "token")
        calls = []

        def request(method, path, payload=None):
            calls.append((method, path, payload))
            return {"number": 7}

        issues.request = request
        return issues, calls

    def test_close_closes_before_it_comments(self):
        issues, calls = self.recorded()
        issues.apply(watch.Action("close", "linux", 5, comment="done", reason="not_planned"))
        self.assertEqual(calls, [
            ("PATCH", "issues/5", {"state": "closed", "state_reason": "not_planned"}),
            ("POST", "issues/5/comments", {"body": "done"}),
        ])

    def test_create_and_update(self):
        issues, calls = self.recorded()
        self.assertEqual(issues.apply(watch.Action("create", "linux", title="t", body="b")), 7)
        issues.apply(watch.Action("update", "linux", 5, "t2", "b2", ""))
        issues.apply(watch.Action("update", "linux", 5, "t3", "b3", "moved"))
        self.assertEqual([call[:2] for call in calls], [
            ("POST", "issues"),
            ("PATCH", "issues/5"),
            ("PATCH", "issues/5"),
            ("POST", "issues/5/comments"),
        ])


class Fetching(unittest.TestCase):
    def setUp(self):
        self.saved = watch.OPENER, watch.time.sleep
        watch.time.sleep = lambda seconds: None

    def tearDown(self):
        watch.OPENER, watch.time.sleep = self.saved

    def http_error(self, code):
        error = urllib.error.HTTPError("https://x", code, "error", {}, io.BytesIO())
        self.addCleanup(error.close)
        return error

    def failing_opener(self, error):

        class Response:
            def __enter__(self):
                return self

            def __exit__(self, *exc):
                return False

            def read(self):
                return b"ok"

        class Opener:
            calls = 0

            def open(self, request, timeout):
                Opener.calls += 1
                if Opener.calls < 3:
                    raise error
                return Response()

        watch.OPENER = Opener()
        return Opener

    def test_retries_server_errors_and_dropped_connections(self):
        for error in (self.http_error(502), ConnectionResetError(), watch.http.client.RemoteDisconnected()):
            with self.subTest(error=type(error).__name__):
                opener = self.failing_opener(error)
                self.assertEqual(watch.fetch(urllib.request.Request("https://x"), attempts=3), b"ok")
                self.assertEqual(opener.calls, 3)

    def test_a_single_attempt_does_not_retry(self):
        opener = self.failing_opener(self.http_error(502))
        with self.assertRaises(urllib.error.HTTPError):
            watch.fetch(urllib.request.Request("https://x"), attempts=1)
        self.assertEqual(opener.calls, 1)

    def test_client_errors_are_not_retried(self):
        opener = self.failing_opener(self.http_error(404))
        with self.assertRaises(urllib.error.HTTPError):
            watch.fetch(urllib.request.Request("https://x"), attempts=3)
        self.assertEqual(opener.calls, 1)

    def test_token_stays_on_its_host(self):
        handler = watch.SameHostAuthorization()
        request = urllib.request.Request("https://api.github.com/a", headers={"Authorization": "Bearer t"})
        same = handler.redirect_request(request, None, 302, "Found", {}, "https://api.github.com/b")
        other = handler.redirect_request(request, None, 302, "Found", {}, "https://elsewhere.example/b")
        self.assertEqual(same.get_header("Authorization"), "Bearer t")
        self.assertIsNone(other.get_header("Authorization"))


class Rkbin(unittest.TestCase):
    def listing(self, ddr_sha):
        return {
            "repos/r/contents/bin/rk33?ref=x": [
                {"name": "px30_ddr_333MHz_v2.12.bin", "path": "bin/rk33/px30_ddr_333MHz_v2.12.bin", "sha": ddr_sha},
                {"name": "rk3399_ddr.bin", "path": "bin/rk33/rk3399_ddr.bin", "sha": "z"},
            ],
            "repos/r/contents/RKBOOT?ref=x": [{"name": "PX30MINIALL.ini", "path": "RKBOOT/PX30MINIALL.ini", "sha": "i"}],
            "repos/r/contents/tools?ref=x": [{"name": "boot_merger", "path": "tools/boot_merger", "sha": "m"}],
        }

    def test_only_px30_files_count(self):
        old = watch.rkbin_blobs(FakeUpstream(self.listing("a")), "r", "x")
        self.assertEqual(sorted(old), ["RKBOOT/PX30MINIALL.ini", "bin/rk33/px30_ddr_333MHz_v2.12.bin", "tools/boot_merger"])
        new = watch.rkbin_blobs(FakeUpstream(self.listing("b")), "r", "x")
        self.assertEqual(watch.changed_files(old, new), ["bin/rk33/px30_ddr_333MHz_v2.12.bin"])
        self.assertEqual(watch.changed_files(old, old), [])
        self.assertEqual(watch.changed_files(old, {}), sorted(old))

    def test_a_cut_listing_is_an_error(self):
        responses = self.listing("a")
        responses["repos/r/contents/bin/rk33?ref=x"] = [{"name": f"f{n}", "path": f"f{n}", "sha": "s"} for n in range(1000)]
        with self.assertRaises(LookupError):
            watch.rkbin_blobs(FakeUpstream(responses), "r", "x")

    def rkbin_at(self, head, files):
        repo = "rockchip-linux/rkbin"
        pinned = watch.single(watch.workflow_env(".github/workflows/bootloader.yml", "RKBIN_COMMIT"))
        responses = {f"repos/{repo}/compare/{pinned}...{head}": {"ahead_by": 3, "status": "ahead"}}
        for ref, listing in ((pinned, {"bin/rk33/px30_ddr_v2.12.bin": "a"}), (head, files)):
            listing = {**listing, "RKBOOT/PX30MINIALL.ini": "i", "tools/boot_merger": "m"}
            for directory, _ in watch.RKBIN_FILES:
                responses[f"repos/{repo}/contents/{directory}?ref={ref}"] = [
                    {"name": path.rsplit("/", 1)[1], "path": path, "sha": sha}
                    for path, sha in listing.items()
                    if path.rsplit("/", 1)[0] == directory
                ]
        return watch.rkbin(FakeUpstream(responses, head=head)), pinned

    def test_the_hold_follows_the_files_not_the_head(self):
        first, pinned = self.rkbin_at("b" * 40, {"bin/rk33/px30_ddr_v2.13.bin": "b"})
        self.assertTrue(first.behind)
        self.assertEqual(first.hold, f"{pinned} bin/rk33/px30_ddr_v2.12.bin= bin/rk33/px30_ddr_v2.13.bin=b")
        self.assertEqual((first.notify_only, first.tracks_head), ("boot loader", True))
        same_files, _ = self.rkbin_at("c" * 40, {"bin/rk33/px30_ddr_v2.13.bin": "b"})
        self.assertNotEqual(first.title, same_files.title)
        self.assertEqual(first.hold_id, same_files.hold_id)
        new_blob, _ = self.rkbin_at("c" * 40, {"bin/rk33/px30_ddr_v2.13.bin": "d"})
        self.assertNotEqual(first.hold_id, new_blob.hold_id)
        unchanged, _ = self.rkbin_at("c" * 40, {"bin/rk33/px30_ddr_v2.12.bin": "a"})
        self.assertFalse(unchanged.behind)


class Builder(unittest.TestCase):
    def builder_at(self, head):
        repo = "NabuCasa/silabs-firmware-builder"
        pinned = watch.single(watch.workflow_env(".github/workflows/radio-firmware.yml", "BUILDER_REF"))
        responses = {f"repos/{repo}/compare/{pinned}...{head}": {"ahead_by": 2, "status": "ahead"}}
        return watch.silabs_firmware_builder(FakeUpstream(responses, head=head)), pinned

    def test_the_hold_is_the_pin(self):
        first, pinned = self.builder_at("b" * 40)
        later, _ = self.builder_at("c" * 40)
        self.assertEqual((first.behind, first.newest, first.hold), (True, "b" * 12, pinned))
        self.assertEqual((first.notify_only, first.tracks_head), ("radio image", True))
        self.assertNotEqual(first.title, later.title)
        self.assertEqual(first.hold_id, later.hold_id)


if __name__ == "__main__":
    unittest.main()
